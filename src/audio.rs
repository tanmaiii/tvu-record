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
use windows::{
    Foundation::TimeSpan,
    Media::{
        Editing::{BackgroundAudioTrack, MediaClip, MediaComposition},
        Transcoding::TranscodeFailureReason,
    },
    Storage::{CreationCollisionOption, StorageFile, StorageFolder},
    Win32::{
        Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
        System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
    core::HSTRING,
};

type Error = Box<dyn std::error::Error + Send + Sync>;
const RATE: u64 = 48_000;
const ALIGN: u64 = 4; // PCM16 stereo

#[derive(Clone)]
pub struct Source {
    pub label: String,
    pub id: Option<String>,
    pub loopback: bool,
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

fn capture(source: &Source, session: &Session) -> Result<AudioFile, Error> {
    let _com = Com::new()?;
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
    crate::journal::write_json(
        &session.path.with_extension("source.json"),
        &format!("{} — {}", source.label, device.get_friendlyname()?),
    )?;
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
    let capture = client.get_audiocaptureclient()?;
    let mut wav = Wav::new(&session.path)?;
    let origin = clock()?;
    crate::journal::write_json(&session.path.with_extension("origin.json"), &origin)?;
    client.start_stream()?;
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
                let offset =
                    ((timestamp - origin).max(0) as u128 * RATE as u128 / 10_000_000) as u64;
                wav.silence_until(offset)?;
                let skip =
                    wav.frames.saturating_sub(offset).min(count as u64) as usize * ALIGN as usize;
                wav.append(&bytes[skip..count as usize * ALIGN as usize])?;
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

/// Render to a new file, then replace the requested destination only after success.
pub fn merge(
    video: &Path,
    output: &Path,
    audio: &AudioFile,
    video_origin: i64,
    dimensions: (u32, u32),
) -> Result<(), Error> {
    static MERGE_LOCK: Mutex<()> = Mutex::new(());
    let _merge = MERGE_LOCK
        .lock()
        .map_err(|_| "Luồng ghép âm thanh trước gặp sự cố")?;
    let _com = Com::new()?;
    let video_file =
        StorageFile::GetFileFromPathAsync(&HSTRING::from(video.to_string_lossy().as_ref()))?
            .join()?;
    let audio_file =
        StorageFile::GetFileFromPathAsync(&HSTRING::from(audio.path.to_string_lossy().as_ref()))?
            .join()?;
    let clip = MediaClip::CreateFromFileAsync(&video_file)?
        .join()
        .map_err(|error| format!("Đọc video: {error}"))?;
    clip.SetVolume(0.0)?;
    let track = BackgroundAudioTrack::CreateFromFileAsync(&audio_file)?
        .join()
        .map_err(|error| format!("Đọc WAV: {error}"))?;
    let offset = video_origin - audio.origin;
    if offset >= 0 {
        let duration = track.OriginalDuration()?.Duration;
        if offset >= duration {
            return Err("Âm thanh không có khoảng thời gian trùng với video".into());
        }
        track.SetTrimTimeFromStart(TimeSpan { Duration: offset })?;
    } else {
        track.SetDelay(TimeSpan { Duration: -offset })?;
    }
    let trim_start = offset.max(0);
    let delay = (-offset).max(0);
    let available = (clip.OriginalDuration()?.Duration - delay).max(0);
    if available == 0 {
        return Err("Âm thanh bắt đầu sau khi video kết thúc".into());
    }
    let trim_end = (track.OriginalDuration()?.Duration - trim_start - available).max(0);
    track.SetTrimTimeFromEnd(TimeSpan { Duration: trim_end })?;
    let composition = MediaComposition::new()?;
    composition.Clips()?.Append(&clip)?;
    composition.BackgroundAudioTracks()?.Append(&track)?;
    let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(
        output
            .parent()
            .ok_or("Thiếu thư mục đầu ra")?
            .to_string_lossy()
            .as_ref(),
    ))?
    .join()?;
    let name = format!(
        "{}.merging.mp4",
        output
            .file_stem()
            .ok_or("Thiếu tên video")?
            .to_string_lossy()
    );
    let destination = folder
        .CreateFileAsync(
            &HSTRING::from(&name),
            CreationCollisionOption::GenerateUniqueName,
        )?
        .join()?;
    let rendered = PathBuf::from(destination.Path()?.to_string());
    let profile = composition.CreateDefaultEncodingProfile()?;
    profile.Video()?.SetWidth(dimensions.0)?;
    profile.Video()?.SetHeight(dimensions.1)?;
    let result = composition
        .RenderToFileWithProfileAsync(
            &destination,
            windows::Media::Editing::MediaTrimmingPreference::Precise,
            &profile,
        )?
        .join()
        .map_err(|error| format!("Ghép video: {error}"))?;
    if result != TranscodeFailureReason::None {
        return Err(format!(
            "Ghép âm thanh thất bại: {result:?}. File tạm: {}",
            rendered.display()
        )
        .into());
    }
    // Release WinRT references before renaming.
    drop(destination);
    drop(composition);
    drop(track);
    drop(clip);
    drop(video_file);
    drop(audio_file);
    crate::journal::valid_mp4(&rendered)?;
    crate::journal::sync_media(&rendered)?;
    let from: Vec<u16> = rendered.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = output.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        MoveFileExW(
            windows::core::PCWSTR(from.as_ptr()),
            windows::core::PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )?;
    }
    std::fs::remove_file(video)?;
    Ok(())
}
use std::os::windows::ffi::OsStrExt;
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
    #[ignore = "Needs RUST_RECORDER_TEST_VIDEO and RUST_RECORDER_TEST_AUDIO pointing to local media fixtures"]
    fn merges_real_windows_video_and_wav() {
        let video =
            PathBuf::from(std::env::var_os("RUST_RECORDER_TEST_VIDEO").expect("video fixture"));
        let audio =
            PathBuf::from(std::env::var_os("RUST_RECORDER_TEST_AUDIO").expect("audio fixture"));
        let output = video.with_file_name("integration-merged.mp4");
        // Preserve the fixture because successful merge consumes its silent input.
        let copy = video.with_file_name("integration-input.mp4");
        std::fs::copy(&video, &copy).unwrap();
        merge(
            &copy,
            &output,
            &AudioFile {
                path: audio,
                origin: 0,
            },
            0,
            (1920, 1080),
        )
        .unwrap();
        assert!(output.metadata().unwrap().len() > 100);
        println!("Merged fixture: {}", output.display());
    }
}
