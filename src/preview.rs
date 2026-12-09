use crate::recorder::{Source, settings};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
};

type Error = Box<dyn std::error::Error + Send + Sync>;
pub enum Event {
    Image(usize, usize, Vec<u8>),
    Failed(String),
}

struct Preview {
    repaint: eframe::egui::Context,
    sender: mpsc::SyncSender<Event>,
    last_frame: Option<Instant>,
}

impl GraphicsCaptureApiHandler for Preview {
    type Flags = (mpsc::SyncSender<Event>, eframe::egui::Context);
    type Error = Error;
    fn new(ctx: Context<Self::Flags>) -> Result<Self, Error> {
        Ok(Self {
            sender: ctx.flags.0,
            repaint: ctx.flags.1,
            last_frame: None,
        })
    }
    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _: InternalCaptureControl,
    ) -> Result<(), Error> {
        if self
            .last_frame
            .is_some_and(|time| time.elapsed() < Duration::from_secs_f64(1.0 / 30.0))
        {
            return Ok(());
        }
        self.last_frame = Some(Instant::now());
        let (width, height) = (frame.width() as usize, frame.height() as usize);
        if width == 0 || height == 0 {
            return Ok(());
        }
        let buffer = frame.buffer()?;
        let mut packed = Vec::new();
        let bytes = buffer.as_nopadding_buffer(&mut packed);
        let output_width = width.min(640);
        let output_height = (height * output_width / width).max(1);
        let mut pixels = vec![0; output_width * output_height * 4];
        for y in 0..output_height {
            for x in 0..output_width {
                let source = ((y * height / output_height) * width + x * width / output_width) * 4;
                let target = (y * output_width + x) * 4;
                pixels[target..target + 3].copy_from_slice(&bytes[source..source + 3]);
                pixels[target + 3] = 255;
            }
        }
        if self
            .sender
            .try_send(Event::Image(output_width, output_height, pixels))
            .is_ok()
        {
            self.repaint.request_repaint();
        }
        Ok(())
    }
}

pub struct Session {
    pub events: mpsc::Receiver<Event>,
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Session {
    pub fn start(source: Source, repaint: eframe::egui::Context) -> Self {
        let (sender, events) = mpsc::sync_channel(1);
        let (stop, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let result = (|| -> Result<(), Error> {
                let control = match source {
                    Source::Monitor(item, _) => Preview::start_free_threaded(settings(
                        item,
                        (sender.clone(), repaint.clone()),
                    ))?,
                    Source::Window(item, _) => Preview::start_free_threaded(settings(
                        item,
                        (sender.clone(), repaint.clone()),
                    ))?,
                };
                while !control.is_finished() {
                    if !matches!(
                        receiver.recv_timeout(Duration::from_millis(50)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
                control.stop()?;
                Ok(())
            })();
            if let Err(error) = result {
                let _ = sender.try_send(Event::Failed(error.to_string()));
                repaint.request_repaint();
            }
        });
        Self {
            events,
            stop,
            worker: Some(worker),
        }
    }

    pub fn request_stop(&self) {
        let _ = self.stop.send(());
    }
    pub fn is_finished(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(|worker| worker.is_finished())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
