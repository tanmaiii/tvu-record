use crate::{audio, journal, recorder};
use journal::Error;
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

struct Track {
    events: mpsc::Receiver<recorder::Event>,
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<()>>,
    saved: bool,
}
struct Batch {
    audio: Option<Arc<audio::Session>>,
    tracks: Vec<Track>,
    started: Instant,
    stopped: bool,
    failed: bool,
    retain_audio: bool,
}
impl Batch {
    fn start(
        sources: &[recorder::Source],
        folder: &std::path::Path,
        index: u64,
        audio: &Option<audio::Source>,
        fps: u32,
        retain_audio: bool,
    ) -> Self {
        let audio = audio.clone().map(|source| {
            audio::Session::start(source, folder.join(format!("part_{index:05}.wav")))
        });
        let tracks = sources
            .iter()
            .enumerate()
            .map(|(screen, source)| {
                let output = folder.join(format!("screen_{:02}_part_{index:05}.mp4", screen + 1));
                let (sender, events) = mpsc::channel();
                let (stop, receiver) = mpsc::channel();
                let worker =
                    recorder::spawn(source.clone(), output, audio.clone(), fps, sender, receiver);
                Track {
                    events,
                    stop: Some(stop),
                    worker: Some(worker),
                    saved: false,
                }
            })
            .collect();
        Self {
            audio,
            tracks,
            started: Instant::now(),
            stopped: false,
            failed: false,
            retain_audio,
        }
    }
    fn stop(&mut self) {
        self.stopped = true;
        if let Some(audio) = &self.audio {
            audio.stop();
        }
        for track in &mut self.tracks {
            if let Some(stop) = track.stop.take() {
                let _ = stop.send(());
            }
        }
    }
    fn poll(&mut self, events: &mpsc::Sender<recorder::Event>, errors: &mut Vec<String>) {
        if let Some(error) = self.audio.as_ref().and_then(|audio| audio.error())
            && !self.failed
        {
            errors.push(error);
            self.failed = true;
        }
        for track in &mut self.tracks {
            if track
                .worker
                .as_ref()
                .is_some_and(|worker| worker.is_finished())
                && let Some(worker) = track.worker.take()
                && worker.join().is_err()
            {
                self.failed = true;
                errors.push("Luồng ghi dừng bất thường".into());
            }
            while let Ok(event) = track.events.try_recv() {
                match event {
                    recorder::Event::Saved(path) => {
                        track.saved = true;
                        let _ = events.send(recorder::Event::SegmentSaved(path));
                    }
                    recorder::Event::Finalizing if !self.stopped => {
                        self.failed = true;
                        errors.push("Nguồn ghi đã đóng; đang lưu các đoạn còn lại".into());
                    }
                    recorder::Event::Failed(error) => {
                        self.failed = true;
                        errors.push(error);
                    }
                    recorder::Event::Cancelled => {
                        self.failed = true;
                        errors.push("Đoạn ghi bị hủy".into());
                    }
                    _ => {}
                }
            }
            if track.worker.is_none() && !track.saved && !self.failed {
                self.failed = true;
                errors.push("Luồng ghi dừng trước khi lưu đoạn".into());
            }
        }
    }
    fn done(&self) -> bool {
        self.tracks.iter().all(|track| track.worker.is_none())
    }
    fn cleanup(&self) {
        if !self.failed
            && !self.retain_audio
            && let Some(audio) = &self.audio
        {
            journal::cleanup_audio(&audio.path);
        }
    }
}
impl Drop for Batch {
    fn drop(&mut self) {
        self.stop();
        for track in &mut self.tracks {
            if let Some(worker) = track.worker.take() {
                let _ = worker.join();
            }
        }
    }
}

pub struct Options {
    pub fps: u32,
    pub interval: Duration,
    pub transcription: Option<crate::transcribe::Config>,
}

pub fn spawn(
    sources: Vec<recorder::Source>,
    folder: PathBuf,
    audio: Option<audio::Source>,
    options: Options,
    events: mpsc::Sender<recorder::Event>,
    stop: mpsc::Receiver<()>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let result = run(sources, folder, audio, options, &events, stop);
        if let Err(error) = result {
            let _ = events.send(recorder::Event::Failed(error.to_string()));
        }
    })
}
fn reserve(folder: &std::path::Path, with_audio: bool) -> u64 {
    let partials = if with_audio {
        std::fs::read_dir(folder)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".partial.mp4")
            })
            .filter_map(|entry| entry.metadata().ok())
            .map(|meta| meta.len())
            .sum()
    } else {
        0
    };
    1_000_000_000 + partials
}
fn run(
    sources: Vec<recorder::Source>,
    folder: PathBuf,
    audio: Option<audio::Source>,
    options: Options,
    events: &mpsc::Sender<recorder::Event>,
    stop: mpsc::Receiver<()>,
) -> Result<(), Error> {
    let Options {
        fps,
        interval,
        transcription,
    } = options;
    if transcription.is_some() && audio.is_none() {
        return Err("Xuất SRT cần bật ghi âm thanh".into());
    }
    if sources.is_empty() || interval.is_zero() {
        return Err("Phiên ghi cần nguồn và thời lượng đoạn hợp lệ".into());
    }
    let _lock = journal::lock(&folder)?;
    let _awake = journal::Awake::new()?;
    journal::check_space(
        &folder,
        1_000_000_000
            + sources.len() as u64 * 15_000_000 * interval.as_secs() / 8
                * if audio.is_some() { 2 } else { 1 },
    )?;
    let mut manifest = journal::Manifest {
        join_segments: true,
        phase: "recording".into(),
        segment_seconds: interval.as_secs(),
        sources: sources
            .iter()
            .map(|source| source.name().to_owned())
            .collect(),
    };
    journal::write_json(&folder.join("session.json"), &manifest)?;
    journal::register(&folder)?;
    let transcription = transcription
        .map(|config| crate::transcribe::Session::start(folder.clone(), config, events.clone()))
        .transpose()?;
    let mut index = 1;
    let mut active = Batch::start(
        &sources,
        &folder,
        index,
        &audio,
        fps,
        transcription.is_some(),
    );
    let mut pending: Option<Batch> = None;
    let mut errors = Vec::new();
    let mut stopping = false;
    let mut checked = Instant::now();
    let _ = events.send(recorder::Event::Recording);
    loop {
        active.poll(events, &mut errors);
        if !stopping && let Some(audio) = &active.audio {
            let _ = events.send(recorder::Event::AudioLevel(audio.take_peak()));
        }
        if let Some(batch) = &mut pending {
            batch.poll(events, &mut errors);
        }
        if pending.as_ref().is_some_and(|batch| batch.done()) {
            pending.take().unwrap().cleanup();
        }
        if !stopping && checked.elapsed() >= Duration::from_secs(2) {
            checked = Instant::now();
            if let Err(error) = journal::check_memory(2_000_000_000 + sources.len() * 256_000_000) {
                errors.push(error.to_string());
            }
            if let Err(error) = journal::check_space(&folder, reserve(&folder, audio.is_some())) {
                errors.push(error.to_string());
            }
        }
        if !stopping
            && (!errors.is_empty() || !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)))
        {
            stopping = true;
            active.stop();
            if let Some(batch) = &mut pending {
                batch.stop();
            }
            let _ = events.send(recorder::Event::Finalizing);
        }
        if stopping && active.done() && pending.is_none() {
            active.cleanup();
            break;
        }
        if !stopping && active.started.elapsed() >= interval {
            if pending.is_some() {
                errors.push("Ghép đoạn trước chưa kịp hoàn tất. Dừng an toàn để tránh tích tụ bộ nhớ và file tạm".into());
            } else {
                active.stop();
                let next = Batch::start(
                    &sources,
                    &folder,
                    index + 1,
                    &audio,
                    fps,
                    transcription.is_some(),
                );
                pending = Some(std::mem::replace(&mut active, next));
                index += 1;
                let _ = events.send(recorder::Event::Notice(
                    "Đang ghi • đang lưu dữ liệu dự phòng".into(),
                ));
            }
        }
        thread::sleep(Duration::from_millis(40));
    }
    let mut media_ready = errors.is_empty();
    // Save the long video before waiting for a potentially slow or failing SRT
    // worker. Keep segments until the subtitle pass finishes or can be retried.
    if media_ready && transcription.is_some() {
        let _ = events.send(recorder::Event::Notice("Đang ghép thành video dài…".into()));
        match crate::assemble::finish(&folder, true) {
            Ok(result) => {
                let _ = events.send(recorder::Event::VideosJoined(result.videos));
            }
            Err(error) => {
                media_ready = false;
                errors.push(format!("Hoàn tất video dài: {error}"));
            }
        }
    }
    if let Some(transcription) = transcription {
        let _ = events.send(recorder::Event::Notice("Đang hoàn tất file SRT…".into()));
        if let Err(error) = transcription.finish() {
            errors.push(format!("Xuất SRT: {error}. Giữ WAV để phục hồi"));
        }
    }
    if media_ready {
        let _ = events.send(recorder::Event::Notice(
            "Đang ghép thành video dài… Vui lòng chờ lưu xong".into(),
        ));
        match crate::assemble::finish(&folder, !errors.is_empty()) {
            Ok(result) => {
                errors.extend(result.subtitle_errors);
                let _ = events.send(recorder::Event::VideosJoined(result.videos));
            }
            Err(error) => errors.push(format!("Hoàn tất video dài: {error}")),
        }
    }
    manifest.phase = if errors.is_empty() {
        "complete"
    } else {
        "interrupted"
    }
    .into();
    journal::write_json(&folder.join("session.json"), &manifest)?;
    journal::archive_internal(&folder)?;
    if !errors.is_empty() {
        return Err(format!(
            "{}\nVideo và dữ liệu phục hồi được giữ tại {}",
            errors.join("\n"),
            folder.display()
        )
        .into());
    }
    let _ = events.send(recorder::Event::Saved(folder));
    Ok(())
}

pub fn recover(folders: Vec<PathBuf>, events: mpsc::Sender<recorder::Event>) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut errors = Vec::new();
        let mut videos = Vec::new();
        let _ = events.send(recorder::Event::Notice(
            "Đang kiểm tra và phục hồi các đoạn dang dở…".into(),
        ));
        for folder in &folders {
            if let Err(error) = journal::recover(folder, |path| {
                videos.push(path.clone());
                let _ = events.send(recorder::Event::SegmentSaved(path));
            }) {
                errors.push(format!("{}: {error}", folder.display()));
            }
        }
        videos.retain(|path| {
            if !path.is_file() {
                return false;
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            if let Some((source, _)) = stem.split_once("_part_") {
                return !path.with_file_name(format!("{source}.mp4")).is_file();
            }
            true
        });
        videos.sort();
        videos.dedup();
        if !videos.is_empty() {
            let _ = events.send(recorder::Event::VideosJoined(videos));
        }
        if errors.is_empty() {
            let _ = events.send(recorder::Event::Saved(
                folders.first().cloned().unwrap_or_default(),
            ));
        } else {
            let _ = events.send(recorder::Event::Failed(errors.join("\n")));
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Records real Windows monitors and loopback for 34 seconds"]
    fn rotates_real_recordings_and_recovers_a_finalized_segment() {
        let seconds = std::env::var("RUST_RECORDER_SOAK_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(34);
        let segment_seconds = std::env::var("RUST_RECORDER_SEGMENT_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(15);
        assert!(segment_seconds > 0 && seconds > segment_seconds);
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("soak-smoke-{}", crate::audio::clock().unwrap()));
        std::fs::create_dir(&root).unwrap();
        let sources: Vec<_> = recorder::sources()
            .unwrap()
            .into_iter()
            .filter(|source| matches!(source, recorder::Source::Monitor(..)))
            .take(2)
            .collect();
        assert!(!sources.is_empty());
        let source_count = sources.len();
        let audio = Some(audio::Source {
            label: "test loopback".into(),
            id: None,
            loopback: true,
        });
        let (events, receiver) = mpsc::channel();
        let (stop, signal) = mpsc::channel();
        let worker = spawn(
            sources,
            root.clone(),
            audio,
            Options {
                fps: 15,
                interval: Duration::from_secs(segment_seconds),
                transcription: None,
            },
            events,
            signal,
        );
        let start = Instant::now();
        let mut stopped = false;
        let mut saved = Vec::new();
        let mut finished = false;
        while start.elapsed() < Duration::from_secs(seconds + 120) {
            if !stopped && start.elapsed() >= Duration::from_secs(seconds) {
                let _ = stop.send(());
                stopped = true;
            }
            match receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(recorder::Event::SegmentSaved(path)) => {
                    println!("Saved {}", path.display());
                    saved.push(path);
                }
                Ok(recorder::Event::Saved(_)) => {
                    finished = true;
                    break;
                }
                Ok(recorder::Event::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
        let _ = stop.send(());
        worker.join().unwrap();
        assert!(finished);
        assert!(saved.len() >= source_count * 2);
        assert!(
            !std::fs::read_dir(&root)
                .unwrap()
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|ext| ext == "wav"))
        );
        let recovery = root.join("recovery-test");
        std::fs::create_dir(&recovery).unwrap();
        let video = recovery.join("screen_01_part_00001.partial.mp4");
        std::fs::copy(root.join("screen_01.mp4"), &video).unwrap();
        let output = recovery.join("screen_01_part_00001.mp4");
        journal::Segment {
            video: video.clone(),
            output: output.clone(),
            audio: None,
            origin: None,
            size: None,
            phase: "ready".into(),
        }
        .save()
        .unwrap();
        journal::write_json(
            &recovery.join("session.json"),
            &journal::Manifest {
                join_segments: false,
                phase: "interrupted".into(),
                segment_seconds: 8,
                sources: vec!["test".into()],
            },
        )
        .unwrap();
        let mut recovered = Vec::new();
        journal::recover(&recovery, |path| recovered.push(path)).unwrap();
        assert_eq!(recovered, vec![output.clone()]);
        journal::valid_mp4(&output).unwrap();
        assert!(!video.exists());
        // Retrying recovery must not overwrite or duplicate already completed outputs.
        journal::recover(&recovery, |_| panic!("duplicate recovery")).unwrap();
        println!("Smoke session: {}", root.display());
    }
    #[test]
    fn completion_messages_are_drained_before_joined_workers_are_validated() {
        let (sender, events) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _ = sender.send(recorder::Event::Saved(PathBuf::from("saved.mp4")));
        });
        while !worker.is_finished() {
            thread::yield_now();
        }
        let mut batch = Batch {
            audio: None,
            tracks: vec![Track {
                events,
                stop: None,
                worker: Some(worker),
                saved: false,
            }],
            started: Instant::now(),
            stopped: true,
            failed: false,
            retain_audio: false,
        };
        let (events, _) = mpsc::channel();
        let mut errors = Vec::new();
        batch.poll(&events, &mut errors);
        assert!(errors.is_empty());
        assert!(batch.done());
        assert!(batch.tracks[0].saved);
    }
}
