use crate::{journal, recorder};
use journal::Error;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
const RATE: u64 = 48_000;
const CHUNK: u64 = 10 * RATE;

#[derive(Clone, Serialize, Deserialize)]
pub struct Config {
    pub executable: PathBuf,
    pub model: PathBuf,
    pub language: String,
}
impl Config {
    pub fn discover() -> Result<Self, Error> {
        let mut roots = vec![
            std::env::current_exe()?.parent().unwrap().to_path_buf(),
            std::env::current_dir()?,
            PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        ];
        roots.dedup();
        for root in roots {
            let executable = root.join("runtime/whisper/Release/whisper-cli.exe");
            let model = root.join("models/ggml-base.bin");
            if executable.is_file() && model.is_file() {
                return Ok(Self {
                    executable,
                    model,
                    language: "vi".into(),
                });
            }
        }
        Err("Thiếu Whisper CLI/model. Chạy scripts/setup-whisper.ps1 trước khi xuất SRT".into())
    }
}
#[derive(Clone, Serialize, Deserialize, Debug)]
struct Cue {
    start: u64,
    end: u64,
    text: String,
}
#[derive(Serialize, Deserialize)]
struct Progress {
    origin: i64,
    frames: u64,
    complete: bool,
    cues: Vec<Cue>,
}

pub struct Session {
    finish: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<(), String>>>,
}
impl Session {
    pub fn start(
        folder: PathBuf,
        config: Config,
        events: mpsc::Sender<recorder::Event>,
    ) -> Result<Self, Error> {
        journal::write_json(&folder.join("transcription-config.json"), &config)?;
        let finish = Arc::new(AtomicBool::new(false));
        let end = finish.clone();
        let worker = thread::spawn(move || {
            run(&folder, &config, &end, &events).map_err(|error| error.to_string())
        });
        Ok(Self {
            finish,
            worker: Some(worker),
        })
    }
    pub fn finish(mut self) -> Result<(), Error> {
        self.finish.store(true, Ordering::Release);
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| "Luồng nhận dạng dừng bất thường")?
            .map_err(Into::into)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.finish.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn files(folder: &Path, suffix: &str) -> Result<Vec<PathBuf>, Error> {
    let mut paths: Vec<_> = std::fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with(suffix))
        })
        .collect();
    paths.sort();
    Ok(paths)
}
fn progress_path(audio: &Path) -> PathBuf {
    audio.with_extension("transcript.json")
}
fn run(
    folder: &Path,
    config: &Config,
    finish: &AtomicBool,
    events: &mpsc::Sender<recorder::Event>,
) -> Result<(), Error> {
    let temp = folder.join("transcription-work");
    std::fs::create_dir_all(&temp)?;
    export(folder)?;
    loop {
        let ending = finish.load(Ordering::Acquire);
        let mut pending = false;
        for audio in files(folder, ".wav")? {
            if !audio
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("part_")
            {
                continue;
            }
            let state_path = progress_path(&audio);
            let origin_path = audio.with_extension("origin.json");
            if !origin_path.is_file() {
                if ending {
                    return Err(format!("Thiếu timestamp của {}", audio.display()).into());
                }
                pending = true;
                continue;
            }
            let mut state: Progress = if state_path.is_file() {
                serde_json::from_slice(&std::fs::read(&state_path)?)?
            } else {
                Progress {
                    origin: serde_json::from_slice(&std::fs::read(origin_path)?)?,
                    frames: 0,
                    complete: false,
                    cues: Vec::new(),
                }
            };
            let done = ending || audio.with_extension("done.json").is_file();
            let length = audio.metadata()?.len();
            if length < 44 {
                pending = true;
                continue;
            }
            let frames = (length - 44) / 4;
            if frames < state.frames {
                return Err("File âm thanh đã bị rút ngắn trong lúc nhận dạng".into());
            }
            if !state.complete && (frames - state.frames >= CHUNK || done) {
                let count = (frames - state.frames).min(CHUNK);
                if count > 0 {
                    let samples = read_pcm(&audio, state.frames, count)?;
                    // Ignore only digital silence to reduce empty-audio hallucinations.
                    let energy = samples
                        .iter()
                        .map(|sample| (*sample as f64).powi(2))
                        .sum::<f64>()
                        / samples.len().max(1) as f64;
                    if energy > 1e-8 {
                        let input = temp.join("chunk.wav");
                        let output = temp.join("result");
                        write_mono(&input, &samples)?;
                        let decoded = infer(config, &input, &output)?;
                        let offset = state.frames * 1000 / RATE;
                        let maximum = count * 1000 / RATE;
                        for cue in decoded {
                            let start = offset + cue.start.min(maximum);
                            let end = offset + cue.end.min(maximum);
                            if end > start && !cue.text.trim().is_empty() {
                                state.cues.push(Cue {
                                    start,
                                    end,
                                    text: cue.text.trim().to_owned(),
                                });
                            }
                        }
                    } else {
                        let _ = events.send(recorder::Event::Notice(
                            "SRT: nguồn âm thanh đang im lặng. Tiếng máy chỉ thu tiếng phát từ máy; muốn thu giọng của bạn hãy chọn Micro.".into(),
                        ));
                    }
                    state.frames += count;
                }
                state.complete = done && state.frames >= frames;
                journal::write_json(&state_path, &state)?;
                export(folder)?;
                if !state.cues.is_empty() {
                    let _ = events.send(recorder::Event::Notice(format!(
                        "Đã cập nhật transcript.srt • {} câu trong đoạn hiện tại",
                        state.cues.len()
                    )));
                }
            }
            if !state.complete {
                pending = true;
            }
            if state.complete && !state.cues.is_empty() && media_complete(folder, &audio)? {
                journal::cleanup_audio(&audio);
            }
        }
        if ending && !pending {
            export(folder)?;
            if std::fs::metadata(folder.join("transcript.srt"))?.len() == 0 {
                return Err("Không nhận dạng được lời nói; SRT đang trống. Kiểm tra nguồn tiếng máy/micro và âm lượng. Đã giữ WAV để nghe kiểm tra hoặc phục hồi".into());
            }
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}
fn media_complete(folder: &Path, audio: &Path) -> Result<bool, Error> {
    let mut matched = false;
    for path in files(folder, ".segment.json")? {
        let segment: journal::Segment = serde_json::from_slice(&std::fs::read(path)?)?;
        if segment.audio.as_deref() == Some(audio) {
            matched = true;
            if segment.phase != "complete" {
                return Ok(false);
            }
        }
    }
    Ok(matched)
}
fn read_pcm(path: &Path, start: u64, count: u64) -> Result<Vec<f32>, Error> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(44 + start * 4))?;
    let mut bytes = vec![0; usize::try_from(count * 4)?];
    file.read_exact(&mut bytes)?;
    let stereo: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|frame| {
            (i16::from_le_bytes([frame[0], frame[1]]) as f32
                + i16::from_le_bytes([frame[2], frame[3]]) as f32)
                / 65536.0
        })
        .collect();
    // 63-tap low-pass filter before 48k -> 16k decimation.
    let mut kernel = [0.0_f32; 63];
    let mut total = 0.0;
    for (index, value) in kernel.iter_mut().enumerate() {
        let n = index as f32 - 31.0;
        let cutoff = 7000.0 / 48000.0;
        *value = if n == 0.0 {
            2.0 * cutoff
        } else {
            (2.0 * std::f32::consts::PI * cutoff * n).sin() / (std::f32::consts::PI * n)
        } * (0.54 - 0.46 * (2.0 * std::f32::consts::PI * index as f32 / 62.0).cos());
        total += *value;
    }
    Ok((0..stereo.len() / 3)
        .map(|index| {
            kernel
                .iter()
                .enumerate()
                .map(|(tap, weight)| {
                    let source = (index as isize * 3 + tap as isize - 31)
                        .clamp(0, stereo.len().saturating_sub(1) as isize)
                        as usize;
                    stereo[source] * weight / total
                })
                .sum()
        })
        .collect())
}
fn write_mono(path: &Path, samples: &[f32]) -> Result<(), Error> {
    let mut file = File::create(path)?;
    let bytes = (samples.len() * 2) as u32;
    file.write_all(b"RIFF")?;
    file.write_all(&(bytes + 36).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&16000u32.to_le_bytes())?;
    file.write_all(&32000u32.to_le_bytes())?;
    file.write_all(&2u16.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&bytes.to_le_bytes())?;
    for sample in samples {
        file.write_all(&((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())?;
    }
    Ok(())
}
fn infer(config: &Config, input: &Path, output: &Path) -> Result<Vec<Cue>, Error> {
    let json = output.with_extension("json");
    if json.exists() {
        std::fs::remove_file(&json)?;
    }
    let log = output.with_extension("log");
    let mut child = Command::new(&config.executable)
        .args(["-m"])
        .arg(&config.model)
        .arg("-f")
        .arg(input)
        .args(["-l", &config.language, "-oj", "-of"])
        .arg(output)
        .args(["-np", "-t", "4"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(File::create(&log)?))
        .creation_flags(0x08000000)
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Whisper xử lý một đoạn quá 120 giây; giữ WAV để nhận dạng lại".into());
        }
        thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        return Err(format!("Whisper lỗi {status}. Chi tiết: {}", log.display()).into());
    }
    parse(&std::fs::read(&json)?)
        .map_err(|error| format!("Đọc kết quả Whisper {}: {error}", json.display()).into())
}

// Whisper can emit an isolated UTF-16 surrogate or malformed UTF-8 in text.
// Replace only invalid Unicode; leave JSON syntax and numeric validation strict.
fn repair_unicode(bytes: &[u8]) -> Vec<u8> {
    fn unit(bytes: &[u8]) -> Option<u16> {
        if bytes.len() < 6 || &bytes[..2] != b"\\u" {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(&bytes[2..6]).ok()?, 16).ok()
    }
    let text = String::from_utf8_lossy(bytes);
    let bytes = text.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut inside = false;
    let mut index = 0;
    while index < bytes.len() {
        if inside && bytes[index] == b'\\' {
            if let Some(value) = unit(&bytes[index..]) {
                if (0xd800..=0xdbff).contains(&value) {
                    if unit(bytes.get(index + 6..).unwrap_or_default())
                        .is_some_and(|low| (0xdc00..=0xdfff).contains(&low))
                    {
                        output.extend_from_slice(&bytes[index..index + 12]);
                        index += 12;
                        continue;
                    }
                    output.extend_from_slice(b"\\ufffd");
                    index += 6;
                    continue;
                }
                if (0xdc00..=0xdfff).contains(&value) {
                    output.extend_from_slice(b"\\ufffd");
                    index += 6;
                    continue;
                }
            }
            // Consume escaped backslashes/quotes as a pair, so literal text
            // such as "\\uD800" is not mistaken for an actual Unicode escape.
            let end = (index + 2).min(bytes.len());
            output.extend_from_slice(&bytes[index..end]);
            index = end;
            continue;
        }
        if bytes[index] == b'"' {
            inside = !inside;
        }
        output.push(bytes[index]);
        index += 1;
    }
    output
}

fn parse(bytes: &[u8]) -> Result<Vec<Cue>, Error> {
    #[derive(Deserialize)]
    struct Offsets {
        from: u64,
        to: u64,
    }
    #[derive(Deserialize)]
    struct Segment {
        offsets: Offsets,
        text: String,
    }
    #[derive(Deserialize)]
    struct ResultData {
        transcription: Vec<Segment>,
    }
    let data: ResultData = serde_json::from_slice(bytes).or_else(|original| {
        let repaired = repair_unicode(bytes);
        if repaired == bytes {
            Err(original)
        } else {
            serde_json::from_slice(&repaired)
        }
    })?;
    Ok(data
        .transcription
        .into_iter()
        .map(|segment| Cue {
            start: segment.offsets.from,
            end: segment.offsets.to,
            text: segment.text,
        })
        .collect())
}
fn stamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}
fn srt(cues: &[Cue]) -> String {
    let mut text = String::new();
    for (index, cue) in cues.iter().enumerate() {
        text.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            index + 1,
            stamp(cue.start),
            stamp(cue.end),
            cue.text
        ));
    }
    text
}
fn save_text(path: &Path, text: &str) -> Result<(), Error> {
    let temp = path.with_extension("srt.new");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    journal::publish(&temp, path)
}
fn export(folder: &Path) -> Result<(), Error> {
    let mut states = Vec::new();
    for path in files(folder, ".transcript.json")? {
        states.push((
            path.clone(),
            serde_json::from_slice::<Progress>(&std::fs::read(&path)?)?,
        ));
    }
    let Some(origin) = states.iter().map(|(_, state)| state.origin).min() else {
        return save_text(&folder.join("transcript.srt"), "");
    };
    let mut global = Vec::new();
    let segments: Vec<journal::Segment> = files(folder, ".segment.json")?
        .iter()
        .map(|path| Ok(serde_json::from_slice(&std::fs::read(path)?)?))
        .collect::<Result<_, Error>>()?;
    for (path, state) in states {
        let prefix = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .trim_end_matches(".transcript.json")
            .to_owned();
        save_text(&folder.join(format!("{prefix}.srt")), &srt(&state.cues))?;
        for cue in &state.cues {
            let offset = ((state.origin - origin).max(0) / 10000) as u64;
            global.push(Cue {
                start: offset + cue.start,
                end: offset + cue.end,
                text: cue.text.clone(),
            });
        }
        for segment in &segments {
            if segment.output.parent() != Some(folder)
                || segment
                    .audio
                    .as_ref()
                    .is_some_and(|path| path.parent() != Some(folder))
            {
                return Err("Nhật ký phụ đề chứa đường dẫn ngoài phiên ghi".into());
            }
            if segment.audio.as_ref().is_none_or(|audio| {
                audio
                    .file_stem()
                    .is_none_or(|stem| stem.to_string_lossy() != prefix)
            }) {
                continue;
            }
            if let Some(video_origin) = segment.origin {
                let shift = (state.origin - video_origin) / 10000;
                let cues: Vec<_> = state
                    .cues
                    .iter()
                    .filter_map(|cue| {
                        let start = cue.start as i64 + shift;
                        let end = cue.end as i64 + shift;
                        (end > 0).then(|| Cue {
                            start: start.max(0) as u64,
                            end: end as u64,
                            text: cue.text.clone(),
                        })
                    })
                    .collect();
                save_text(&segment.output.with_extension("srt"), &srt(&cues))?;
            }
        }
    }
    global.sort_by_key(|cue| (cue.start, cue.end));
    save_text(&folder.join("transcript.srt"), &srt(&global))
}
pub fn recover(folder: &Path) -> Result<(), Error> {
    let path = folder.join("transcription-config.json");
    if !path.is_file() {
        return Ok(());
    }
    let stored: Config = serde_json::from_slice(&std::fs::read(path)?)?;
    if !["vi", "en", "auto"].contains(&stored.language.as_str()) {
        return Err("Ngôn ngữ phụ đề không hợp lệ".into());
    }
    // Use the installed runtime, never an executable path supplied by an imported journal.
    let mut config = Config::discover()?;
    config.language = stored.language;
    for audio in files(folder, ".wav")? {
        if audio
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("part_")
        {
            crate::audio::repair_wav(&audio)?;
        }
    }
    let (events, _) = mpsc::channel();
    run(folder, &config, &AtomicBool::new(true), &events)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_whisper_unicode_keeps_valid_text_and_timestamps() {
        let json = br#"{"transcription":[{"offsets":{"from":123,"to":2345},"text":"hello \ud800 world \udc00 \ud83d\udd34 literal \\uD800"}]}"#;
        let cues = parse(json).unwrap();
        assert_eq!(cues[0].start, 123);
        assert_eq!(cues[0].end, 2345);
        assert_eq!(cues[0].text, "hello � world � 🔴 literal \\uD800");
        let mut raw = br#"{"transcription":[{"offsets":{"from":0,"to":1000},"text":""#.to_vec();
        raw.extend_from_slice("Tiếng Việt ".as_bytes());
        raw.push(0xff);
        raw.extend_from_slice(br#""}]}"#);
        assert_eq!(parse(&raw).unwrap()[0].text, "Tiếng Việt �");
        assert!(
            parse(br#"{"transcription":[{"offsets":{"from":"wrong","to":2},"text":"\ud800"}]}"#)
                .is_err()
        );
        assert!(
            parse(br#"{"transcription":[{"offsets":{"from":0,"to":2},"text":"\u12"}]}"#).is_err()
        );
    }
    fn folder(label: &str) -> PathBuf {
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "srt-{label}-{}-{}",
                std::process::id(),
                crate::audio::clock().unwrap()
            ));
        std::fs::create_dir(&path).unwrap();
        path
    }
    #[test]
    fn formats_four_hour_timestamps_and_preserves_vietnamese() {
        let output = srt(&[Cue {
            start: 14_400_123,
            end: 14_402_456,
            text: "Xin chào, tiếng Việt có dấu.".into(),
        }]);
        assert_eq!(
            output,
            "1\n04:00:00,123 --> 04:00:02,456\nXin chào, tiếng Việt có dấu.\n\n"
        );
    }
    #[test]
    fn reads_real_whisper_millisecond_offsets() {
        let cues =
            parse(br#"{"transcription":[{"offsets":{"from":123,"to":2345},"text":" sample "}]}"#)
                .unwrap();
        assert_eq!((cues[0].start, cues[0].end), (123, 2345));
        assert!(parse(br#"{"transcription":[{"text":"no timing"}]}"#).is_err());
    }
    #[test]
    fn exports_session_and_video_offsets_across_fifteen_minute_parts() {
        let root = folder("offsets");
        for (part, origin) in [(1, 10_000_000), (2, 9_010_000_000)] {
            journal::write_json(
                &root.join(format!("part_{part:05}.transcript.json")),
                &Progress {
                    origin,
                    frames: 48_000,
                    complete: true,
                    cues: vec![Cue {
                        start: 0,
                        end: 1000,
                        text: format!("Câu {part}"),
                    }],
                },
            )
            .unwrap();
        }
        journal::Segment {
            video: root.join("screen_01_part_00001.partial.mp4"),
            output: root.join("screen_01_part_00001.mp4"),
            audio: Some(root.join("part_00001.wav")),
            origin: Some(12_500_000),
            size: Some((1920, 1080)),
            phase: "ready".into(),
        }
        .save()
        .unwrap();
        export(&root).unwrap();
        let global = std::fs::read_to_string(root.join("transcript.srt")).unwrap();
        assert!(global.contains("00:15:00,000 --> 00:15:01,000"));
        let video = std::fs::read_to_string(root.join("screen_01_part_00001.srt")).unwrap();
        assert!(video.contains("00:00:00,000 --> 00:00:00,750"));
        export(&root).unwrap();
        assert_eq!(
            global,
            std::fs::read_to_string(root.join("transcript.srt")).unwrap()
        );
    }
    #[test]
    fn silent_recording_reports_failure_and_retains_audio() {
        let root = folder("silent");
        let audio = root.join("part_00001.wav");
        let mut file = File::create(&audio).unwrap();
        file.write_all(&[0; 44 + 4800 * 4]).unwrap();
        drop(file);
        journal::write_json(&audio.with_extension("origin.json"), &10_000_000i64).unwrap();
        journal::Segment {
            video: root.join("screen_01_part_00001.partial.mp4"),
            output: root.join("screen_01_part_00001.mp4"),
            audio: Some(audio.clone()),
            origin: Some(10_000_000),
            size: Some((1920, 1080)),
            phase: "complete".into(),
        }
        .save()
        .unwrap();
        let config = Config {
            executable: "unused.exe".into(),
            model: "unused.bin".into(),
            language: "vi".into(),
        };
        let (events, receiver) = mpsc::channel();
        let error = run(&root, &config, &AtomicBool::new(true), &events).unwrap_err();
        assert!(error.to_string().contains("SRT đang trống"));
        assert!(audio.is_file());
        assert!(receiver.try_iter().any(
            |event| matches!(event, recorder::Event::Notice(text) if text.contains("im lặng"))
        ));
    }
    #[test]
    fn resamples_stereo_48k_to_mono_16k() {
        let root = folder("resample");
        let path = root.join("input.wav");
        let mut file = File::create(&path).unwrap();
        file.write_all(&[0; 44]).unwrap();
        for _ in 0..480 {
            file.write_all(&[0, 32, 0, 32]).unwrap();
        }
        drop(file);
        let samples = read_pcm(&path, 0, 480).unwrap();
        assert_eq!(samples.len(), 160);
        assert!(samples.iter().all(|sample| (*sample - 0.25).abs() < 0.0001));
        write_mono(&root.join("mono.wav"), &samples).unwrap();
    }
    #[test]
    #[ignore = "Needs runtime/model and target/jfk48.wav (48 kHz stereo PCM16 public speech fixture)"]
    fn writes_srt_before_capture_ends_and_resumes_without_duplicates() {
        let root = folder("live");
        let audio = root.join("part_00001.wav");
        std::fs::copy(
            std::env::current_dir().unwrap().join("target/jfk48.wav"),
            &audio,
        )
        .unwrap();
        journal::write_json(&audio.with_extension("origin.json"), &10_000_000i64).unwrap();
        let mut config = Config::discover().unwrap();
        config.language = "en".into();
        let (events, _) = mpsc::channel();
        let worker = Session::start(root.clone(), config, events).unwrap();
        let started = Instant::now();
        let mut live = false;
        while started.elapsed() < Duration::from_secs(60) {
            if let Ok(srt) = std::fs::read_to_string(root.join("transcript.srt"))
                && srt.to_lowercase().contains("americans")
            {
                live = true;
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
        assert!(!audio.with_extension("done.json").exists());
        worker.finish().unwrap();
        assert!(live, "SRT must be written while capture is still active");
        let before = std::fs::read_to_string(root.join("transcript.srt")).unwrap();
        recover(&root).unwrap();
        assert_eq!(
            before,
            std::fs::read_to_string(root.join("transcript.srt")).unwrap()
        );
        assert!(before.contains("00:00:00,000 -->"));
        println!("SRT fixture: {}", root.join("transcript.srt").display());
    }
}
