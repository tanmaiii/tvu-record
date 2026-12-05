use crate::{audio, journal};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    encoder::{
        AudioSettingsBuilder, ContainerSettingsBuilder, VideoEncoder, VideoSettingsBuilder,
        VideoSettingsSubType,
    },
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::*,
    window::Window,
};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone)]
pub enum Source {
    Monitor(Monitor, String),
    Window(Window, String),
}

impl Source {
    pub fn name(&self) -> &str {
        match self {
            Self::Monitor(_, name) | Self::Window(_, name) => name,
        }
    }
    pub fn details(&self) -> (String, String) {
        match self {
            Self::Monitor(monitor, _) => {
                use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                // SAFETY: the monitor handle comes from enumeration; info has the correct size.
                if unsafe { GetMonitorInfoW(HMONITOR(monitor.as_raw_hmonitor()), &mut info) }
                    .as_bool()
                {
                    let rect = info.rcMonitor;
                    (
                        format!("{} × {}", rect.right - rect.left, rect.bottom - rect.top),
                        format!("{}, {}", rect.left, rect.top),
                    )
                } else {
                    ("—".into(), "—".into())
                }
            }
            Self::Window(window, _) => match window.rect() {
                Ok(rect) => (
                    format!("{} × {}", rect.right - rect.left, rect.bottom - rect.top),
                    format!("{}, {}", rect.left, rect.top),
                ),
                Err(_) => ("—".into(), "—".into()),
            },
        }
    }
}

pub fn sources() -> Result<Vec<Source>, Error> {
    let mut sources = Vec::new();
    for monitor in Monitor::enumerate()? {
        let name = format!("Màn hình: {}", monitor.name()?);
        sources.push(Source::Monitor(monitor, name));
    }
    for window in Window::enumerate()? {
        if let Ok(title) = window.title()
            && !title.trim().is_empty()
            && title != crate::APP_NAME
            && title != "Rust Recorder"
        {
            sources.push(Source::Window(window, format!("Cửa sổ: {title}")));
        }
    }
    Ok(sources)
}

pub enum Event {
    VideosJoined(Vec<PathBuf>),
    AudioLevel(f32),
    Recording,
    SegmentSaved(PathBuf),
    Notice(String),
    Finalizing,
    Saved(PathBuf),
    Cancelled,
    Failed(String),
}

pub fn settings<T: TryInto<GraphicsCaptureItemType>, F>(item: T, path: F) -> Settings<F, T> {
    Settings::new(
        item,
        CursorCaptureSettings::Default,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        path,
    )
}

struct Capture {
    encoder: Option<VideoEncoder>,
    path: PathBuf,
    size: Option<(u32, u32)>,
    origin: Option<i64>,
    fps: u32,
    journal: journal::Segment,
}

impl Capture {
    fn finish(&mut self) -> Result<(), Error> {
        if let Some(encoder) = self.encoder.take() {
            encoder.finish()?;
        }
        Ok(())
    }
}

impl GraphicsCaptureApiHandler for Capture {
    type Flags = (PathBuf, u32, journal::Segment);
    type Error = Error;

    fn new(context: Context<Self::Flags>) -> Result<Self, Error> {
        Ok(Self {
            encoder: None,
            path: context.flags.0,
            fps: context.flags.1,
            journal: context.flags.2,
            size: None,
            origin: None,
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> Result<(), Error> {
        let size = (frame.width(), frame.height());
        if self.size.is_some_and(|previous| previous != size) {
            return Err("Kích thước nguồn ghi đã thay đổi. Hãy bắt đầu bản ghi mới.".into());
        }
        if self.encoder.is_none() {
            self.origin = Some(frame.timestamp()?.Duration);
            self.encoder = Some(VideoEncoder::new(
                VideoSettingsBuilder::new(size.0, size.1)
                    .sub_type(VideoSettingsSubType::H264)
                    .frame_rate(self.fps),
                AudioSettingsBuilder::default().disabled(true),
                ContainerSettingsBuilder::default(),
                &self.path,
            )?);
            self.size = Some(size);
            self.journal.origin = self.origin;
            self.journal.size = self.size;
            self.journal.save()?;
        }
        if let Some(encoder) = &mut self.encoder {
            encoder.send_frame(frame)?;
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Error> {
        self.finish()
    }
}

/// The worker owns capture and encoding. The UI only sends a stop request.
pub fn spawn(
    source: Source,
    path: PathBuf,
    audio: Option<Arc<audio::Session>>,
    fps: u32,
    events: mpsc::Sender<Event>,
    stop: mpsc::Receiver<()>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let result = run(source, path, audio, fps, &events, stop);
        if let Err(error) = result {
            let _ = events.send(Event::Failed(error.to_string()));
        }
    })
}

fn run(
    source: Source,
    path: PathBuf,
    audio: Option<Arc<audio::Session>>,
    fps: u32,
    events: &mpsc::Sender<Event>,
    stop: mpsc::Receiver<()>,
) -> Result<(), Error> {
    if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        let _ = events.send(Event::Cancelled);
        return Ok(());
    }
    let capture_path = path.with_extension("partial.mp4");
    let mut record = journal::Segment {
        video: capture_path.clone(),
        output: path.clone(),
        audio: audio.as_ref().map(|audio| audio.path.clone()),
        origin: None,
        size: None,
        phase: "capturing".into(),
    };
    record.save()?;
    let control = match source {
        Source::Monitor(item, _) => Capture::start_free_threaded(capture_settings(
            item,
            capture_path.clone(),
            fps,
            record.clone(),
        ))?,
        Source::Window(item, _) => Capture::start_free_threaded(capture_settings(
            item,
            capture_path.clone(),
            fps,
            record.clone(),
        ))?,
    };
    let callback = control.callback();
    let _ = events.send(Event::Recording);
    while !control.is_finished() {
        match stop.recv_timeout(Duration::from_millis(40)) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    // Stop callbacks before finalizing, including when no new frame arrives.
    let stopped = control.stop();
    let (size, origin, finalized) = {
        let mut capture = callback.lock();
        (capture.size, capture.origin, capture.finish())
    };
    stopped?;
    finalized?;
    if size.is_none() || !capture_path.is_file() || capture_path.metadata()?.len() == 0 {
        return Err("Không nhận được khung hình để lưu video.".into());
    }
    record.origin = origin;
    record.size = size;
    record.phase = "ready".into();
    journal::valid_mp4(&capture_path)?;
    journal::sync_media(&capture_path)?;
    record.save()?;
    let _ = events.send(Event::Finalizing);
    if let Some(audio) = audio {
        let result = audio.wait().and_then(|file| {
            audio::merge(
                &capture_path,
                &path,
                &file,
                origin.ok_or("Thiếu timestamp video")?,
                size.ok_or("Thiếu kích thước video")?,
            )
        });
        if let Err(error) = result {
            return Err(format!(
                "{error}. Giữ bản hình: {}; âm thanh: {}",
                capture_path.display(),
                audio.path.display()
            )
            .into());
        }
    }
    if record.audio.is_none() {
        journal::publish(&capture_path, &path)?;
    }
    record.phase = "complete".into();
    record.save()?;
    let _ = events.send(Event::Saved(path));
    Ok(())
}

fn capture_settings<T: TryInto<GraphicsCaptureItemType>>(
    item: T,
    path: PathBuf,
    fps: u32,
    record: journal::Segment,
) -> Settings<(PathBuf, u32, journal::Segment), T> {
    Settings::new(
        item,
        CursorCaptureSettings::Default,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Custom(Duration::from_secs_f64(1.0 / fps as f64)),
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        (path, fps, record),
    )
}
