//! Playback panel (spec "Recording playback"); the session and the replay
//! opener live in `viewer-core`.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};
use recorder_core::time::RecorderClock;
use recorder_core::Recording;
use viewer_core::playback::{clock_text, Controls, DownloadJob, PlaybackSession};
pub use viewer_core::playback::{replay_opener, Opener};

use super::download::{self, Format};

pub struct PlaybackView {
    session: PlaybackSession,
    /// Set on the first frame; repainted from the player's threads.
    repaint: Arc<OnceLock<egui::Context>>,
    clock: RecorderClock,
    camera: String,
    texture: Option<egui::TextureHandle>,
    scrub: Option<f32>,
    /// The video alone fills the screen (no other UI).
    video_fullscreen: bool,
    fullscreen_since: Option<std::time::Instant>,
    /// The window has reported fullscreen since entering, so a later
    /// non-fullscreen report means the user left it another way.
    fullscreen_confirmed: bool,
    /// Leave window fullscreen on the next frame (after close()).
    restore_window: bool,
    download_dir: String,
    download_format: Format,
    download: Option<DownloadJob>,
    download_result: Option<Result<PathBuf, String>>,
}

impl PlaybackView {
    pub fn new(opener: Opener, clock: RecorderClock) -> Self {
        let repaint: Arc<OnceLock<egui::Context>> = Arc::default();
        let wake = repaint.clone();
        Self {
            session: PlaybackSession::new(
                opener,
                Arc::new(move || {
                    if let Some(ctx) = wake.get() {
                        ctx.request_repaint();
                    }
                }),
            ),
            repaint,
            clock,
            camera: String::new(),
            texture: None,
            scrub: None,
            video_fullscreen: false,
            fullscreen_since: None,
            fullscreen_confirmed: false,
            restore_window: false,
            download_dir: download::default_folder().display().to_string(),
            download_format: Format::Mp4,
            download: None,
            download_result: None,
        }
    }

    pub fn recording(&self) -> Option<&Recording> {
        self.session.recording()
    }

    pub fn is_active(&self) -> bool {
        self.session.is_active()
    }

    /// Play `rec` from its start. Any earlier session is closed first.
    pub fn open(&mut self, rec: Recording, camera: String) {
        self.close();
        self.camera = camera;
        self.session.open(rec);
    }

    /// Close the session (if any); the selection stays for Retry or Play.
    pub fn close(&mut self) {
        self.session.close();
        self.clear_video();
    }

    fn clear_video(&mut self) {
        self.texture = None;
        if std::mem::take(&mut self.video_fullscreen) {
            self.restore_window = true;
        }
        self.scrub = None;
    }

    pub fn retry(&mut self) {
        self.close();
        self.session.retry();
    }

    pub fn controls(&self, seek_capability: bool) -> Controls {
        self.session.controls(seek_capability)
    }

    pub fn error(&self) -> Option<String> {
        self.session.error()
    }

    pub fn position(&self) -> Option<Duration> {
        self.session.position()
    }

    /// Advance the session and upload its newest picture.
    pub fn update(&mut self, ctx: &egui::Context) {
        self.repaint.get_or_init(|| ctx.clone());
        let was_playing = self.session.is_playing();
        if let Some(p) = self.session.update() {
            crate::texture::upload(
                ctx,
                &mut self.texture,
                "playback",
                p.width,
                p.height,
                &p.rgba,
            );
        }
        if was_playing && self.session.error().is_some() {
            self.clear_video();
        }
    }

    pub fn toggle_pause(&mut self) {
        self.session.toggle_pause();
    }

    pub fn seek(&mut self, to: Duration) {
        self.session.seek(to);
    }

    fn duration(&self) -> Duration {
        self.session.duration()
    }

    /// Download the selected recording into the chosen folder (spec
    /// "Download recordings"). It opens its own replay over the shared
    /// sign-in, so playback can continue meanwhile.
    pub fn start_download(&mut self) {
        let Some(rec) = self.session.recording().cloned() else {
            return;
        };
        if self.download.is_some() {
            return;
        }
        let dir = PathBuf::from(self.download_dir.trim());
        if !dir.is_dir() {
            self.download_result = Some(Err(format!("{} is not a folder", dir.display())));
            return;
        }
        let name = download::file_name(
            &self.camera,
            self.clock.to_local(rec.start),
            self.download_format,
        );
        let dest = download::unique_path(&dir, &name);
        match DownloadJob::start(
            self.session.opener().clone(),
            rec,
            dest,
            self.download_format,
        ) {
            Ok(job) => {
                self.download = Some(job);
                self.download_result = None;
            }
            Err(e) => self.download_result = Some(Err(e)),
        }
    }

    /// On exit: cancel a running download and give it a moment to remove
    /// its partial file.
    pub fn cancel_download_and_wait(&mut self) {
        if let Some(job) = self.download.take() {
            job.cancel_and_wait();
        }
    }

    pub fn cancel_download(&self) {
        if let Some(j) = &self.download {
            j.cancel();
        }
    }

    fn poll_download(&mut self) {
        let Some(outcome) = self.download.as_ref().and_then(DownloadJob::poll) else {
            return;
        };
        self.download = None;
        self.download_result = Some(outcome);
    }

    fn download_row(&mut self, ui: &mut egui::Ui) {
        self.poll_download();
        ui.horizontal(|ui| {
            ui.label("Save to");
            ui.add_enabled(
                self.download.is_none(),
                egui::TextEdit::singleline(&mut self.download_dir).desired_width(260.0),
            );
            ui.add_enabled_ui(self.download.is_none(), |ui| {
                egui::ComboBox::from_id_salt("download-format")
                    .selected_text(self.download_format.label())
                    .show_ui(ui, |ui| {
                        for f in [Format::Mp4, Format::Original] {
                            ui.selectable_value(&mut self.download_format, f, f.label());
                        }
                    });
            });
            match &self.download {
                Some(job) => {
                    let done = job.permille();
                    ui.add(
                        egui::ProgressBar::new(done as f32 / 1000.0)
                            .desired_width(160.0)
                            .show_percentage(),
                    );
                    if ui.button("Cancel").clicked() {
                        self.cancel_download();
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                }
                None => {
                    if ui
                        .add_enabled(self.recording().is_some(), egui::Button::new("Download"))
                        .on_hover_text(
                            "Save this recording without re-encoding; the recorder keeps its copy",
                        )
                        .clicked()
                    {
                        self.start_download();
                    }
                }
            }
            match &self.download_result {
                Some(Ok(p)) => {
                    ui.colored_label(Color32::LIGHT_GREEN, format!("Saved {}", p.display()));
                }
                Some(Err(m)) => {
                    ui.colored_label(Color32::LIGHT_RED, m);
                }
                None => {}
            }
        });
    }

    pub fn is_video_fullscreen(&self) -> bool {
        self.video_fullscreen
    }

    /// Show the video alone, filling the screen.
    pub fn enter_fullscreen(&mut self, ctx: &egui::Context) {
        self.video_fullscreen = true;
        self.fullscreen_since = Some(std::time::Instant::now());
        self.fullscreen_confirmed = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
    }

    pub fn exit_fullscreen(&mut self, ctx: &egui::Context) {
        self.video_fullscreen = false;
        self.fullscreen_since = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
    }

    fn paint_video(&self, painter: &egui::Painter, rect: egui::Rect) {
        painter.rect_filled(rect, 0.0, Color32::BLACK);
        if let Some(t) = &self.texture {
            let [w, h] = t.size();
            let fit = crate::live::layout::fit(
                crate::live::layout::Cell {
                    x: rect.min.x,
                    y: rect.min.y,
                    w: rect.width(),
                    h: rect.height(),
                },
                w,
                h,
            );
            painter.image(
                t.id(),
                egui::Rect::from_min_size(egui::pos2(fit.x, fit.y), egui::vec2(fit.w, fit.h)),
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else if let Some(msg) = self.error() {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                egui::FontId::proportional(15.0),
                Color32::LIGHT_RED,
            );
        } else if self.session.is_opening() {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Opening recording…",
                egui::FontId::proportional(15.0),
                Color32::GRAY,
            );
        }
    }

    /// Fullscreen: the video only. Double-click or Escape returns, as does
    /// leaving fullscreen through the window manager.
    pub fn fullscreen_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.update(&ctx);
        ctx.request_repaint_after(Duration::from_millis(200));
        let rect = ui.max_rect();
        let response = ui.interact(rect, ui.id().with("fullscreen-video"), egui::Sense::click());
        let painter = ui.painter_at(rect);
        self.paint_video(&painter, rect);
        if self
            .fullscreen_since
            .is_some_and(|t| t.elapsed() < Duration::from_millis(2500))
        {
            // Bottom centre, on a dark pill: the DVR draws its own
            // timestamp along the top of the picture.
            let galley = painter.layout_no_wrap(
                "Double-click or press Esc to exit full screen".into(),
                egui::FontId::proportional(16.0),
                Color32::WHITE,
            );
            let pill = egui::Align2::CENTER_BOTTOM.anchor_size(
                rect.center_bottom() - egui::vec2(0.0, 32.0),
                galley.size() + egui::vec2(24.0, 12.0),
            );
            painter.rect_filled(pill, 8.0, Color32::from_black_alpha(190));
            painter.galley(pill.min + egui::vec2(12.0, 6.0), galley, Color32::WHITE);
        }
        let window_fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        if window_fullscreen {
            self.fullscreen_confirmed = true;
        }
        let left_elsewhere = self.fullscreen_confirmed && !window_fullscreen;
        if response.double_clicked()
            || ctx.input(|i| i.key_pressed(egui::Key::Escape))
            || left_elsewhere
        {
            self.exit_fullscreen(&ctx);
        }
    }

    /// The panel; returns a navigation request (previous / next).
    pub fn ui(&mut self, ui: &mut egui::Ui, seek_capability: bool) -> Option<Nav> {
        self.update(ui.ctx());
        if self.is_active() {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        let mut nav = None;
        let controls = self.controls(seek_capability);
        let info = self.recording().map(|r| {
            let start = self.clock.to_local(r.start).format("%Y-%m-%d %H:%M:%S");
            format!(
                "{} · {start} · {}",
                self.camera,
                crate::recordings::model::kind_label(r.kind)
            )
        });
        ui.horizontal(|ui| {
            ui.strong(info.unwrap_or_default());
            ui.label(
                RichText::new("RECORDED")
                    .color(Color32::BLACK)
                    .background_color(Color32::from_rgb(120, 170, 255)),
            )
            .on_hover_text("Historical footage, not live");
        });
        let video_h = (ui.available_height() - 100.0).max(80.0);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), video_h),
            egui::Sense::click(),
        );
        let painter = ui.painter_at(rect);
        self.paint_video(&painter, rect);
        if std::mem::take(&mut self.restore_window) {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        if response.double_clicked() && self.recording().is_some() {
            self.enter_fullscreen(ui.ctx());
        }

        let total = self.duration();
        let pos = self
            .position()
            .unwrap_or(self.session.resume_at())
            .min(total);
        ui.horizontal(|ui| {
            if ui.button("⏮").on_hover_text("Previous recording").clicked() {
                nav = Some(Nav::Previous);
            }
            match controls.play_pause {
                Some(label) => {
                    if ui.button(label).clicked() {
                        self.toggle_pause();
                    }
                }
                None => {
                    ui.add_enabled(false, egui::Button::new("Play"));
                }
            }
            if ui
                .add_enabled(controls.stop, egui::Button::new("Stop"))
                .clicked()
            {
                self.session.stop();
                self.clear_video();
            }
            if ui.button("⏭").on_hover_text("Next recording").clicked() {
                nav = Some(Nav::Next);
            }
            if controls.retry && ui.button("Retry").clicked() {
                self.retry();
            }
            ui.label(format!("{} / {}", clock_text(pos), clock_text(total)));
            let mut value = self.scrub.unwrap_or(pos.as_secs_f32());
            let slider = egui::Slider::new(&mut value, 0.0..=total.as_secs_f32().max(0.001))
                .show_value(false);
            let r = ui.add_enabled(controls.seek.is_ok(), slider);
            let r = match &controls.seek {
                Err(why) => r.on_disabled_hover_text(why.clone()),
                Ok(()) => r,
            };
            if r.dragged() {
                self.scrub = Some(value);
            }
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                self.scrub = None;
                self.seek(Duration::from_secs_f32(value.max(0.0)));
            }
            if ui
                .button("Fullscreen")
                .on_hover_text("Video only; double-click or Esc to return")
                .clicked()
            {
                self.enter_fullscreen(ui.ctx());
            }
        });
        self.download_row(ui);
        nav
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    Previous,
    Next,
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use recorder_core::{ChannelId, RecordingId, RecordingKind};

    use super::*;

    fn rec(n: u32) -> Recording {
        let start = Utc
            .with_ymd_and_hms(2026, 12, 16, 9, n, 0)
            .single()
            .expect("t");
        Recording {
            id: RecordingId(format!("r{n}")),
            channel_id: ChannelId::new(1).expect("ch"),
            start,
            end: Some(start + chrono::Duration::seconds(40)),
            kind: RecordingKind::Unknown,
            duration: Some(Duration::from_secs(40)),
            source_locator: String::new(),
        }
    }

    fn clock() -> RecorderClock {
        RecorderClock::from_name("Europe/London").expect("tz")
    }

    fn click_input(time: f64, clicks: &[f64]) -> egui::RawInput {
        let mut i = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            time: Some(time),
            ..Default::default()
        };
        let at = egui::pos2(400.0, 300.0);
        i.events.push(egui::Event::PointerMoved(at));
        for _ in clicks {
            for pressed in [true, false] {
                i.events.push(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
        i
    }

    fn fullscreen_frame(ctx: &egui::Context, v: &mut PlaybackView, input: egui::RawInput) {
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| v.fullscreen_ui(ui));
        });
    }

    #[test]
    fn fullscreen_shows_the_video_and_double_click_or_escape_returns() {
        let ctx = egui::Context::default();
        let quiet: Opener = Arc::new(|_, _| {});
        let mut v = PlaybackView::new(quiet, clock());
        v.open(rec(1), "CH1".into());
        v.enter_fullscreen(&ctx);
        assert!(v.is_video_fullscreen());
        fullscreen_frame(&ctx, &mut v, click_input(0.0, &[]));
        assert!(v.is_video_fullscreen(), "stays until asked");
        fullscreen_frame(&ctx, &mut v, click_input(1.0, &[1.0]));
        fullscreen_frame(&ctx, &mut v, click_input(1.1, &[1.1]));
        assert!(!v.is_video_fullscreen(), "double-click returns");

        v.enter_fullscreen(&ctx);
        let mut esc = click_input(3.0, &[]);
        esc.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        fullscreen_frame(&ctx, &mut v, esc);
        assert!(!v.is_video_fullscreen(), "Escape returns");

        v.enter_fullscreen(&ctx);
        v.close();
        assert!(
            !v.is_video_fullscreen() && v.restore_window,
            "closing leaves fullscreen"
        );
    }
}
