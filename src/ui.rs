use super::*;
#[derive(Clone, Copy)]
struct Palette {
    bg: egui::Color32,
    surface: egui::Color32,
    line: egui::Color32,
    soft: egui::Color32,
    ink: egui::Color32,
    muted: egui::Color32,
    accent: egui::Color32,
    primary: egui::Color32,
    hover: egui::Color32,
}
fn palette(dark: bool) -> Palette {
    use egui::Color32 as C;
    if dark {
        Palette {
            bg: C::from_rgb(22, 24, 29),
            surface: C::from_rgb(30, 33, 39),
            line: C::from_rgb(67, 62, 61),
            soft: C::from_rgb(43, 37, 35),
            ink: C::from_rgb(241, 235, 230),
            muted: C::from_rgb(182, 168, 156),
            accent: C::from_rgb(255, 161, 104),
            primary: C::from_rgb(173, 63, 15),
            hover: C::from_rgb(64, 46, 36),
        }
    } else {
        Palette {
            bg: C::from_rgb(255, 248, 244),
            surface: C::WHITE,
            line: C::from_rgb(235, 199, 185),
            soft: C::from_rgb(250, 240, 233),
            ink: C::from_rgb(43, 33, 28),
            muted: C::from_rgb(130, 96, 80),
            accent: C::from_rgb(173, 49, 0),
            primary: C::from_rgb(173, 49, 0),
            hover: C::from_rgb(247, 224, 211),
        }
    }
}
fn colors(ui: &egui::Ui) -> Palette {
    palette(ui.visuals().dark_mode)
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w.max(0.0), h.max(0.0)))
}
fn text(ui: &egui::Ui, area: egui::Rect, value: &str, size: f32, color: egui::Color32) {
    let mut job = egui::text::LayoutJob::simple(
        value.into(),
        egui::FontId::proportional(size),
        color,
        area.width(),
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    ui.painter().with_clip_rect(area).galley(
        egui::pos2(area.left(), area.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
}
fn card(ui: &egui::Ui, area: egui::Rect, fill: egui::Color32) {
    let p = colors(ui);
    ui.painter().rect_filled(area, 8, fill);
    ui.painter().rect_stroke(
        area,
        8,
        egui::Stroke::new(1.0_f32, p.line),
        egui::StrokeKind::Inside,
    );
}
fn child(ui: &mut egui::Ui, area: egui::Rect, id: &str) -> egui::Ui {
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(area));
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    child
}
fn enabled<R>(ui: &mut egui::Ui, value: bool, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let mut slot = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
    if !value {
        slot.disable();
    }
    draw(&mut slot)
}
fn button<'a>(ui: &egui::Ui, label: &'a str) -> egui::Button<'a> {
    let p = colors(ui);
    egui::Button::new(label)
        .truncate()
        .corner_radius(6)
        .fill(p.surface)
        .stroke(egui::Stroke::new(1.0_f32, p.line))
}
impl RecorderApp {
    pub(super) fn status_panel(&mut self, ctx: &egui::Context) -> egui::Rect {
        let p = palette(ctx.style().visuals.dark_mode);
        egui::TopBottomPanel::top("app-header")
            .exact_height(48.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.surface).inner_margin(0.0))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                let x = r.left() + 20.0;
                let y = r.top() + 9.0;
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                let drag_area = rect(r.left(), r.top(), r.width() - 444.0, r.height());
                let title = ui.interact(
                    drag_area,
                    ui.id().with("title-drag"),
                    egui::Sense::click_and_drag(),
                );
                if title.double_clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                } else if title.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                let theme_area = rect(r.right() - 202.0, y, 54.0, 28.0);
                let theme_button =
                    ui.put(theme_area, button(ui, ""))
                        .on_hover_text(if self.dark_mode {
                            "Chuyển sang giao diện sáng"
                        } else {
                            "Chuyển sang giao diện tối"
                        });
                let center = theme_area.center();
                if self.dark_mode {
                    ui.painter()
                        .circle_stroke(center, 4.5, egui::Stroke::new(1.6_f32, p.accent));
                    for index in 0..8 {
                        let angle = index as f32 * std::f32::consts::TAU / 8.0;
                        let direction = egui::vec2(angle.cos(), angle.sin());
                        ui.painter().line_segment(
                            [center + direction * 7.0, center + direction * 10.0],
                            egui::Stroke::new(1.5_f32, p.accent),
                        );
                    }
                } else {
                    ui.painter().circle_filled(center, 8.0, p.accent);
                    ui.painter()
                        .circle_filled(center + egui::vec2(3.5, -3.0), 7.0, p.surface);
                }
                if theme_button.clicked() {
                    self.toggle_theme(ctx);
                }
                for (offset, label, hint, command) in [
                    (
                        144.0,
                        "−",
                        "Thu nhỏ",
                        egui::ViewportCommand::Minimized(true),
                    ),
                    (
                        98.0,
                        if maximized { "❐" } else { "□" },
                        if maximized {
                            "Khôi phục cửa sổ"
                        } else {
                            "Phóng to"
                        },
                        egui::ViewportCommand::Maximized(!maximized),
                    ),
                ] {
                    if ui
                        .put(rect(r.right() - offset, y, 40.0, 28.0), button(ui, label))
                        .on_hover_text(hint)
                        .clicked()
                    {
                        ctx.send_viewport_cmd(command);
                    }
                }
                let close = ui
                    .put(rect(r.right() - 52.0, y, 40.0, 28.0), button(ui, "×"))
                    .on_hover_text("Đóng cửa sổ");
                if close.hovered() {
                    ui.painter()
                        .rect_filled(close.rect, 5, egui::Color32::from_rgb(195, 48, 45));
                    text(
                        ui,
                        close.rect.shrink2(egui::vec2(15.0, 0.0)),
                        "×",
                        16.0,
                        egui::Color32::WHITE,
                    );
                }
                if close.clicked() {
                    self.request_close(ctx);
                }

                ui.painter().rect_filled(
                    rect(x, y, 28.0, 28.0),
                    7,
                    egui::Color32::from_rgb(28, 31, 39),
                );
                ui.painter().circle_stroke(
                    egui::pos2(x + 14.0, y + 14.0),
                    8.3,
                    egui::Stroke::new(1.3_f32, egui::Color32::WHITE),
                );
                ui.painter().circle_filled(
                    egui::pos2(x + 14.0, y + 14.0),
                    5.9,
                    egui::Color32::from_rgb(238, 55, 67),
                );
                text(
                    ui,
                    rect(x + 40.0, y, 150.0, 28.0),
                    crate::APP_NAME,
                    15.0,
                    p.ink,
                );
                card(ui, rect(x + 196.0, y + 3.0, 115.0, 22.0), p.soft);
                text(
                    ui,
                    rect(x + 205.0, y + 3.0, 100.0, 22.0),
                    "Đa màn hình · SRT",
                    11.0,
                    p.accent,
                );
                if enabled(ui, self.recordings.is_empty(), |ui| {
                    ui.put(
                        rect(r.right() - 418.0, y, 210.0, 28.0),
                        button(ui, "Phục hồi phiên ghi dang dở…"),
                    )
                })
                .clicked()
                    && let Some(folder) = rfd::FileDialog::new()
                        .set_title("Chọn thư mục Recording_… cần phục hồi")
                        .pick_folder()
                {
                    self.recover_sessions(vec![folder]);
                }
                ui.painter().line_segment(
                    [r.left_bottom(), r.right_bottom()],
                    egui::Stroke::new(1.0_f32, p.line),
                );
            })
            .response
            .rect
    }
    pub(super) fn action_panel(&mut self, ctx: &egui::Context) -> (egui::Rect, egui::Rect) {
        let p = palette(ctx.style().visuals.dark_mode);
        let panel = egui::TopBottomPanel::bottom("recording-actions")
            .exact_height(64.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.bg).inner_margin(0.0))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                let x = r.left() + 20.0;
                let y = r.top() + 12.0;
                let ready = self.recordings.is_empty() && !self.close_after_stop;
                let seconds = self.stopped_elapsed.map_or_else(
                    || self.started.map_or(0, |start| start.elapsed().as_secs()),
                    |time| time.as_secs(),
                );
                card(ui, rect(x, y, 224.0, 36.0), p.surface);
                if !self.recordings.is_empty()
                    && !self.stopping
                    && let Some(started) = self.started
                {
                    if started.elapsed().as_millis() % 1000 < 500 {
                        ui.painter().circle_filled(
                            egui::pos2(x + 12.0, y + 18.0),
                            4.5,
                            egui::Color32::from_rgb(235, 55, 65),
                        );
                    }
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
                text(
                    ui,
                    rect(x + 28.0, y, 82.0, 36.0),
                    &format!(
                        "{:02}:{:02}:{:02}",
                        seconds / 3600,
                        seconds / 60 % 60,
                        seconds % 60
                    ),
                    18.0,
                    p.ink,
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(x + 119.0, y + 10.0),
                        egui::pos2(x + 119.0, y + 26.0),
                    ],
                    egui::Stroke::new(1.0_f32, p.line),
                );
                text(
                    ui,
                    rect(x + 130.0, y, 89.0, 36.0),
                    &format!(
                        "{} nguồn đã chọn",
                        self.selected.iter().filter(|value| **value).count()
                    ),
                    11.0,
                    p.muted,
                );
                if enabled(ui, self.session_folder.is_some(), |ui| {
                    ui.put(
                        rect(x + 236.0, y, 120.0, 36.0),
                        button(ui, "Mở thư mục lưu"),
                    )
                })
                .clicked()
                    && let Some(folder) = &self.session_folder
                    && let Err(error) = std::process::Command::new("explorer.exe")
                        .arg(folder)
                        .spawn()
                {
                    self.report_error(format!("Không mở được thư mục: {error}"));
                }
                let has_srt = self
                    .transcript_file
                    .as_ref()
                    .is_some_and(|path| path.is_file());
                if enabled(ui, has_srt, |ui| {
                    ui.put(
                        rect(x + 364.0, y, 120.0, 36.0),
                        button(ui, "Mở vị trí file SRT"),
                    )
                })
                .clicked()
                    && let Some(path) = &self.transcript_file
                    && let Err(error) = std::process::Command::new("explorer.exe")
                        .arg(format!("/select,{}", path.display()))
                        .spawn()
                {
                    self.report_error(format!("Không mở được SRT: {error}"));
                }
                let right = r.right() - 20.0;
                if enabled(ui, ready, |ui| {
                    ui.put(rect(right - 228.0, y, 76.0, 36.0), button(ui, "Đóng"))
                })
                .clicked()
                {
                    self.request_close(ctx);
                }
                let can_record = self.selected.iter().any(|v| *v)
                    && (!self.capture_audio || self.audio_selected > 0);
                let label = if ready {
                    "Bắt đầu ghi"
                } else if self.stopping {
                    "Đang lưu…"
                } else {
                    "Dừng và lưu"
                };
                let response = enabled(ui, if ready { can_record } else { !self.stopping }, |ui| {
                    ui.put(
                        rect(right - 140.0, y, 140.0, 36.0),
                        egui::Button::new(
                            egui::RichText::new(label)
                                .color(egui::Color32::WHITE)
                                .strong(),
                        )
                        .fill(p.primary)
                        .corner_radius(7),
                    )
                });
                if response.clicked() {
                    if ready {
                        self.start();
                    } else {
                        self.stop();
                    }
                }
                rect(x, y, right - x, 36.0)
            });
        (panel.response.rect, panel.inner)
    }
    pub(super) fn controls_panel(&mut self, ctx: &egui::Context) -> (egui::Rect, egui::Rect) {
        let p = palette(ctx.style().visuals.dark_mode);
        let panel = egui::TopBottomPanel::bottom("recording-controls")
            .exact_height(196.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.bg).inner_margin(0.0))
            .show(ctx, |ui| {
                let outer = ui.max_rect().shrink2(egui::vec2(20.0, 6.0));
                card(ui, outer, p.surface);
                let r = outer.shrink(14.0);
                let x = r.left();
                let y = r.top();
                let w = r.width();
                let ready = self.recordings.is_empty() && !self.close_after_stop;
                text(
                    ui,
                    rect(x, y, w * 0.48, 22.0),
                    "Cài đặt âm thanh và video",
                    14.0,
                    p.ink,
                );
                text(
                    ui,
                    rect(x + w * 0.53, y, w * 0.47, 22.0),
                    "Khi dừng: một video dài cho mỗi màn hình.",
                    10.0,
                    p.muted,
                );
                let device_x = x + 202.0;
                let fps_x = r.right() - 168.0;
                let refresh_x = fps_x - 84.0;
                let device_w = refresh_x - device_x - 8.0;
                text(
                    ui,
                    rect(device_x, y + 28.0, device_w, 16.0),
                    "Thiết bị âm thanh",
                    11.0,
                    p.muted,
                );
                text(
                    ui,
                    rect(fps_x, y + 28.0, 168.0, 16.0),
                    "Tốc độ khung hình (FPS)",
                    11.0,
                    p.muted,
                );
                card(ui, rect(x, y + 46.0, 190.0, 34.0), p.soft);
                enabled(ui, ready, |ui| {
                    if ui
                        .put(
                            rect(x + 10.0, y + 46.0, 170.0, 34.0),
                            egui::Checkbox::new(&mut self.capture_audio, "Ghi âm thanh"),
                        )
                        .changed()
                        && self.capture_audio
                        && self.audio_selected == 0
                        && !self.audio_sources.is_empty()
                    {
                        self.audio_selected = 1;
                    }
                    let mut device_ui =
                        child(ui, rect(device_x, y + 46.0, device_w, 34.0), "device");
                    device_ui.add_enabled_ui(self.capture_audio, |ui| {
                        egui::ComboBox::from_id_salt("audio-source")
                            .width(device_w - 4.0)
                            .height(240.0)
                            .truncate()
                            .selected_text(
                                self.audio_selected
                                    .checked_sub(1)
                                    .and_then(|i| self.audio_sources.get(i))
                                    .map_or("Chọn thiết bị", |source| source.label.as_str()),
                            )
                            .show_ui(ui, |ui| {
                                for (i, source) in self.audio_sources.iter().enumerate() {
                                    ui.selectable_value(
                                        &mut self.audio_selected,
                                        i + 1,
                                        &source.label,
                                    );
                                }
                            });
                    });
                    if ui
                        .put(rect(refresh_x, y + 46.0, 76.0, 34.0), button(ui, "Làm mới"))
                        .clicked()
                    {
                        match audio::sources() {
                            Ok(sources) => {
                                self.stop_audio_monitor();
                                self.audio_sources = sources;
                                self.audio_selected = usize::from(!self.audio_sources.is_empty());
                            }
                            Err(error) => self.report_error(error),
                        }
                    }
                    let mut fps_ui = child(ui, rect(fps_x, y + 46.0, 168.0, 34.0), "fps-slot");
                    egui::ComboBox::from_id_salt("fps")
                        .width(164.0)
                        .selected_text(format!("{} FPS", self.fps))
                        .show_ui(&mut fps_ui, |ui| {
                            for fps in [15, 24, 30, 60] {
                                ui.selectable_value(&mut self.fps, fps, format!("{fps} FPS"));
                            }
                        });
                });
                ui.painter().line_segment(
                    [egui::pos2(x, y + 92.0), egui::pos2(r.right(), y + 92.0)],
                    egui::Stroke::new(1.0_f32, p.line),
                );
                let half = (w - 16.0) / 2.0;
                let active = self.capture_audio
                    && self.audio_selected > 0
                    && !self.stopping
                    && !self.close_after_stop;
                let fresh = self
                    .audio_level_updated
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(500));
                let peak = if active && fresh {
                    self.audio_level
                } else {
                    0.0
                };
                let db = if peak > 0.0 {
                    20.0 * peak.log10()
                } else {
                    -60.0
                };
                let label = if !self.capture_audio {
                    "Chưa bật âm thanh".into()
                } else if self.stopping || self.close_after_stop {
                    "Đang lưu…".into()
                } else if self.audio_selected == 0 {
                    "Chọn thiết bị".into()
                } else if self.audio_monitor_error.is_some() {
                    "Lỗi thiết bị".into()
                } else if !fresh {
                    "Chờ tín hiệu…".into()
                } else if peak < 0.0001 {
                    "Không có tín hiệu".into()
                } else {
                    format!("{db:.1} dBFS")
                };
                if let Some(error) = &self.audio_monitor_error {
                    ui.interact(
                        rect(x, y + 102.0, half, 28.0),
                        ui.id().with("audio-monitor-error"),
                        egui::Sense::hover(),
                    )
                    .on_hover_text(error);
                }
                text(
                    ui,
                    rect(x, y + 102.0, 130.0, 18.0),
                    "Mức âm thanh:",
                    11.0,
                    p.muted,
                );
                text(
                    ui,
                    rect(x + half - 108.0, y + 102.0, 108.0, 18.0),
                    &label,
                    10.0,
                    p.muted,
                );
                let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                for index in 0..20 {
                    let color = if (index as f32) < level * 20.0 {
                        if index >= 18 {
                            egui::Color32::from_rgb(210, 57, 35)
                        } else if index >= 14 {
                            egui::Color32::from_rgb(222, 154, 37)
                        } else {
                            p.accent
                        }
                    } else {
                        p.line
                    };
                    ui.painter().rect_filled(
                        rect(
                            x + index as f32 * (half / 20.0),
                            y + 124.0,
                            half / 20.0 - 3.0,
                            6.0,
                        ),
                        3,
                        color,
                    );
                }
                text(
                    ui,
                    rect(x, y + 136.0, half, 16.0),
                    "Tiếng máy: âm thanh phát trên máy · Micro: giọng của bạn",
                    10.0,
                    p.muted,
                );
                let srt = rect(x + half + 16.0, y + 103.0, half, 48.0);
                card(ui, srt, p.soft);
                enabled(ui, ready && self.capture_audio, |ui| {
                    ui.put(
                        rect(srt.left() + 8.0, srt.top() + 8.0, half - 148.0, 32.0),
                        egui::Checkbox::new(
                            &mut self.transcribe_enabled,
                            egui::RichText::new("Xuất lời nói ra SRT có thời gian").size(11.0),
                        ),
                    );
                    let mut lang = child(
                        ui,
                        rect(srt.right() - 132.0, srt.top() + 8.0, 124.0, 32.0),
                        "language-slot",
                    );
                    egui::ComboBox::from_id_salt("transcript-language")
                        .width(120.0)
                        .selected_text(match self.transcript_language.as_str() {
                            "vi" => "Tiếng Việt",
                            "en" => "Tiếng Anh",
                            _ => "Tự nhận ngôn ngữ",
                        })
                        .show_ui(&mut lang, |ui| {
                            for (value, label) in [
                                ("vi", "Tiếng Việt"),
                                ("en", "Tiếng Anh"),
                                ("auto", "Tự nhận ngôn ngữ"),
                            ] {
                                ui.selectable_value(
                                    &mut self.transcript_language,
                                    value.into(),
                                    label,
                                );
                            }
                        });
                });
                outer
            });
        (panel.response.rect, panel.inner)
    }
    pub(super) fn sources_panel(&mut self, ctx: &egui::Context) -> egui::Rect {
        let p = palette(ctx.style().visuals.dark_mode);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(0.0))
            .show(ctx, |ui| {
                let area = ui.max_rect().shrink2(egui::vec2(20.0, 12.0));
                let w = (area.width() - 20.0) / 2.0;
                let left = rect(area.left(), area.top(), w, area.height());
                let right = rect(left.right() + 20.0, area.top(), w, area.height());
                card(ui, left, p.surface);
                card(ui, right, p.surface);
                let ready = self.recordings.is_empty() && !self.close_after_stop;
                text(
                    ui,
                    rect(left.left() + 14.0, left.top() + 10.0, w - 110.0, 28.0),
                    "Chọn nguồn để ghi",
                    14.0,
                    p.ink,
                );
                if enabled(ui, ready, |ui| {
                    ui.put(
                        rect(left.right() - 90.0, left.top() + 10.0, 76.0, 26.0),
                        button(ui, "Làm mới"),
                    )
                })
                .clicked()
                {
                    self.refresh_sources(ctx);
                }
                text(
                    ui,
                    rect(right.left() + 14.0, right.top() + 10.0, 120.0, 28.0),
                    "Xem trước",
                    14.0,
                    p.ink,
                );
                if let Some(i) = self.focused {
                    let name = self.sources[i]
                        .name()
                        .trim_start_matches("Màn hình: ")
                        .trim_start_matches("Cửa sổ: ");
                    let badge = rect(right.right() - 206.0, right.top() + 12.0, 192.0, 22.0);
                    card(ui, badge, p.soft);
                    text(
                        ui,
                        badge.shrink2(egui::vec2(6.0, 0.0)),
                        &format!("{name} · {}", self.source_details[i].0),
                        10.0,
                        p.accent,
                    );
                }
                let tabs = rect(left.left() + 14.0, left.top() + 44.0, w - 28.0, 30.0);
                let mut tabs_ui = child(ui, tabs, "tabs");
                tabs_ui.add_enabled_ui(ready, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.selectable_value(&mut self.show_windows, false, "Màn hình");
                        ui.selectable_value(&mut self.show_windows, true, "Cửa sổ");
                        if !self.show_windows {
                            let mut all = self
                                .sources
                                .iter()
                                .enumerate()
                                .filter(|(_, s)| matches!(s, recorder::Source::Monitor(..)))
                                .all(|(i, _)| self.selected[i]);
                            if ui
                                .checkbox(
                                    &mut all,
                                    egui::RichText::new("Tất cả màn hình").size(11.0),
                                )
                                .changed()
                            {
                                for (i, source) in self.sources.iter().enumerate() {
                                    if matches!(source, recorder::Source::Monitor(..)) {
                                        self.selected[i] = all;
                                    }
                                }
                            }
                        }
                    });
                });
                let table = rect(
                    left.left() + 14.0,
                    left.top() + 84.0,
                    w - 28.0,
                    (left.height() - 98.0).max(0.0),
                );
                card(ui, table, p.surface);
                let mut table_ui = child(ui, table.shrink(1.0), "table");
                table_ui.spacing_mut().item_spacing.y = 0.0;
                source_row(
                    &mut table_ui,
                    table.width() - 2.0,
                    None,
                    ["Nguồn ghi", "Độ phân giải", "Vị trí"],
                    true,
                    None,
                );
                let mut focus = None;
                table_ui.add_enabled_ui(ready, |ui| {
                    ui.spacing_mut().scroll.floating = true;
                    egui::ScrollArea::vertical()
                        .id_salt("source-table")
                        .max_height((table.height() - 32.0).max(0.0))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().scroll.floating = true;
                            for (i, source) in self.sources.iter().enumerate() {
                                if matches!(source, recorder::Source::Window(..))
                                    != self.show_windows
                                {
                                    continue;
                                }
                                let name = source
                                    .name()
                                    .trim_start_matches("Màn hình: ")
                                    .trim_start_matches("Cửa sổ: ");
                                if source_row(
                                    ui,
                                    ui.available_width(),
                                    Some(&mut self.selected[i]),
                                    [name, &self.source_details[i].0, &self.source_details[i].1],
                                    self.focused == Some(i),
                                    Some((
                                        self.source_icons[i].as_ref().map(|t| t.id()),
                                        matches!(source, recorder::Source::Monitor(..)),
                                    )),
                                ) {
                                    focus = Some(i);
                                }
                            }
                        });
                });
                if let Some(i) = focus {
                    self.focus(i, ctx);
                }
                let preview = rect(
                    right.left() + 14.0,
                    right.top() + 44.0,
                    w - 28.0,
                    (right.height() - 58.0).max(0.0),
                );
                ui.painter()
                    .rect_filled(preview, 6, egui::Color32::from_rgb(31, 33, 34));
                if let Some(texture) = &self.texture {
                    let size = texture.size_vec2();
                    let scale = (preview.width() / size.x).min(preview.height() / size.y);
                    ui.painter().with_clip_rect(preview).image(
                        texture.id(),
                        egui::Rect::from_center_size(preview.center(), size * scale),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                } else {
                    text(
                        ui,
                        rect(
                            preview.left() + 18.0,
                            preview.center().y - 12.0,
                            preview.width() - 36.0,
                            24.0,
                        ),
                        "Chọn một nguồn để xem trước",
                        13.0,
                        egui::Color32::LIGHT_GRAY,
                    );
                }
                let live = rect(preview.right() - 102.0, preview.top() + 8.0, 94.0, 22.0);
                ui.painter()
                    .rect_filled(live, 4, egui::Color32::from_black_alpha(190));
                ui.painter().circle_filled(
                    egui::pos2(live.left() + 10.0, live.center().y),
                    3.0,
                    if ready {
                        egui::Color32::LIGHT_GREEN
                    } else {
                        egui::Color32::YELLOW
                    },
                );
                text(
                    ui,
                    rect(live.left() + 18.0, live.top(), 72.0, 22.0),
                    if ready {
                        "Trực tiếp"
                    } else {
                        "Tạm dừng"
                    },
                    10.0,
                    egui::Color32::WHITE,
                );
                if ready && !self.preview_message.is_empty() {
                    text(
                        ui,
                        rect(
                            preview.left() + 8.0,
                            preview.bottom() - 26.0,
                            preview.width() - 16.0,
                            22.0,
                        ),
                        &self.preview_message,
                        11.0,
                        egui::Color32::WHITE,
                    );
                }
            })
            .response
            .rect
    }
}
pub(super) fn configure_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let dark = style.visuals.dark_mode;
    let p = palette(dark);
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.override_text_color = Some(p.ink);
    style.visuals.panel_fill = p.bg;
    style.visuals.window_fill = p.surface;
    style.visuals.extreme_bg_color = p.surface;
    style.visuals.faint_bg_color = p.soft;
    style.visuals.selection.bg_fill = p.soft;
    style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, p.accent);
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
    ] {
        widget.bg_fill = p.soft;
        widget.weak_bg_fill = p.soft;
        widget.bg_stroke = egui::Stroke::new(1.0_f32, p.line);
        widget.corner_radius = egui::CornerRadius::same(5);
        widget.fg_stroke = egui::Stroke::new(1.0_f32, p.accent);
    }
    style.visuals.widgets.hovered.bg_fill = p.hover;
    style.visuals.widgets.active.bg_fill = p.hover;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.interact_size.y = 32.0;
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(12.0));
    ctx.set_style(style);
}

pub(super) fn set_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals(if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    });
    configure_style(ctx);
    ctx.request_repaint();
}

pub(super) fn resize_window(ctx: &egui::Context) {
    if ctx.input(|i| {
        i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
    }) {
        return;
    }
    let r = ctx.viewport_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let left = pos.x - r.left() < 5.0;
    let right = r.right() - pos.x < 5.0;
    let top = pos.y - r.top() < 5.0;
    let bottom = r.bottom() - pos.y < 5.0;
    use egui::{CursorIcon as C, ResizeDirection as D};
    let edge = match (left, right, top, bottom) {
        (true, _, true, _) => Some((D::NorthWest, C::ResizeNwSe)),
        (_, true, true, _) => Some((D::NorthEast, C::ResizeNeSw)),
        (true, _, _, true) => Some((D::SouthWest, C::ResizeNeSw)),
        (_, true, _, true) => Some((D::SouthEast, C::ResizeNwSe)),
        (true, _, _, _) => Some((D::West, C::ResizeHorizontal)),
        (_, true, _, _) => Some((D::East, C::ResizeHorizontal)),
        (_, _, true, _) => Some((D::North, C::ResizeVertical)),
        (_, _, _, true) => Some((D::South, C::ResizeVertical)),
        _ => None,
    };
    if let Some((direction, cursor)) = edge {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_themes_update_cards_and_popup_surfaces() {
        let ctx = egui::Context::default();
        for dark in [false, true, false] {
            set_theme(&ctx, dark);
            let style = ctx.style();
            let p = palette(dark);
            assert_eq!(style.visuals.dark_mode, dark);
            assert_eq!(style.visuals.window_fill, p.surface);
            assert_eq!(style.visuals.panel_fill, p.bg);
            assert_eq!(style.visuals.override_text_color, Some(p.ink));
            assert_ne!(p.surface, p.ink);
        }
    }
}
