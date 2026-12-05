use crate::{journal, journal::Error};
use std::{
    collections::BTreeMap,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn tool(name: &str) -> Result<PathBuf, Error> {
    for root in [
        std::env::current_exe()?
            .parent()
            .ok_or("Thiếu thư mục ứng dụng")?
            .to_path_buf(),
        std::env::current_dir()?,
        PathBuf::from(env!("CARGO_MANIFEST_DIR")),
    ] {
        let path = root.join(format!("runtime/ffmpeg/bin/{name}.exe"));
        if path.is_file() {
            return Ok(path);
        }
    }
    Err(format!("Thiếu {name}. Hãy dùng gói ứng dụng đầy đủ.").into())
}

fn duration(path: &Path) -> Result<f64, Error> {
    let result = Command::new(tool("ffprobe")?)
        .creation_flags(0x08000000)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;
    if !result.status.success() {
        return Err(format!("Không đọc được thời lượng: {}", path.display()).into());
    }
    let value: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let seconds: f64 = value["format"]["duration"]
        .as_str()
        .ok_or("Thiếu thời lượng video")?
        .parse()?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err("Thời lượng video không hợp lệ".into());
    }
    Ok(seconds)
}

fn part_name(name: &str) -> Option<(u32, u32)> {
    let (screen, part) = name
        .strip_prefix("screen_")?
        .strip_suffix(".mp4")?
        .split_once("_part_")?;
    if screen.is_empty()
        || part.is_empty()
        || !screen
            .bytes()
            .chain(part.bytes())
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    Some((screen.parse().ok()?, part.parse().ok()?))
}

fn milliseconds(stamp: &str) -> Result<u64, Error> {
    let values = stamp
        .split([':', ','])
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()?;
    if values.len() != 4 || values[1] >= 60 || values[2] >= 60 || values[3] >= 1000 {
        return Err("Mốc SRT không hợp lệ".into());
    }
    Ok(((values[0] * 60 + values[1]) * 60 + values[2]) * 1000 + values[3])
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
fn subtitles(parts: &[(PathBuf, f64)]) -> Result<String, Error> {
    let mut result = String::new();
    let mut elapsed = 0.0;
    let mut index = 1;
    for (video, seconds) in parts {
        let path = video.with_extension("srt");
        if path.is_file() {
            let text = std::fs::read_to_string(path)?.replace("\r\n", "\n");
            for block in text.split("\n\n").filter(|block| !block.trim().is_empty()) {
                let mut lines = block.trim().lines();
                lines.next().ok_or("Thiếu số phụ đề")?;
                let (start, end) = lines
                    .next()
                    .and_then(|line| line.split_once(" --> "))
                    .ok_or("Sai định dạng SRT")?;
                let offset = (elapsed * 1000.0_f64).round() as u64;
                let start = milliseconds(start)? + offset;
                let end = milliseconds(end)? + offset;
                let caption = lines.collect::<Vec<_>>().join("\n");
                result.push_str(&format!(
                    "{index}\n{} --> {}\n{caption}\n\n",
                    stamp(start),
                    stamp(end)
                ));
                index += 1;
            }
        }
        elapsed += seconds;
    }
    Ok(result)
}

/// Called with the session lock held, after capture and transcription stop.
/// Commit all final files before removing any of the recoverable input segments.
pub struct Finished {
    pub videos: Vec<PathBuf>,
    pub subtitle_errors: Vec<String>,
}

pub fn finish(folder: &Path, retain_parts: bool) -> Result<Finished, Error> {
    let mut groups: BTreeMap<u32, BTreeMap<u32, PathBuf>> = BTreeMap::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".segment.json"))
        {
            continue;
        }
        let segment: journal::Segment = serde_json::from_slice(&std::fs::read(path)?)?;
        if segment.phase != "complete" {
            return Err("Còn đoạn ghi chưa hoàn tất; giữ các đoạn để phục hồi".into());
        }
        if segment.output.parent() != Some(folder) {
            return Err("Đường dẫn đoạn ghi nằm ngoài phiên".into());
        }
        let name = segment
            .output
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("Tên đoạn ghi không hợp lệ")?;
        let (screen, index) = part_name(name).ok_or("Tên đoạn ghi không hợp lệ")?;
        if screen == 0
            || index == 0
            || groups
                .entry(screen)
                .or_default()
                .insert(index, segment.output)
                .is_some()
        {
            return Err("Trùng hoặc sai số thứ tự đoạn ghi".into());
        }
    }
    if groups.is_empty() {
        return Err("Không có đoạn video để ghép".into());
    }
    for parts in groups.values() {
        if !parts.keys().copied().eq(1..=parts.len() as u32) {
            return Err("Thiếu đoạn video; giữ dữ liệu để phục hồi".into());
        }
    }
    let outputs: Vec<_> = groups
        .keys()
        .map(|screen| folder.join(format!("screen_{screen:02}.mp4")))
        .collect();
    let checkpoint = folder.join("joined.json");
    if checkpoint.is_file() {
        let names: Vec<String> = serde_json::from_slice(&std::fs::read(&checkpoint)?)?;
        if names
            != outputs
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        {
            return Err("Nhật ký ghép video không khớp phiên".into());
        }
        for output in &outputs {
            journal::valid_mp4(output)?;
        }
    } else {
        for (parts, output) in groups.values().zip(&outputs) {
            let bytes = parts
                .values()
                .try_fold(0u64, |sum, path| -> Result<u64, Error> {
                    journal::valid_mp4(path)?;
                    Ok(sum + path.metadata()?.len())
                })?;
            journal::check_space(folder, bytes + 1_000_000_000)?;
            let temporary = output.with_extension("joining.mp4");
            let timed = parts
                .values()
                .map(|path| Ok((path.clone(), duration(path)?)))
                .collect::<Result<Vec<_>, Error>>()?;
            if parts.len() == 1 {
                std::fs::copy(parts.values().next().unwrap(), &temporary)?;
            } else {
                let list = output.with_extension("concat.txt");
                let contents = timed
                    .iter()
                    .map(|(path, seconds)| {
                        format!(
                            "file '{}'\nduration {seconds:.9}\n",
                            path.file_name().unwrap().to_string_lossy()
                        )
                    })
                    .collect::<String>();
                std::fs::write(&list, contents)?;
                let result = Command::new(tool("ffmpeg")?)
                    .creation_flags(0x08000000)
                    .args([
                        "-hide_banner",
                        "-loglevel",
                        "error",
                        "-nostdin",
                        "-y",
                        "-f",
                        "concat",
                        "-safe",
                        "1",
                        "-i",
                    ])
                    .arg(&list)
                    .args(["-map", "0", "-c", "copy", "-movflags", "+faststart"])
                    .arg(&temporary)
                    .stdin(Stdio::null())
                    .output()?;
                if !result.status.success() {
                    return Err(format!(
                        "Ghép video dài: {}. Các đoạn gốc được giữ nguyên",
                        String::from_utf8_lossy(&result.stderr)
                    )
                    .into());
                }
                let _ = std::fs::remove_file(list);
            }
            journal::valid_mp4(&temporary)?;
            journal::sync_media(&temporary)?;
            journal::publish(&temporary, output)?;
        }
        journal::write_json(
            &checkpoint,
            &outputs
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
        )?;
    }
    // Subtitle failure must never prevent committing the completed video.
    // Retained parts also let recovery update SRT without rebuilding the video.
    let mut subtitle_errors = Vec::new();
    for (parts, output) in groups.values().zip(&outputs) {
        if !parts.values().all(|path| path.is_file()) {
            continue;
        }
        let result = (|| -> Result<(), Error> {
            let timed = parts
                .values()
                .map(|path| Ok((path.clone(), duration(path)?)))
                .collect::<Result<Vec<_>, Error>>()?;
            let srt = subtitles(&timed)?;
            if !srt.is_empty() {
                let temporary = output.with_extension("srt.new");
                std::fs::write(&temporary, srt)?;
                journal::sync_media(&temporary)?;
                journal::publish(&temporary, &output.with_extension("srt"))?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            subtitle_errors.push(format!("Phụ đề {}: {error}", output.display()));
        }
    }
    if !retain_parts && subtitle_errors.is_empty() {
        for part in groups.values().flat_map(|parts| parts.values()) {
            for path in [part.clone(), part.with_extension("srt")] {
                match std::fs::remove_file(path) {
                    Ok(()) => (),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }
    Ok(Finished {
        videos: outputs,
        subtitle_errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn finish(folder: &Path) -> Result<Vec<PathBuf>, Error> {
        let result = super::finish(folder, false)?;
        assert!(
            result.subtitle_errors.is_empty(),
            "{:?}",
            result.subtitle_errors
        );
        Ok(result.videos)
    }
    #[test]
    fn validates_segment_names_and_subtitle_timestamps() {
        assert_eq!(part_name("screen_01_part_00002.mp4"), Some((1, 2)));
        assert_eq!(part_name("../screen_01_part_00002.mp4"), None);
        assert_eq!(part_name("screen_01_part_foo.mp4"), None);
        assert_eq!(milliseconds("02:03:04,567").unwrap(), 7_384_567);
        assert!(milliseconds("00:70:00,000").is_err());
    }

    #[test]
    #[ignore = "Requires the bundled FFmpeg and FFprobe runtimes; generates synthetic media only"]
    fn joins_real_segments_subtitles_and_recovers_after_cleanup() {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("join-test-{}", crate::audio::clock().unwrap()));
        std::fs::create_dir_all(&root).unwrap();
        let mut inputs = Vec::new();
        for (index, color) in [(1, "red"), (2, "blue")] {
            let path = root.join(format!("screen_01_part_{index:05}.mp4"));
            let result = Command::new(tool("ffmpeg").unwrap())
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                ])
                .arg(format!("color=c={color}:s=160x90:r=15"))
                .args([
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:sample_rate=48000",
                    "-t",
                    "1",
                    "-c:v",
                    "mpeg4",
                    "-q:v",
                    "5",
                    "-c:a",
                    "aac",
                    "-ac",
                    "2",
                ])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            std::fs::write(
                path.with_extension("srt"),
                format!("1\n00:00:00,100 --> 00:00:00,800\nPhụ đề {index}\n\n"),
            )
            .unwrap();
            journal::Segment {
                video: path.with_extension("partial.mp4"),
                output: path.clone(),
                audio: None,
                origin: None,
                size: Some((160, 90)),
                phase: "complete".into(),
            }
            .save()
            .unwrap();
            inputs.push(path);
        }
        journal::write_json(
            &root.join("session.json"),
            &journal::Manifest {
                join_segments: true,
                phase: "interrupted".into(),
                segment_seconds: 1,
                sources: vec!["synthetic".into()],
            },
        )
        .unwrap();
        let output = root.join("screen_01.mp4");
        assert_eq!(finish(&root).unwrap(), vec![output.clone()]);
        assert!((duration(&output).unwrap() - 2.0).abs() < 0.1);
        let decoded = Command::new(tool("ffmpeg").unwrap())
            .args(["-v", "error", "-i"])
            .arg(&output)
            .args(["-f", "null", "NUL"])
            .output()
            .unwrap();
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        let srt = std::fs::read_to_string(output.with_extension("srt")).unwrap();
        assert!(srt.contains("00:00:00,100 --> 00:00:00,800\nPhụ đề 1"));
        assert!(
            srt.contains("2\n00:00:01,100 --> 00:00:01,800\nPhụ đề 2"),
            "{srt}"
        );
        assert!(
            inputs
                .iter()
                .all(|path| !path.exists() && !path.with_extension("srt").exists())
        );
        let before = std::fs::read(&output).unwrap();
        assert_eq!(finish(&root).unwrap(), vec![output.clone()]);
        journal::archive_internal(&root).unwrap();
        let mut recovered = Vec::new();
        journal::recover(&root, |path| recovered.push(path)).unwrap();
        assert_eq!(recovered, vec![output.clone()]);
        assert_eq!(before, std::fs::read(output).unwrap());

        let single = root.join("single-silent-source");
        std::fs::create_dir(&single).unwrap();
        let input = single.join("screen_01_part_00001.mp4");
        let silent = Command::new(tool("ffmpeg").unwrap())
            .args(["-v", "error", "-i"])
            .arg(root.join("screen_01.mp4"))
            .args(["-map", "0:v:0", "-c", "copy", "-an"])
            .arg(&input)
            .output()
            .unwrap();
        assert!(silent.status.success());
        journal::Segment {
            video: input.with_extension("partial.mp4"),
            output: input.clone(),
            audio: None,
            origin: None,
            size: Some((160, 90)),
            phase: "complete".into(),
        }
        .save()
        .unwrap();
        assert_eq!(finish(&single).unwrap(), vec![single.join("screen_01.mp4")]);
        assert!(!input.exists());
        assert!((duration(&single.join("screen_01.mp4")).unwrap() - 2.0).abs() < 0.1);

        // A failing recognizer and malformed SRT must still leave a finished
        // video; recovery can later repair subtitles without rejoining media.
        let pending = root.join("pending-srt");
        std::fs::create_dir(&pending).unwrap();
        let part = pending.join("screen_01_part_00001.mp4");
        std::fs::write(&part, &before).unwrap();
        std::fs::write(part.with_extension("srt"), "broken subtitle").unwrap();
        journal::Segment {
            video: part.with_extension("partial.mp4"),
            output: part.clone(),
            audio: None,
            origin: None,
            size: Some((160, 90)),
            phase: "complete".into(),
        }
        .save()
        .unwrap();
        journal::write_json(
            &pending.join("session.json"),
            &journal::Manifest {
                join_segments: true,
                phase: "interrupted".into(),
                segment_seconds: 1,
                sources: vec!["synthetic".into()],
            },
        )
        .unwrap();
        std::fs::write(
            pending.join("transcription-config.json"),
            "invalid recognizer JSON",
        )
        .unwrap();
        let mut saved = Vec::new();
        assert!(journal::recover(&pending, |path| saved.push(path)).is_err());
        let long_video = pending.join("screen_01.mp4");
        assert!(saved.contains(&long_video));
        assert!(part.is_file());
        let complete = std::fs::read(&long_video).unwrap();
        journal::valid_mp4(&long_video).unwrap();
        std::fs::remove_file(pending.join("_internal/transcription-config.json")).unwrap();
        std::fs::write(
            part.with_extension("srt"),
            "1\n00:00:00,100 --> 00:00:00,800\nĐã phục hồi\n\n",
        )
        .unwrap();
        journal::recover(&pending, |_| {}).unwrap();
        assert_eq!(complete, std::fs::read(&long_video).unwrap());
        assert!(
            std::fs::read_to_string(long_video.with_extension("srt"))
                .unwrap()
                .contains("Đã phục hồi")
        );
        assert!(!part.exists());

        let broken = root.join("broken");
        std::fs::create_dir(&broken).unwrap();
        let first = broken.join("screen_01_part_00001.mp4");
        let second = broken.join("screen_01_part_00002.mp4");
        std::fs::write(&first, &before).unwrap();
        std::fs::write(&second, b"broken mp4").unwrap();
        for path in [&first, &second] {
            journal::Segment {
                video: path.with_extension("partial.mp4"),
                output: path.clone(),
                audio: None,
                origin: None,
                size: Some((160, 90)),
                phase: "complete".into(),
            }
            .save()
            .unwrap();
        }
        assert!(finish(&broken).is_err());
        assert_eq!(std::fs::read(first).unwrap(), before);
        assert_eq!(std::fs::read(second).unwrap(), b"broken mp4");
    }
}
