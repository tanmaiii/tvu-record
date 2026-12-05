use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    },
    core::PCWSTR,
};
pub type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Serialize, Deserialize)]
pub struct Segment {
    pub video: PathBuf,
    pub output: PathBuf,
    pub audio: Option<PathBuf>,
    pub origin: Option<i64>,
    pub size: Option<(u32, u32)>,
    pub phase: String,
}
impl Segment {
    pub fn journal(&self) -> PathBuf {
        self.output.with_extension("segment.json")
    }
    pub fn save(&self) -> Result<(), Error> {
        write_json(&self.journal(), self)
    }
}

pub fn publish(from: &Path, to: &Path) -> Result<(), Error> {
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: null-terminated UTF-16 paths remain alive throughout the call.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )?;
    }
    Ok(())
}
pub fn write_json<T: Serialize>(path: &Path, data: &T) -> Result<(), Error> {
    let temp = path.with_extension("json.new");
    let mut file = File::create(&temp)?;
    file.write_all(&serde_json::to_vec_pretty(data)?)?;
    file.sync_all()?;
    drop(file);
    publish(&temp, path)
}

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub join_segments: bool,
    pub phase: String,
    pub segment_seconds: u64,
    pub sources: Vec<String>,
}

pub fn lock(folder: &Path) -> Result<File, Error> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .attributes(2) // FILE_ATTRIBUTE_HIDDEN: the lock is internal, not a recording.
        .share_mode(0)
        .open(folder.join("session.lock"))?)
}

fn registry() -> PathBuf {
    // Preserve the legacy location so renamed builds can recover old sessions.
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("RustRecorder")
        .join("sessions")
}
pub fn register(folder: &Path) -> Result<(), Error> {
    let registry = registry();
    std::fs::create_dir_all(&registry)?;
    let name = format!("{}-{}.json", std::process::id(), crate::audio::clock()?);
    write_json(&registry.join(name), &folder.to_path_buf())
}
pub fn pending() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Ok(entries) = std::fs::read_dir(registry()) {
        for entry in entries.flatten() {
            if entry.path().extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let folder = std::fs::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<PathBuf>(&bytes).ok());
            if let Some(folder) = folder {
                let manifest = std::fs::read(folder.join("session.json"))
                    .or_else(|_| std::fs::read(folder.join("_internal/session.json")))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok());
                if manifest.is_some_and(|manifest| manifest.phase != "complete")
                    && lock(&folder).is_ok()
                    && !folders.contains(&folder)
                {
                    folders.push(folder);
                }
            }
        }
    }
    folders
}
pub fn free_space(folder: &Path) -> Result<u64, Error> {
    let path: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0;
    // SAFETY: a valid null-terminated directory and writable output pointer.
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut available), None, None)?;
    }
    Ok(available)
}
pub fn check_space(folder: &Path, reserve: u64) -> Result<(), Error> {
    let available = free_space(folder)?;
    if available < reserve {
        return Err(format!(
            "Ổ đĩa còn {:.2} GB, cần giữ ít nhất {:.2} GB để hoàn tất đoạn ghi",
            available as f64 / 1e9,
            reserve as f64 / 1e9
        )
        .into());
    }
    Ok(())
}
pub fn sync_media(path: &Path) -> Result<(), Error> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?
        .sync_all()?;
    Ok(())
}
pub fn valid_mp4(path: &Path) -> Result<(), Error> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let (mut position, mut movie, mut media) = (0, false, false);
    while position + 8 <= length {
        file.seek(SeekFrom::Start(position))?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let mut size = u32::from_be_bytes(header[..4].try_into()?) as u64;
        let mut minimum = 8;
        if size == 1 {
            let mut large = [0; 8];
            file.read_exact(&mut large)?;
            size = u64::from_be_bytes(large);
            minimum = 16;
        }
        if size == 0 {
            size = length - position;
        }
        if size < minimum || size > length - position {
            return Err("Đoạn MP4 chưa hoàn tất hoặc bị hỏng".into());
        }
        movie |= &header[4..] == b"moov";
        media |= &header[4..] == b"mdat";
        position += size;
    }
    if !movie || !media {
        return Err("Đoạn MP4 thiếu dữ liệu hoặc metadata moov; chưa thể tự phục hồi".into());
    }
    Ok(())
}

pub fn recover(folder: &Path, mut saved: impl FnMut(PathBuf)) -> Result<(), Error> {
    let _lock = lock(folder)?;
    restore_internal(folder)?;
    let mut errors = Vec::new();
    let mut audio_paths = Vec::new();
    let mut journal_count = 0;
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".segment.json"))
        {
            continue;
        }
        journal_count += 1;
        let mut segment: Segment = serde_json::from_slice(&std::fs::read(&path)?)?;
        let inside = |path: &Path| path.parent().is_some_and(|parent| parent == folder);
        if !inside(&segment.video)
            || !inside(&segment.output)
            || segment.audio.as_ref().is_some_and(|audio| !inside(audio))
        {
            errors.push(format!(
                "Nhật ký chứa đường dẫn ngoài thư mục phiên: {}",
                path.display()
            ));
            continue;
        }
        if let Some(audio) = &segment.audio {
            audio_paths.push(audio.clone());
        }
        if segment.phase == "complete" {
            continue;
        }
        let result = (|| -> Result<(), Error> {
            if !segment.video.exists() {
                valid_mp4(&segment.output)?;
            } else {
                valid_mp4(&segment.video)?;
                if let Some(audio) = &segment.audio {
                    crate::audio::repair_wav(audio)?;
                    let origin: i64 = serde_json::from_slice(&std::fs::read(
                        audio.with_extension("origin.json"),
                    )?)?;
                    crate::audio::merge(
                        &segment.video,
                        &segment.output,
                        &crate::audio::AudioFile {
                            path: audio.clone(),
                            origin,
                        },
                        segment.origin.ok_or("Thiếu timestamp video")?,
                        segment.size.ok_or("Thiếu kích thước video")?,
                    )?;
                } else {
                    publish(&segment.video, &segment.output)?;
                }
            }
            segment.phase = "complete".into();
            segment.save()?;
            saved(segment.output.clone());
            Ok(())
        })();
        if let Err(error) = result {
            errors.push(format!("{}: {error}", segment.output.display()));
        }
    }
    if journal_count == 0 {
        return Err("Phiên chưa có nhật ký đoạn để phục hồi".into());
    }
    let manifest_path = folder.join("session.json");
    let mut manifest: Manifest = serde_json::from_slice(&std::fs::read(&manifest_path)?)?;
    let mut media_ready = errors.is_empty();
    let mut early_outputs = Vec::new();
    if media_ready && manifest.join_segments && folder.join("transcription-config.json").is_file() {
        match crate::assemble::finish(folder, true) {
            Ok(result) => {
                early_outputs = result.videos;
                for output in &early_outputs {
                    saved(output.clone());
                }
            }
            Err(error) => {
                media_ready = false;
                errors.push(format!("Hoàn tất video dài: {error}"));
            }
        }
    }
    if let Err(error) = crate::transcribe::recover(folder) {
        errors.push(format!("Phụ đề SRT: {error}"));
    }
    if !media_ready {
        return Err(errors.join("\n").into());
    }
    if manifest.join_segments {
        let result = crate::assemble::finish(folder, !errors.is_empty())?;
        errors.extend(result.subtitle_errors);
        for output in result.videos {
            if !early_outputs.contains(&output) {
                saved(output);
            }
        }
    }
    if errors.is_empty() {
        for path in audio_paths {
            cleanup_audio(&path);
        }
    }
    manifest.phase = if errors.is_empty() {
        "complete"
    } else {
        "interrupted"
    }
    .into();
    write_json(&manifest_path, &manifest)?;
    archive_internal(folder)?;
    if !errors.is_empty() {
        return Err(errors.join("\n").into());
    }
    Ok(())
}

/// Keep recovery state without cluttering the user's media folder.
/// Call only while holding the session lock, after all workers have stopped.
pub fn archive_internal(folder: &Path) -> Result<(), Error> {
    let internal = folder.join("_internal");
    std::fs::create_dir_all(&internal)?;
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        let name = path.file_name().unwrap().to_string_lossy();
        let technical = name.ends_with(".json")
            || name == "transcription-work"
            || (name.starts_with("part_") && name.ends_with(".srt"))
            || (name.ends_with(".srt") && path.metadata()?.len() == 0);
        if technical {
            let target = internal.join(path.file_name().unwrap());
            if target.exists() {
                return Err(format!("File nội bộ đã tồn tại: {}", target.display()).into());
            }
            std::fs::rename(path, target)?;
        }
    }
    Ok(())
}

fn restore_internal(folder: &Path) -> Result<(), Error> {
    let internal = folder.join("_internal");
    if !internal.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(&internal)? {
        let path = entry?.path();
        let target = folder.join(path.file_name().unwrap());
        if target.exists() {
            return Err(format!("File phục hồi đã tồn tại: {}", target.display()).into());
        }
        std::fs::rename(path, target)?;
    }
    std::fs::remove_dir(internal)?;
    Ok(())
}

#[cfg(test)]
mod archive_tests {
    use super::*;
    #[test]
    fn archives_metadata_and_empty_subtitles_but_restores_for_recovery() {
        let folder = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "archive-{}-{}",
                std::process::id(),
                crate::audio::clock().unwrap()
            ));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("session.json"), b"{}").unwrap();
        std::fs::write(folder.join("transcript.srt"), b"").unwrap();
        std::fs::write(folder.join("screen_01.srt"), b"subtitle").unwrap();
        std::fs::write(folder.join("screen_01.mp4"), b"video").unwrap();
        archive_internal(&folder).unwrap();
        assert!(folder.join("_internal/session.json").is_file());
        assert!(!folder.join("transcript.srt").exists());
        assert!(folder.join("screen_01.srt").is_file());
        assert!(folder.join("screen_01.mp4").is_file());
        restore_internal(&folder).unwrap();
        assert!(folder.join("session.json").is_file());
        assert!(folder.join("transcript.srt").is_file());
        archive_internal(&folder).unwrap();
        archive_internal(&folder).unwrap();
    }
}
pub fn cleanup_audio(path: &Path) {
    for path in [
        path.to_path_buf(),
        path.with_extension("origin.json"),
        path.with_extension("done.json"),
    ] {
        if let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Giữ file tạm {}: {error}", path.display());
        }
    }
}

pub fn check_memory(limit: usize) -> Result<(), Error> {
    use windows::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };
    let mut memory = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: the extended structure starts with PROCESS_MEMORY_COUNTERS and cb matches its allocation.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            memory.cb,
        )?;
    }
    if memory.PrivateUsage > limit {
        return Err("Bộ nhớ bộ mã hóa tăng quá giới hạn; dừng để lưu các đoạn hiện có".into());
    }
    Ok(())
}

pub struct Awake;
impl Awake {
    pub fn new() -> Result<Self, Error> {
        use windows::Win32::System::Power::*;
        // SAFETY: execution state belongs to this coordinator thread.
        if unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)
        }
        .0 == 0
        {
            return Err("Không ngăn được máy tự ngủ".into());
        }
        Ok(Self)
    }
}
impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: reset only this thread's power request, without changing system settings.
        unsafe {
            windows::Win32::System::Power::SetThreadExecutionState(
                windows::Win32::System::Power::ES_CONTINUOUS,
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn folder(name: &str) -> PathBuf {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("journal-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }
    #[test]
    fn incomplete_mp4_is_rejected_and_kept() {
        let root = folder("incomplete");
        let path = root.join("partial.mp4");
        std::fs::write(&path, [0, 0, 0, 12, b'm', b'd', b'a', b't', 1, 2, 3, 4]).unwrap();
        assert!(valid_mp4(&path).is_err());
        assert!(path.exists());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn a_live_session_cannot_be_recovered_by_another_instance() {
        let root = folder("locked");
        let first = lock(&root).unwrap();
        assert!(lock(&root).is_err());
        drop(first);
        assert!(lock(&root).is_ok());
        std::fs::remove_file(root.join("session.lock")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn journals_are_atomically_replaced_and_empty_sessions_remain_interrupted() {
        let root = folder("manifest");
        let path = root.join("session.json");
        let manifest = Manifest {
            join_segments: false,
            phase: "interrupted".into(),
            segment_seconds: 900,
            sources: vec!["test".into()],
        };
        write_json(&path, &manifest).unwrap();
        write_json(&path, &manifest).unwrap();
        assert!(recover(&root, |_| {}).is_err());
        let saved: Manifest = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.phase, "interrupted");
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(root.join("session.lock")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
