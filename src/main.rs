#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod assemble;
mod audio;
mod icons;
mod journal;
mod long_session;
mod preview;
mod recorder;
mod transcribe;
mod ui;

const APP_NAME: &str = "TVU Record";

use eframe::egui;
use std::{
    path::PathBuf,
    sync::mpsc,
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Recording {
    name: String,
    events: mpsc::Receiver<recorder::Event>,
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<()>>,
    result: Option<Result<PathBuf, String>>,
}

struct RecorderApp {
    message: String,
    dark_mode: bool,
    session_folder: Option<PathBuf>,
    show_status_details: bool,
    error_details: Option<String>,
    sources: Vec<recorder::Source>,
    selected: Vec<bool>,
    focused: Option<usize>,
    preview: Option<preview::Session>,
    retiring_previews: Vec<preview::Session>,
    texture: Option<egui::TextureHandle>,
    preview_message: String,
    recordings: Vec<Recording>,
    saved: Vec<PathBuf>,
    started: Option<Instant>,
    stopped_elapsed: Option<Duration>,
    stopping: bool,
    close_after_stop: bool,
    audio_sources: Vec<audio::Source>,
    audio_selected: usize,
    capture_audio: bool,
    audio_level: f32,
    audio_level_updated: Option<Instant>,
    audio_monitor: Option<audio::LevelMonitor>,
    retiring_audio_monitors: Vec<audio::LevelMonitor>,
    audio_monitor_error: Option<String>,
    transcribe_enabled: bool,
    transcript_language: String,
    transcript_file: Option<PathBuf>,
    fps: u32,
    show_windows: bool,
    source_details: Vec<(String, String)>,
    source_icons: Vec<Option<egui::TextureHandle>>,
    pending_icons: Vec<Option<egui::ColorImage>>,
}

impl Default for RecorderApp {
    fn default() -> Self {
        Self {
            message: "Sẵn sàng ghi hình".into(),
            dark_mode: load_theme(),
            session_folder: None,
            show_status_details: false,
            error_details: None,
            sources: Vec::new(),
            selected: Vec::new(),
            focused: None,
            preview: None,
            retiring_previews: Vec::new(),
            texture: None,
            preview_message: String::new(),
            recordings: Vec::new(),
            saved: Vec::new(),
            started: None,
            stopped_elapsed: None,
            stopping: false,
            close_after_stop: false,
            audio_sources: Vec::new(),
            audio_selected: 0,
            capture_audio: false,
            audio_level: 0.0,
            audio_level_updated: None,
            audio_monitor: None,
            retiring_audio_monitors: Vec::new(),
            audio_monitor_error: None,
            transcribe_enabled: true,
            transcript_language: "vi".into(),
            transcript_file: None,
            fps: 30,
            show_windows: false,
            source_details: Vec::new(),
            source_icons: Vec::new(),
            pending_icons: Vec::new(),
        }
    }
}

impl RecorderApp {
    fn stop_audio_monitor(&mut self) {
        if let Some(monitor) = self.audio_monitor.take() {
            monitor.stop();
            self.retiring_audio_monitors.push(monitor);
        }
        self.audio_level = 0.0;
        self.audio_level_updated = None;
        self.audio_monitor_error = None;
    }

    fn sync_audio_monitor(&mut self) {
        self.retiring_audio_monitors
            .retain(|monitor| !monitor.is_finished());
        let desired = if self.capture_audio && self.recordings.is_empty() && !self.close_after_stop
        {
            self.audio_selected
                .checked_sub(1)
                .and_then(|index| self.audio_sources.get(index))
                .cloned()
        } else {
            None
        };
        if self.audio_monitor.as_ref().map(|monitor| &monitor.source) != desired.as_ref() {
            self.stop_audio_monitor();
            if let Some(source) = desired {
                self.audio_monitor = Some(audio::LevelMonitor::start(source));
            }
        }
        if let Some(monitor) = &self.audio_monitor {
            self.audio_monitor_error = monitor.error();
            self.audio_level = if self.audio_monitor_error.is_some() {
                0.0
            } else {
                monitor.take_peak()
            };
            self.audio_level_updated = Some(Instant::now());
        }
    }

    fn toggle_theme(&mut self, ctx: &egui::Context) {
        self.dark_mode = !self.dark_mode;
        ui::set_theme(ctx, self.dark_mode);
        let result = (|| -> Result<(), journal::Error> {
            let path = theme_path();
            std::fs::create_dir_all(path.parent().unwrap())?;
            journal::write_json(&path, &self.dark_mode)
        })();
        if let Err(error) = result {
            self.report_error(format!("Không lưu được giao diện: {error}"));
        }
    }
    fn request_close(&mut self, ctx: &egui::Context) {
        self.stop_audio_monitor();
        self.stop_preview();
        if self.recordings.is_empty() && self.retiring_previews.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            self.close_after_stop = true;
            if !self.recordings.is_empty() && !self.stopping {
                self.stop();
            }
        }
    }
    fn report_error(&mut self, error: String) {
        self.error_details = Some(error);
        self.show_status_details = true;
        self.message = "Có lỗi.".into();
    }
    fn stop_preview(&mut self) {
        if let Some(preview) = self.preview.take() {
            preview.request_stop();
            self.retiring_previews.push(preview);
        }
    }
    fn focus(&mut self, index: usize, ctx: &egui::Context) {
        self.stop_preview();
        self.focused = Some(index);
        self.texture = None;
        self.preview_message = "Đang tải xem trước…".into();
        self.preview = Some(preview::Session::start(
            self.sources[index].clone(),
            ctx.clone(),
        ));
    }
    fn refresh_sources(&mut self, ctx: &egui::Context) {
        self.stop_preview();
        match recorder::sources() {
            Ok(sources) => {
                self.source_details = sources.iter().map(recorder::Source::details).collect();
                self.pending_icons = sources
                    .iter()
                    .map(|source| match source {
                        recorder::Source::Window(window, _) => icons::window_icon(window),
                        recorder::Source::Monitor(..) => None,
                    })
                    .collect();
                self.source_icons = (0..sources.len()).map(|_| None).collect();
                self.sources = sources;
                self.selected = vec![false; self.sources.len()];
                self.focused = None;
                if !self.sources.is_empty() {
                    self.selected[0] = true;
                    self.focus(0, ctx);
                }
            }
            Err(error) => self.report_error(format!("Không tải được nguồn ghi: {error}")),
        }
    }
    fn start(&mut self) {
        let sources: Vec<_> = self
            .sources
            .iter()
            .zip(&self.selected)
            .filter(|(_, selected)| **selected)
            .map(|(source, _)| source.clone())
            .collect();
        if sources.is_empty() {
            self.message = "Vui lòng chọn ít nhất một nguồn ghi".into();
            return;
        }
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Chọn thư mục lưu video")
            .pick_folder()
        else {
            return;
        };
        let paths = match create_session_folder(&folder, sources.len()) {
            Ok(paths) => paths,
            Err(error) => {
                self.report_error(format!("Không tạo được phiên: {error}"));
                return;
            }
        };
        let folder = paths[0].parent().unwrap().to_path_buf();
        self.session_folder = Some(folder.clone());
        let audio = if self.capture_audio {
            self.audio_selected
                .checked_sub(1)
                .and_then(|index| self.audio_sources.get(index))
                .cloned()
        } else {
            None
        };
        let transcription = if self.capture_audio && self.transcribe_enabled {
            match transcribe::Config::discover() {
                Ok(mut config) => {
                    config.language = self.transcript_language.clone();
                    Some(config)
                }
                Err(error) => {
                    self.report_error(error.to_string());
                    return;
                }
            }
        } else {
            None
        };
        self.transcript_file = transcription
            .as_ref()
            .map(|_| folder.join("transcript.srt"));
        self.stop_preview();
        self.stop_audio_monitor();
        self.saved.clear();
        self.recordings.clear();
        self.stopping = false;
        self.started = None;
        self.stopped_elapsed = None;
        let (sender, events) = mpsc::channel();
        let (stop, receiver) = mpsc::channel();
        let worker = long_session::spawn(
            sources,
            folder,
            audio,
            long_session::Options {
                fps: self.fps,
                interval: Duration::from_secs(15 * 60),
                transcription,
            },
            sender,
            receiver,
        );
        self.recordings.push(Recording {
            name: "Phiên ghi".into(),
            events,
            stop: Some(stop),
            worker: Some(worker),
            result: None,
        });
        self.message = "Đang khởi tạo • lưu thành một video dài khi dừng".into();
    }
    fn recover_sessions(&mut self, folders: Vec<PathBuf>) {
        if folders.is_empty() {
            return;
        }
        self.session_folder = folders.first().cloned();
        self.transcript_file = folders.first().map(|folder| folder.join("transcript.srt"));
        self.stop_preview();
        self.saved.clear();
        self.stopping = true;
        let (sender, events) = mpsc::channel();
        let worker = long_session::recover(folders, sender);
        self.recordings.push(Recording {
            name: "Phục hồi".into(),
            events,
            stop: None,
            worker: Some(worker),
            result: None,
        });
        self.message = "Đang phục hồi các đoạn dang dở…".into();
    }

    fn stop(&mut self) {
        if !self.stopping {
            self.stopped_elapsed =
                Some(self.started.map_or(Duration::ZERO, |start| start.elapsed()));
        }
        self.stopping = true;
        for recording in &mut self.recordings {
            if let Some(stop) = recording.stop.take() {
                let _ = stop.send(());
            }
        }
        self.message = "Đang dừng, ghép âm thanh và hoàn tất MP4…".into();
    }
    fn poll(&mut self, ctx: &egui::Context) {
        for (index, image) in self.pending_icons.iter_mut().enumerate() {
            if let Some(image) = image.take() {
                self.source_icons[index] = Some(ctx.load_texture(
                    format!("source-icon-{index}"),
                    image,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        self.retiring_previews
            .retain(|preview| !preview.is_finished());
        if let Some(preview) = &self.preview {
            while let Ok(event) = preview.events.try_recv() {
                match event {
                    preview::Event::Image(width, height, bytes) => {
                        let image =
                            egui::ColorImage::from_rgba_unmultiplied([width, height], &bytes);
                        if let Some(texture) = &mut self.texture {
                            texture.set(image, egui::TextureOptions::LINEAR);
                        } else {
                            self.texture = Some(ctx.load_texture(
                                "preview",
                                image,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                        self.preview_message.clear();
                    }
                    preview::Event::Failed(error) => {
                        self.preview_message = format!("Không xem trước được: {error}")
                    }
                }
            }
        }
        let mut failed = false;
        let recording_count = self.selected.iter().filter(|selected| **selected).count();
        for recording in &mut self.recordings {
            if recording
                .worker
                .as_ref()
                .is_some_and(|worker| worker.is_finished())
                && let Some(worker) = recording.worker.take()
                && worker.join().is_err()
            {
                recording.result = Some(Err("Luồng ghi hình dừng bất thường".into()));
                failed = true;
            }
            while let Ok(event) = recording.events.try_recv() {
                match event {
                    recorder::Event::VideosJoined(paths) => self.saved = paths,
                    recorder::Event::SegmentSaved(path) => {
                        self.message = "Đang lưu dữ liệu ghi…".into();
                        self.saved.push(path);
                    }
                    recorder::Event::AudioLevel(level) => {
                        self.audio_level = level;
                        self.audio_level_updated = Some(Instant::now());
                    }
                    recorder::Event::Notice(message) => self.message = message,
                    recorder::Event::Recording => {
                        self.started.get_or_insert_with(Instant::now);
                        if !self.stopping {
                            self.message = format!(
                                "Đang ghi {} nguồn • {}",
                                recording_count,
                                if self.capture_audio {
                                    "Có âm thanh"
                                } else {
                                    "Không thu âm thanh"
                                }
                            );
                        }
                    }
                    recorder::Event::Finalizing => failed |= !self.stopping,
                    recorder::Event::Saved(path) => recording.result = Some(Ok(path)),
                    recorder::Event::Failed(error) => {
                        recording.result = Some(Err(error));
                        failed = true;
                    }
                    recorder::Event::Cancelled => recording.result = Some(Err("Đã hủy ghi".into())),
                }
            }
            if recording.worker.is_none() && recording.result.is_none() {
                recording.result = Some(Err("Luồng ghi hình dừng bất thường".into()));
                failed = true;
            }
        }
        if failed {
            self.close_after_stop = false;
            self.stop();
        }
        if !self.recordings.is_empty()
            && self
                .recordings
                .iter()
                .all(|recording| recording.worker.is_none())
        {
            let mut errors = Vec::new();
            for recording in self.recordings.drain(..) {
                match recording.result {
                    Some(Ok(path)) => {
                        if path.is_file() {
                            self.saved.push(path);
                        }
                    }
                    Some(Err(error)) => errors.push(format!("{}: {error}", recording.name)),
                    None => errors.push(format!("{}: không có kết quả", recording.name)),
                }
            }
            self.started = None;
            self.stopping = false;
            if errors.is_empty() {
                self.message = format!("Đã lưu {} video", self.saved.len());
            } else {
                self.report_error(format!(
                    "Đã lưu {} video. Lỗi: {}",
                    self.saved.len(),
                    errors.join("; ")
                ));
                self.message = format!("Đã lưu {} video • Có lỗi", self.saved.len());
                self.close_after_stop = false;
            }
            if !self.close_after_stop
                && let Some(index) = self.focused
            {
                self.focus(index, ctx);
            }
        }
        if self.close_after_stop && self.recordings.is_empty() && self.retiring_previews.is_empty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn create_session_folder(folder: &std::path::Path, count: usize) -> std::io::Result<Vec<PathBuf>> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let session = folder.join(format!("Recording_{timestamp}"));
    std::fs::create_dir(&session)?;
    Ok((1..=count)
        .map(|index| session.join(format!("screen_{index:02}.mp4")))
        .collect())
}

impl eframe::App for RecorderApp {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if ctx.style().visuals.dark_mode != self.dark_mode {
            ui::set_theme(ctx, self.dark_mode);
        }
        self.poll(ctx);
        self.sync_audio_monitor();
        if ctx.input(|input| input.viewport().close_requested()) {
            self.stop_audio_monitor();
            self.stop_preview();
            if !self.recordings.is_empty() || !self.retiring_previews.is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_after_stop = true;
                if !self.recordings.is_empty() && !self.stopping {
                    self.stop();
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        self.status_panel(ctx);
        let mut dismiss = false;
        egui::Window::new(if self.error_details.is_some() {
            "Thông báo lỗi"
        } else {
            "Chi tiết trạng thái"
        })
        .open(&mut self.show_status_details)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .default_width(560.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(self.error_details.as_deref().unwrap_or(&self.message))
                            .wrap()
                            .selectable(true),
                    );
                });
            ui.separator();
            dismiss = ui.button("Đóng").clicked();
        });
        if dismiss {
            self.show_status_details = false;
        }
        self.action_panel(ctx);
        self.controls_panel(ctx);
        self.sources_panel(ctx);
        ui::resize_window(ctx);
    }
}

/// Paint text inside fixed cells so long window titles cannot resize the table.
fn source_row(
    ui: &mut egui::Ui,
    width: f32,
    selected: Option<&mut bool>,
    columns: [&str; 3],
    highlighted: bool,
    icon: Option<(Option<egui::TextureId>, bool)>,
) -> bool {
    let [name, resolution, position] = columns;
    let (row, response) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    let header = selected.is_none();
    let checked = selected.as_ref().is_some_and(|value| **value);
    let active = !header && (highlighted || checked);
    let dark = ui.visuals().dark_mode;
    let fill = if header {
        if dark {
            egui::Color32::from_rgb(38, 41, 48)
        } else {
            egui::Color32::from_rgb(246, 238, 232)
        }
    } else if active {
        if dark {
            egui::Color32::from_rgb(65, 44, 32)
        } else {
            egui::Color32::from_rgb(255, 239, 226)
        }
    } else if response.hovered() {
        if dark {
            egui::Color32::from_rgb(35, 38, 45)
        } else {
            egui::Color32::from_rgb(255, 249, 245)
        }
    } else {
        ui.visuals().window_fill
    };
    let border = if active {
        if dark {
            egui::Color32::from_rgb(191, 116, 69)
        } else {
            egui::Color32::from_rgb(219, 148, 104)
        }
    } else if dark {
        egui::Color32::from_rgb(58, 61, 70)
    } else {
        egui::Color32::from_rgb(235, 218, 208)
    };
    ui.painter().rect_filled(row, 0, fill);
    ui.painter().rect_stroke(
        row,
        0,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    if active {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(row.min, egui::vec2(3.0, row.height())),
            0,
            border,
        );
    }
    let mut changed = false;
    if let Some(selected) = selected {
        let checkbox = egui::Rect::from_min_size(row.min, egui::vec2(24.0, 30.0));
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(checkbox)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                changed = ui.checkbox(selected, "").changed();
            },
        );
    }
    if let Some((texture, monitor)) = icon {
        let rect = egui::Rect::from_center_size(
            egui::pos2(row.left() + 36.0, row.center().y),
            egui::vec2(18.0, 18.0),
        );
        if let Some(texture) = texture {
            ui.painter().image(
                texture,
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            let stroke = egui::Stroke::new(
                1.3_f32,
                if ui.visuals().dark_mode {
                    egui::Color32::from_rgb(255, 161, 104)
                } else {
                    egui::Color32::from_rgb(173, 79, 42)
                },
            );
            let screen = egui::Rect::from_min_max(
                rect.min + egui::vec2(1.0, 2.0),
                rect.max - egui::vec2(1.0, if monitor { 5.0 } else { 2.0 }),
            );
            ui.painter()
                .rect_stroke(screen, 1.0, stroke, egui::StrokeKind::Inside);
            if monitor {
                ui.painter().line_segment(
                    [
                        egui::pos2(rect.center().x, screen.bottom()),
                        egui::pos2(rect.center().x, rect.bottom() - 1.0),
                    ],
                    stroke,
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(rect.left() + 5.0, rect.bottom() - 1.0),
                        egui::pos2(rect.right() - 5.0, rect.bottom() - 1.0),
                    ],
                    stroke,
                );
            } else {
                ui.painter().line_segment(
                    [
                        screen.min + egui::vec2(0.0, 4.0),
                        egui::pos2(screen.right(), screen.top() + 4.0),
                    ],
                    stroke,
                );
            }
        }
    }
    let name_width = (width - 220.0).max(60.0);
    let cells = [
        (row.left() + 52.0, name_width, name),
        (row.left() + 52.0 + name_width + 8.0, 90.0, resolution),
        (row.right() - 62.0, 62.0, position),
    ];
    for (x, width, text) in cells {
        let cell =
            egui::Rect::from_min_size(egui::pos2(x, row.top()), egui::vec2(width, row.height()));
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            egui::FontId::proportional(14.0),
            ui.visuals().text_color(),
        );
        job.wrap.max_width = width;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        ui.painter().with_clip_rect(cell).galley(
            egui::pos2(cell.left(), cell.center().y - galley.size().y / 2.0),
            galley,
            ui.visuals().text_color(),
        );
    }
    response.on_hover_text(name).clicked() || changed
}

fn configure_fonts(ctx: &egui::Context) {
    let windows = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    for name in ["segoeui.ttf", "arial.ttf", "tahoma.ttf"] {
        if let Ok(bytes) = std::fs::read(windows.join("Fonts").join(name)) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "vietnamese".into(),
                egui::FontData::from_owned(bytes).into(),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, "vietnamese".into());
            }
            ctx.set_fonts(fonts);
            break;
        }
    }
}

fn theme_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("RustRecorder/preferences.json")
}
fn load_theme() -> bool {
    std::fs::read(theme_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(false)
}
fn configure_style(ctx: &egui::Context) {
    ui::configure_style(ctx);
}

fn main() -> eframe::Result {
    eframe::run_native(
        APP_NAME,
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_icon(
                    eframe::icon_data::from_png_bytes(include_bytes!("../assets/record.png"))
                        .expect("Bundled application icon"),
                )
                .with_decorations(false)
                .with_inner_size([1040.0, 640.0])
                .with_min_inner_size([960.0, 600.0]),
            ..Default::default()
        },
        Box::new(|creation| {
            creation.egui_ctx.set_visuals(egui::Visuals::light());
            configure_fonts(&creation.egui_ctx);
            configure_style(&creation.egui_ctx);
            let mut app = RecorderApp::default();
            ui::set_theme(&creation.egui_ctx, app.dark_mode);
            app.refresh_sources(&creation.egui_ctx);
            match audio::sources() {
                Ok(sources) => app.audio_sources = sources,
                Err(error) => {
                    app.report_error(format!("Không tải được thiết bị âm thanh: {error}"))
                }
            }
            let pending = journal::pending();
            if !pending.is_empty() {
                app.recover_sessions(pending);
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_screen_outputs_are_separate_and_do_not_reuse_existing_folders() {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("session-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let paths = create_session_folder(&root, 3).unwrap();
        assert_eq!(paths.len(), 3);
        assert_ne!(paths[0], paths[1]);
        assert_eq!(paths[2].file_name().unwrap(), "screen_03.mp4");
        assert!(paths.iter().all(|path| path.parent() == paths[0].parent()));
        assert!(paths.iter().all(|path| !path.exists()));
        std::fs::remove_dir(paths[0].parent().unwrap()).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn fixed_layout_fits_minimum_window_without_main_scroll() {
        for (width, height) in [(960.0, 600.0), (1040.0, 640.0), (1280.0, 720.0)] {
            for (capture_audio, dark_mode) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                let ctx = egui::Context::default();
                configure_fonts(&ctx);
                configure_style(&ctx);
                ui::set_theme(&ctx, dark_mode);
                let mut app = RecorderApp {
                    capture_audio,
                    dark_mode,
                    ..Default::default()
                };
                app.report_error("Lỗi phục hồi phụ đề\n".repeat(100));
                for _ in 0..3 {
                    let _ = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, height),
                            )),
                            ..Default::default()
                        },
                        |ctx| {
                            let status = app.status_panel(ctx);
                            assert!(status.bottom() <= height);
                            let (actions, action_content) = app.action_panel(ctx);
                            assert!(
                                actions.contains_rect(action_content),
                                "actions {actions:?}, content {action_content:?}"
                            );
                            assert!(
                                actions.bottom() <= height,
                                "actions {actions:?} height {height}"
                            );
                            let (controls, controls_content) = app.controls_panel(ctx);
                            assert!(
                                controls.contains_rect(controls_content),
                                "controls {controls:?}, content {controls_content:?}"
                            );
                            let sources = app.sources_panel(ctx);
                            assert!(
                                (controls.height() - 196.0).abs() < 1.0,
                                "controls: {controls:?}"
                            );
                            assert!(controls.bottom() <= actions.top());
                            assert!(
                                sources.bottom() <= controls.top(),
                                "sources {sources:?}, controls {controls:?}"
                            );
                            assert!(sources.height() >= 250.0);
                            assert!(sources.top() >= status.bottom());
                            assert!(sources.right() <= width, "sources: {sources:?}");
                        },
                    );
                }
                assert!(app.show_status_details);
                assert!(app.error_details.as_ref().unwrap().contains("Lỗi phục hồi"));
                assert!(app.message.len() < 100);
                app.show_status_details = false;
                assert!(!app.show_status_details);
            }
        }
    }

    #[test]
    fn long_status_cannot_expand_footer_or_reduce_content_area() {
        for height in [600.0, 640.0, 900.0] {
            let ctx = egui::Context::default();
            configure_fonts(&ctx);
            configure_style(&ctx);
            let mut app = RecorderApp::default();
            let mut bounds = Vec::new();
            for message in ["Sẵn sàng".to_owned(), "Đã lưu 0 video. Lỗi: Phục hồi: C:\\Users\\dtmai\\Videos\\Recording_1796373065631\nPhụ đề SRT: Không nhận dạng được lời nói. ".repeat(100)] {
                app.message = message;
                let mut footer = egui::Rect::NOTHING;
                let mut content = egui::Rect::NOTHING;
                for _ in 0..2 {
                    let _ = ctx.run(egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, height))),
                        ..Default::default()
                    }, |ctx| {
                        footer = app.status_panel(ctx);
                        content = egui::CentralPanel::default().show(ctx, |_| {}).response.rect;
                    });
                }
                assert!((footer.height() - 48.0).abs() < 1.0, "{footer:?}");
                assert!(footer.bottom() <= height);
                assert!(content.top() >= footer.bottom());
                bounds.push((footer, content));
            }
            assert_eq!(bounds[0], bounds[1]);
        }
    }

    #[test]
    fn titlebar_close_waits_for_active_recording_to_save() {
        let ctx = egui::Context::default();
        let mut app = RecorderApp::default();
        let (stop, receiver) = mpsc::channel();
        let (_, events) = mpsc::channel();
        app.recordings.push(Recording {
            name: "test".into(),
            events,
            stop: Some(stop),
            worker: None,
            result: None,
        });
        app.request_close(&ctx);
        assert!(app.close_after_stop);
        assert!(app.stopping);
        assert!(receiver.try_recv().is_ok());
    }

    #[test]
    fn stop_requests_reach_every_active_recording() {
        let mut app = RecorderApp::default();
        app.started = Some(Instant::now() - Duration::from_secs(65));
        let mut receivers = Vec::new();
        for _ in 0..3 {
            let (stop, receiver) = mpsc::channel();
            let (_, events) = mpsc::channel();
            receivers.push(receiver);
            app.recordings.push(Recording {
                name: "test".into(),
                events,
                stop: Some(stop),
                worker: None,
                result: None,
            });
        }
        app.stop();
        assert!(app.stopping);
        assert_eq!(app.stopped_elapsed.unwrap().as_secs(), 65);
        let frozen = app.stopped_elapsed;
        app.stop();
        assert_eq!(app.stopped_elapsed, frozen);
        assert!(receivers.iter().all(|receiver| receiver.try_recv().is_ok()));
        assert!(
            app.recordings
                .iter()
                .all(|recording| recording.stop.is_none())
        );
    }
}
