use std::{
    fs::File,
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

type Error = Box<dyn std::error::Error + Send + Sync>;
const RATE: u64 = 48_000;
const ALIGN: u64 = 4; // PCM16 stereo

#[derive(Clone, PartialEq, Eq)]
pub struct Source {
    pub label: String,
    pub id: Option<String>,
    pub loopback: bool,
}

/// Reads live peak levels only: no WAV, video, or transcript is created.
pub struct LevelMonitor {
    pub source: Source,
    stop: Arc<AtomicBool>,
    peak: Arc<AtomicU32>,
    error: Arc<Mutex<Option<String>>>,
    worker: thread::JoinHandle<()>,
}
impl LevelMonitor {
    pub fn start(source: Source) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(AtomicU32::new(0));
        let error = Arc::new(Mutex::new(None));
        let (worker_stop, worker_peak, worker_error, worker_source) =
            (stop.clone(), peak.clone(), error.clone(), source.clone());
        let worker = thread::spawn(move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), Error> {
                    let _com = Com::new()?;
                    let (client, _) = open_source(&worker_source)?;
                    let capture = client.get_audiocaptureclient()?;
                    client.start_stream()?;
                    let mut bytes = Vec::new();
                    let result = (|| -> Result<(), Error> {
                        while !worker_stop.load(Ordering::Acquire) {
                            while let Some(frames) = capture.get_next_packet_size()? {
                                if frames == 0 || worker_stop.load(Ordering::Acquire) {
                                    break;
                                }
                                bytes.resize(frames as usize * ALIGN as usize, 0);
                                let (count, _) = capture.read_from_device(&mut bytes)?;
                                if count == 0 {
                                    break;
                                }
                                worker_peak.fetch_max(
                                    pcm_peak(&bytes[..count as usize * ALIGN as usize]),
                                    Ordering::Relaxed,
                                );
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                        Ok(())
                    })();
                    let stopped = client.stop_stream();
                    result?;
                    stopped?;
                    Ok(())
                }))
                .map_err(|_| "Luồng xem mức âm thanh dừng bất thường".to_owned())
                .and_then(|result| result.map_err(|error| error.to_string()));
            if let Err(error) = result {
                *worker_error
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = Some(error);
            }
        });
        Self {
            source,
            stop,
            peak,
            error,
            worker,
        }
    }
    pub fn take_peak(&self) -> f32 {
        self.peak.swap(0, Ordering::Relaxed) as f32 / 32768.0
    }
    pub fn error(&self) -> Option<String> {
        self.error
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}
impl Drop for LevelMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn sources() -> Result<Vec<Source>, String> {
    thread::spawn(|| -> Result<Vec<Source>, Error> {
        let _com = Com::new()?;
        let enumerator = wasapi::DeviceEnumerator::new()?;
        let mut sources = vec![
            Source {
                label: "Tiếng máy — thiết bị phát mặc định".into(),
                id: None,
                loopback: true,
            },
            Source {
                label: "Micro — thiết bị thu mặc định".into(),
                id: None,
                loopback: false,
            },
        ];
        for (direction, prefix, loopback) in [
            (wasapi::Direction::Render, "Tiếng máy", true),
            (wasapi::Direction::Capture, "Micro", false),
        ] {
            let collection = enumerator.get_device_collection(direction)?;
            for index in 0..collection.get_nbr_devices()? {
                let device = collection.get_device_at_index(index)?;
                sources.push(Source {
                    label: format!("{prefix}: {}", device.get_friendlyname()?),
                    id: Some(device.get_id()?),
                    loopback,
                });
            }
        }
        Ok(sources)
    })
    .join()
    .map_err(|_| "Lỗi liệt kê thiết bị âm thanh".to_string())?
    .map_err(|error| error.to_string())
}

struct Com;
impl Com {
    fn new() -> Result<Self, Error> {
        wasapi::initialize_mta().ok()?;
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: this guard balances a successful initialize_mta on this thread.
        unsafe {
            wasapi::deinitialize();
        }
    }
}

pub fn clock() -> Result<i64, Error> {
    let (mut count, mut frequency) = (0, 0);
    unsafe {
        QueryPerformanceCounter(&mut count)?;
        QueryPerformanceFrequency(&mut frequency)?;
    }
    Ok(((count as i128 * 10_000_000) / frequency as i128) as i64)
}

#[derive(Clone)]
pub struct AudioFile {
    pub path: PathBuf,
    pub origin: i64,
}

pub struct Session {
    stop: AtomicBool,
    peak: AtomicU32,
    result: Mutex<Option<Result<AudioFile, String>>>,
    completed: Condvar,
    pub path: PathBuf,
}
impl Session {
    pub fn start(source: Source, path: PathBuf) -> Arc<Self> {
        let session = Arc::new(Self {
            stop: AtomicBool::new(false),
            peak: AtomicU32::new(0),
            result: Mutex::new(None),
            completed: Condvar::new(),
            path,
        });
        let worker = session.clone();
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                capture(&source, &worker)
            }))
            .map_err(|_| "Luồng thu âm dừng bất thường".to_string())
            .and_then(|result| result.map_err(|error| error.to_string()));
            *worker
                .result
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(result);
            worker.completed.notify_all();
        });
        session
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn take_peak(&self) -> f32 {
        self.peak.swap(0, Ordering::Relaxed) as f32 / 32768.0
    }
    pub fn error(&self) -> Option<String> {
        self.result
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .and_then(|result| result.as_ref().err().cloned())
    }
    pub fn wait(&self) -> Result<AudioFile, Error> {
        let mut result = self
            .result
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while result.is_none() {
            result = self
                .completed
                .wait(result)
                .unwrap_or_else(|error| error.into_inner());
        }
        result.as_ref().unwrap().clone().map_err(Into::into)
    }
}

struct Wav {
    file: File,
    frames: u64,
}
impl Wav {
    fn new(path: &Path) -> Result<Self, Error> {
        let mut file = File::create_new(path)?;
        file.write_all(&[0; 44])?;
        Ok(Self { file, frames: 0 })
    }
    fn silence_until(&mut self, frames: u64) -> Result<(), Error> {
        let zeros = [0u8; 8192];
        while self.frames < frames {
            let count = (frames - self.frames).min(2048);
            self.append(&zeros[..(count * ALIGN) as usize])?;
        }
        Ok(())
    }
    fn append(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.frames * ALIGN + bytes.len() as u64 > u32::MAX as u64 - 36 {
            return Err("File WAV đạt giới hạn 4 GB. Hãy dừng và tạo phiên mới.".into());
        }
        self.file.seek(SeekFrom::End(0))?;
        self.file.write_all(bytes)?;
        self.frames += bytes.len() as u64 / ALIGN;
        Ok(())
    }
    fn append_at(&mut self, offset: u64, bytes: &[u8]) -> Result<(), Error> {
        self.silence_until(offset)?;
        let frames = bytes.len() as u64 / ALIGN;
        let skip = self.frames.saturating_sub(offset).min(frames) as usize * ALIGN as usize;
        self.append(&bytes[skip..])
    }
    fn finalize(&mut self) -> Result<(), Error> {
        let size = (self.frames * ALIGN) as u32;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(b"RIFF")?;
        self.file.write_all(&(size + 36).to_le_bytes())?;
        self.file.write_all(b"WAVEfmt ")?;
        self.file.write_all(&16u32.to_le_bytes())?;
        self.file.write_all(&1u16.to_le_bytes())?;
        self.file.write_all(&2u16.to_le_bytes())?;
        self.file.write_all(&(RATE as u32).to_le_bytes())?;
        self.file
            .write_all(&((RATE * ALIGN) as u32).to_le_bytes())?;
        self.file.write_all(&(ALIGN as u16).to_le_bytes())?;
        self.file.write_all(&16u16.to_le_bytes())?;
        self.file.write_all(b"data")?;
        self.file.write_all(&size.to_le_bytes())?;
        self.file.flush()?;
        Ok(())
    }
}
impl Drop for Wav {
    fn drop(&mut self) {
        let _ = self.finalize();
    }
}

#[derive(Default)]
struct PacketTimeline {
    anchor: Option<(u64, u64)>, // device frame index, WAV frame index
    started: bool,
}

impl PacketTimeline {
    fn offset(&mut self, info: &wasapi::BufferInfo, written: u64, clock_offset: u64) -> u64 {
        if info.flags.timestamp_error {
            // Neither device position nor QPC is reliable for this packet.
            // Keep its samples contiguous; re-anchor the next valid packet.
            self.anchor = None;
            let offset = if self.started { written } else { clock_offset };
            self.started = true;
            return offset;
        }
        if !info.flags.data_discontinuity
            && let Some((device, output)) = self.anchor
            && let Some(delta) = info.index.checked_sub(device)
        {
            // Device positions are sample-accurate. Repeated QPC conversion
            // would insert/drop samples when packet timestamps jitter.
            return output.saturating_add(delta);
        }
        let offset = if self.started && self.anchor.is_none() && !info.flags.data_discontinuity {
            written
        } else {
            clock_offset
        };
        self.anchor = Some((info.index, offset));
        self.started = true;
        offset
    }
}

fn open_source(source: &Source) -> Result<(wasapi::AudioClient, String), Error> {
    let enumerator = wasapi::DeviceEnumerator::new()?;
    let direction = if source.loopback {
        wasapi::Direction::Render
    } else {
        wasapi::Direction::Capture
    };
    let device = match &source.id {
        Some(id) => enumerator.get_device(id)?,
        None => enumerator.get_default_device(direction)?,
    };
    let name = format!("{} — {}", source.label, device.get_friendlyname()?);
    let mut client = device.get_iaudioclient()?;
    let format = wasapi::WaveFormat::new(16, 16, wasapi::SampleType::Int, RATE as usize, 2, None);
    client.initialize_client(
        &format,
        wasapi::Direction::Capture,
        wasapi::StreamMode::PollingShared {
            autoconvert: true,
            buffer_duration_hns: 1_000_000,
        },
        None,
    )?;
    Ok((client, name))
}

fn capture(source: &Source, session: &Session) -> Result<AudioFile, Error> {
    let _com = Com::new()?;
    let (client, name) = open_source(source)?;
    crate::journal::write_json(&session.path.with_extension("source.json"), &name)?;
    let capture = client.get_audiocaptureclient()?;
    let mut wav = Wav::new(&session.path)?;
    let origin = clock()?;
    crate::journal::write_json(&session.path.with_extension("origin.json"), &origin)?;
    client.start_stream()?;
    let mut timeline = PacketTimeline::default();
    let mut checkpoint = std::time::Instant::now();
    let result = (|| -> Result<(), Error> {
        while !session.stop.load(Ordering::Acquire) {
            while let Some(frames) = capture.get_next_packet_size()? {
                if frames == 0 {
                    break;
                }
                let mut bytes = vec![0; frames as usize * ALIGN as usize];
                let (count, info) = capture.read_from_device(&mut bytes)?;
                if count == 0 {
                    break;
                }
                let peak = pcm_peak(&bytes[..count as usize * ALIGN as usize]);
                session.peak.fetch_max(peak, Ordering::Relaxed);
                let timestamp = if info.flags.timestamp_error {
                    clock()? - count as i64 * 10_000_000 / RATE as i64
                } else {
                    info.timestamp as i64
                };
                let clock_offset =
                    ((timestamp - origin).max(0) as u128 * RATE as u128 / 10_000_000) as u64;
                let offset = timeline.offset(&info, wav.frames, clock_offset);
                wav.append_at(offset, &bytes[..count as usize * ALIGN as usize])?;
            }
            if checkpoint.elapsed() >= Duration::from_secs(5) {
                wav.finalize()?;
                wav.file.sync_data()?;
                wav.file.seek(SeekFrom::End(0))?;
                checkpoint = std::time::Instant::now();
            }
            thread::sleep(Duration::from_millis(5));
        }
        wav.silence_until(((clock()? - origin).max(0) as u128 * RATE as u128 / 10_000_000) as u64)?;
        Ok(())
    })();
    let stopped = client.stop_stream();
    wav.finalize()?;
    wav.file.sync_all()?;
    result?;
    stopped?;
    crate::journal::write_json(&session.path.with_extension("done.json"), &wav.frames)?;
    Ok(AudioFile {
        path: session.path.clone(),
        origin,
    })
}

fn pcm_peak(bytes: &[u8]) -> u32 {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs() as u32)
        .max()
        .unwrap_or(0)
}

pub fn repair_wav(path: &Path) -> Result<(), Error> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let length = file.metadata()?.len();
    if length < 44 || length - 44 > u32::MAX as u64 - 36 || (length - 44) % ALIGN != 0 {
        return Err("WAV tạm thiếu hoặc sai dữ liệu".into());
    }
    let mut wav = Wav {
        file,
        frames: (length - 44) / ALIGN,
    };
    wav.finalize()?;
    wav.file.sync_all()?;
    Ok(())
}

/// Mux the encoded video without decoding it through MediaComposition.
/// Keep both original inputs until the new MP4 is validated and published.
pub fn merge(
    video: &Path,
    output: &Path,
    audio: &AudioFile,
    video_origin: i64,
    _dimensions: (u32, u32),
) -> Result<(), Error> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    static MERGE_LOCK: Mutex<()> = Mutex::new(());
    let _merge = MERGE_LOCK
        .lock()
        .map_err(|_| "Luồng ghép âm thanh trước gặp sự cố")?;
    let roots = [
        std::env::current_exe()?
            .parent()
            .ok_or("Thiếu đường dẫn ứng dụng")?
            .to_path_buf(),
        std::env::current_dir()?,
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
    ];
    let executable = roots.iter()
        .map(|root| root.join("runtime/ffmpeg/bin/ffmpeg.exe"))
        .find(|path| path.is_file())
        .ok_or("Thiếu FFmpeg để ghép âm thanh. Chạy scripts/setup-ffmpeg.ps1 hoặc dùng gói ZIP đầy đủ.")?;
    let offset = video_origin
        .checked_sub(audio.origin)
        .ok_or("Timestamp âm thanh không hợp lệ")?;
    let seconds = offset.unsigned_abs() as f64 / 10_000_000.0;
    let filter = if offset >= 0 {
        format!("atrim=start={seconds:.7},asetpts=PTS-STARTPTS,apad")
    } else {
        // Delay in samples preserves sub-millisecond QPC alignment.
        let samples = (offset.unsigned_abs() as u128 * RATE as u128 / 10_000_000) as u64;
        format!("asetpts=PTS-STARTPTS,adelay={samples}S:all=1,apad")
    };
    let rendered = output.with_file_name(format!(
        "{}.{}.merging.mp4",
        output
            .file_stem()
            .ok_or("Thiếu tên video")?
            .to_string_lossy(),
        clock()?
    ));
    let result = Command::new(executable)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-i"])
        .arg(video)
        .arg("-i")
        .arg(&audio.path)
        .args(["-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-af"])
        .arg(filter)
        .args([
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-shortest",
            "-movflags",
            "+faststart",
        ])
        .arg(&rendered)
        .stdin(Stdio::null())
        .output()?;
    if !result.status.success() {
        return Err(format!(
            "Ghép video bằng FFmpeg thất bại ({}): {}. Giữ file tạm: {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim(),
            rendered.display()
        )
        .into());
    }
    crate::journal::valid_mp4(&rendered)?;
    crate::journal::sync_media(&rendered)?;
    crate::journal::publish(&rendered, output)?;
    std::fs::remove_file(video)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn meter_reads_both_channels_and_full_negative_pcm_range() {
        assert_eq!(super::pcm_peak(&[0, 0, 0, 0]), 0);
        assert_eq!(super::pcm_peak(&[0, 0, 0, 64]), 16384);
        assert_eq!(super::pcm_peak(&[0, 128, 255, 127]), 32768);
    }
    use super::*;
    use std::io::Read;

    #[test]
    fn packet_clock_jitter_does_not_insert_silence_or_cut_the_waveform() {
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("audio-jitter-{}.wav", std::process::id()));
        let mut expected = vec![0; 240 * ALIGN as usize];
        {
            let mut wav = Wav::new(&path).unwrap();
            let mut timeline = PacketTimeline::default();
            for packet in 0..200u64 {
                let mut samples = Vec::new();
                for index in packet * 480..(packet + 1) * 480 {
                    let sample = ((index as f64 * 997.0 * std::f64::consts::TAU / RATE as f64)
                        .sin()
                        * 12000.0) as i16;
                    samples.extend_from_slice(&sample.to_le_bytes());
                    samples.extend_from_slice(&(-sample).to_le_bytes());
                }
                let info = wasapi::BufferInfo::new(0, 5000 + packet * 480, 0);
                let jitter = if packet == 0 {
                    0
                } else {
                    [2, -2, 1, -1][packet as usize % 4]
                };
                let clock_offset = (240 + packet as i64 * 480 + jitter) as u64;
                let offset = timeline.offset(&info, wav.frames, clock_offset);
                wav.append_at(offset, &samples).unwrap();
                expected.extend_from_slice(&samples);
            }
        }
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[44..], expected);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn packet_timeline_preserves_actual_losses_and_resets_after_discontinuity() {
        let mut timeline = PacketTimeline::default();
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(0, 1000, 0), 0, 240),
            240
        );
        // One 480-frame packet was actually lost. Preserve the 480-frame gap.
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(0, 1960, 0), 720, 1201),
            1200
        );
        // A device reset invalidates the old frame counter; QPC restores timing.
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(1, 0, 0), 1680, 2400),
            2400
        );
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(0, 480, 0), 2880, 2882),
            2880
        );
    }

    #[test]
    fn invalid_packet_timestamps_do_not_create_large_gaps_or_discard_audio() {
        let mut timeline = PacketTimeline::default();
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(0, 1000, 0), 0, 240),
            240
        );
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(4, 0, 0), 720, 90000),
            720
        );
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(0, 1960, 0), 1200, 90000),
            1200
        );
        assert_eq!(
            timeline.offset(&wasapi::BufferInfo::new(0, 2440, 0), 1680, 90100),
            1680
        );
    }

    #[test]
    fn wav_header_and_silence_preserve_the_audio_timeline() {
        let folder = std::env::current_dir().unwrap().join("target");
        let path = folder.join(format!("audio-unit-{}.wav", std::process::id()));
        {
            let mut wav = Wav::new(&path).unwrap();
            wav.append(&[1, 0, 2, 0]).unwrap();
            wav.silence_until(4).unwrap();
            wav.append(&[3, 0, 4, 0]).unwrap();
            wav.finalize().unwrap();
        }
        let mut bytes = Vec::new();
        File::open(&path).unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 20);
        assert_eq!(&bytes[48..60], &[0; 12]);
        assert_eq!(&bytes[60..64], &[3, 0, 4, 0]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn wav_creation_does_not_overwrite_an_existing_recording() {
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("audio-existing-{}.wav", std::process::id()));
        std::fs::write(&path, b"keep").unwrap();
        assert!(Wav::new(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        std::fs::remove_file(path).unwrap();
    }
}
#[cfg(test)]
mod windows_tests {
    use super::*;
    #[test]
    #[ignore = "Requires a Windows default render endpoint; monitors peaks only, writes no audio"]
    fn live_level_monitor_starts_and_releases_the_endpoint() {
        let monitor = LevelMonitor::start(Source {
            label: "meter test".into(),
            id: None,
            loopback: true,
        });
        thread::sleep(Duration::from_millis(200));
        assert!(monitor.error().is_none(), "{:?}", monitor.error());
        assert!((0.0..=1.0).contains(&monitor.take_peak()));
        monitor.stop();
        let start = std::time::Instant::now();
        while !monitor.is_finished() && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(monitor.is_finished());
        assert!(monitor.error().is_none(), "{:?}", monitor.error());
    }
    #[test]
    #[ignore = "Needs RUST_RECORDER_TEST_VIDEO and RUST_RECORDER_TEST_AUDIO pointing to local media fixtures"]
    fn merges_real_windows_video_and_wav() {
        let video =
            PathBuf::from(std::env::var_os("RUST_RECORDER_TEST_VIDEO").expect("video fixture"));
        let audio =
            PathBuf::from(std::env::var_os("RUST_RECORDER_TEST_AUDIO").expect("audio fixture"));
        let folder = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "merge-fixture-{}-{}",
                std::process::id(),
                clock().unwrap()
            ));
        std::fs::create_dir_all(&folder).unwrap();
        let output = folder.join("integration-merged.mp4");
        // Preserve the fixture because successful merge consumes its silent input.
        let copy = folder.join("integration-input.mp4");
        std::fs::copy(&video, &copy).unwrap();
        merge(
            &copy,
            &output,
            &AudioFile {
                path: audio,
                origin: std::env::var("RUST_RECORDER_TEST_AUDIO_ORIGIN")
                    .ok()
                    .map(|value| value.parse().unwrap())
                    .unwrap_or(0),
            },
            std::env::var("RUST_RECORDER_TEST_VIDEO_ORIGIN")
                .ok()
                .map(|value| value.parse().unwrap())
                .unwrap_or(0),
            (1920, 1080),
        )
        .unwrap();
        assert!(output.metadata().unwrap().len() > 100);
        println!("Merged fixture: {}", output.display());
    }
}
