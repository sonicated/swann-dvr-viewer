//! Playback of one recording at a time (spec "Recording playback").

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Color32, RichText};
use media::{
    MediaError, Next, OpenH264Decoder, Pacing, Player, PlayerOptions, PlayerState, Source,
};
use recorder_core::connection::failure_message;
use recorder_core::time::RecorderClock;
use recorder_core::{BackendError, Recording};

use super::download::{self, Control, DownloadError, Format};

/// Playback sources alive (open DVR replay connections), counted until the
/// source is dropped (single-session and leak checks).
static SESSIONS: AtomicUsize = AtomicUsize::new(0);

pub fn open_sessions() -> usize {
    SESSIONS.load(Ordering::SeqCst)
}

/// Wraps a source so its lifetime is counted.
pub struct Counted(Box<dyn Source>);

impl Counted {
    pub fn new(inner: Box<dyn Source>) -> Self {
        SESSIONS.fetch_add(1, Ordering::SeqCst);
        Self(inner)
    }
}

impl Source for Counted {
    fn next(&mut self, timeout: Duration) -> Result<Next, MediaError> {
        self.0.next(timeout)
    }
    fn can_seek(&self) -> bool {
        self.0.can_seek()
    }
    fn seek(&mut self, to: Duration) -> Result<(), MediaError> {
        self.0.seek(to)
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        SESSIONS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// An opened recording, ready to play.
pub struct Opened {
    pub source: Counted,
    pub seek_supported: bool,
}

/// Opens `recording` off the UI thread and sends the result.
pub type Opener = Arc<dyn Fn(Recording, Sender<Result<Opened, BackendError>>) + Send + Sync>;

enum State {
    Idle,
    Opening(u64, Receiver<Result<Opened, BackendError>>),
    Playing {
        player: Player,
        seek_supported: bool,
    },
    Failed(BackendError),
}

/// What the transport bar offers, with a reason for anything disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Controls {
    pub play_pause: Option<&'static str>,
    pub stop: bool,
    pub seek: Result<(), String>,
    pub retry: bool,
}

pub struct PlaybackView {
    opener: Opener,
    clock: RecorderClock,
    recording: Option<Recording>,
    camera: String,
    state: State,
    generation: u64,
    texture: Option<egui::TextureHandle>,
    /// Where to resume after a failure (retry).
    resume_at: Duration,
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

struct DownloadJob {
    ctl: Control,
    result: Receiver<Result<PathBuf, DownloadError>>,
}

impl PlaybackView {
    pub fn new(opener: Opener, clock: RecorderClock) -> Self {
        Self {
            opener,
            clock,
            recording: None,
            camera: String::new(),
            state: State::Idle,
            generation: 0,
            texture: None,
            resume_at: Duration::ZERO,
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
        self.recording.as_ref()
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// Play `rec` from its start. Any earlier session is closed first.
    pub fn open(&mut self, rec: Recording, camera: String) {
        self.close();
        self.recording = Some(rec);
        self.camera = camera;
        self.resume_at = Duration::ZERO;
        self.start();
    }

    fn start(&mut self) {
        let Some(rec) = self.recording.clone() else {
            return;
        };
        self.generation += 1;
        let (tx, rx) = mpsc::channel();
        (self.opener)(rec, tx);
        self.state = State::Opening(self.generation, rx);
    }

    /// Close the session (if any); the selection stays for Retry or Play.
    pub fn close(&mut self) {
        let old = std::mem::replace(&mut self.state, State::Idle);
        if let State::Playing { player, .. } = old {
            // Stopping joins the replay threads; keep it off the UI thread.
            let _ = std::thread::Builder::new()
                .name("playback-close".into())
                .spawn(move || player.stop());
        }
        // An open still in flight is dropped (with its source) on arrival.
        self.texture = None;
        if std::mem::take(&mut self.video_fullscreen) {
            self.restore_window = true;
        }
        self.scrub = None;
        tracing::debug!(
            "playback closed; {} replay session(s) open",
            open_sessions()
        );
    }

    pub fn retry(&mut self) {
        self.close();
        self.start();
    }

    pub fn controls(&self, seek_capability: bool) -> Controls {
        match &self.state {
            State::Idle => Controls {
                play_pause: self.recording.as_ref().map(|_| "Play"),
                stop: false,
                seek: Err("Start playback to seek".into()),
                retry: false,
            },
            State::Opening(..) => Controls {
                play_pause: None,
                stop: true,
                seek: Err("Opening…".into()),
                retry: false,
            },
            State::Playing {
                player,
                seek_supported,
            } => Controls {
                play_pause: Some(match player.state() {
                    PlayerState::Paused | PlayerState::Ended => "Play",
                    _ => "Pause",
                }),
                stop: true,
                seek: if !seek_capability {
                    Err("This recorder does not support seeking in recordings".into())
                } else if !seek_supported {
                    Err("Seeking is not available for this recording".into())
                } else {
                    Ok(())
                },
                retry: false,
            },
            State::Failed(e) => Controls {
                play_pause: None,
                stop: false,
                seek: Err("Playback failed".into()),
                retry: !matches!(e, BackendError::RecordingUnavailable) && !e.is_terminal_auth(),
            },
        }
    }

    pub fn error(&self) -> Option<String> {
        match &self.state {
            State::Failed(BackendError::RecordingUnavailable) => Some(
                "This recording is no longer on the recorder (overwritten or deleted). The list is \
                 unchanged; choose another recording."
                    .into(),
            ),
            State::Failed(e) if e.is_transient() => Some(format!(
                "Playback stopped: {} Retry continues from {}.",
                failure_message(e),
                clock_text(self.resume_at)
            )),
            State::Failed(e) => Some(format!("Playback failed: {}", failure_message(e))),
            _ => None,
        }
    }

    pub fn position(&self) -> Option<Duration> {
        match &self.state {
            State::Playing { player, .. } => player.position(),
            _ => None,
        }
    }

    /// Advance: receive an opened source, take pictures, notice failures.
    pub fn update(&mut self, ctx: &egui::Context) {
        if let State::Opening(gen, rx) = &self.state {
            let gen = *gen;
            match rx.try_recv() {
                Ok(_) if gen != self.generation => {} // superseded: dropped here
                Ok(Ok(opened)) => self.play(ctx, opened),
                Ok(Err(e)) => self.state = State::Failed(e),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.state = State::Failed(BackendError::Protocol("opening stopped".into()))
                }
            }
        }
        if let State::Playing { player, .. } = &self.state {
            if let Some(p) = player.take_picture() {
                let image = egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.rgba);
                match &mut self.texture {
                    Some(t) => t.set(image, egui::TextureOptions::LINEAR),
                    None => {
                        self.texture =
                            Some(ctx.load_texture("playback", image, egui::TextureOptions::LINEAR))
                    }
                }
            }
            if let Some(pos) = player.position() {
                self.resume_at = pos;
            }
            if let PlayerState::Failed(e) = player.state() {
                let err: BackendError = e.into();
                self.close();
                self.state = State::Failed(err);
            }
        }
    }

    fn play(&mut self, ctx: &egui::Context, opened: Opened) {
        let repaint = ctx.clone();
        let decoder = match OpenH264Decoder::new() {
            Ok(d) => d,
            Err(e) => {
                self.state = State::Failed(e.into());
                return;
            }
        };
        match Player::open(
            Box::new(opened.source),
            Box::new(decoder),
            PlayerOptions {
                pacing: Pacing::Realtime,
                on_frame: Some(Arc::new(move || repaint.request_repaint())),
            },
        ) {
            Ok(player) => {
                if self.resume_at > Duration::ZERO && opened.seek_supported {
                    let _ = player.seek(self.resume_at);
                }
                self.state = State::Playing {
                    player,
                    seek_supported: opened.seek_supported,
                };
            }
            Err(e) => self.state = State::Failed(e.into()),
        }
    }

    pub fn toggle_pause(&mut self) {
        match &self.state {
            State::Playing { player, .. } => match player.state() {
                PlayerState::Paused => player.play(),
                PlayerState::Ended => {
                    let _ = player.seek(Duration::ZERO);
                    player.play();
                }
                _ => player.pause(),
            },
            State::Idle if self.recording.is_some() => self.start(),
            _ => {}
        }
    }

    pub fn seek(&mut self, to: Duration) {
        if let State::Playing { player, .. } = &self.state {
            let _ = player.seek(to);
            self.resume_at = to;
        }
    }

    fn duration(&self) -> Duration {
        self.recording
            .as_ref()
            .and_then(|r| {
                r.duration
                    .or_else(|| r.end.and_then(|e| (e - r.start).to_std().ok()))
            })
            .unwrap_or_default()
    }

    pub fn is_downloading(&self) -> bool {
        self.download.is_some()
    }

    /// Download the selected recording into the chosen folder (spec
    /// "Download recordings"). It opens its own replay over the shared
    /// sign-in, so playback can continue meanwhile.
    pub fn start_download(&mut self) {
        let Some(rec) = self.recording.clone() else {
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
        let (format, duration) = (self.download_format, self.duration());
        let ctl = Control::default();
        let (tx, rx) = mpsc::channel();
        let opener = self.opener.clone();
        let thread_ctl = ctl.clone();
        let spawned = std::thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                let (otx, orx) = mpsc::channel();
                opener(rec, otx);
                let result = match orx.recv_timeout(Duration::from_secs(30)) {
                    Ok(Ok(mut opened)) => {
                        download::to_file(&mut opened.source, &dest, format, duration, &thread_ctl)
                    }
                    Ok(Err(e)) => Err(DownloadError::Failed(failure_message(&e))),
                    Err(_) => Err(DownloadError::Failed(
                        "the recorder did not start the download".into(),
                    )),
                };
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.download = Some(DownloadJob { ctl, result: rx });
                self.download_result = None;
            }
            Err(e) => {
                self.download_result = Some(Err(format!("could not start the download: {e}")))
            }
        }
    }

    /// On exit: cancel a running download and give it a moment to remove
    /// its partial file.
    pub fn cancel_download_and_wait(&mut self) {
        if !self.is_downloading() {
            return;
        }
        self.cancel_download();
        if let Some(job) = &self.download {
            let _ = job.result.recv_timeout(Duration::from_secs(3));
        }
        self.download = None;
    }

    pub fn cancel_download(&self) {
        if let Some(j) = &self.download {
            j.ctl
                .cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn poll_download(&mut self) {
        let Some(job) = &self.download else {
            return;
        };
        let outcome = match job.result.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(DownloadError::Failed("the download stopped".into()))
            }
        };
        self.download = None;
        self.download_result = match outcome {
            Ok(path) => Some(Ok(path)),
            Err(DownloadError::Cancelled) => {
                Some(Err("Download cancelled; no file was kept.".into()))
            }
            Err(e) => Some(Err(format!(
                "Download failed: {e}. No partial file was kept."
            ))),
        };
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
                    let done = job.ctl.permille.load(std::sync::atomic::Ordering::Relaxed);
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
                        .add_enabled(self.recording.is_some(), egui::Button::new("Download"))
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
        } else if matches!(self.state, State::Opening(..)) {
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
        let info = self.recording.as_ref().map(|r| {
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
        if response.double_clicked() && self.recording.is_some() {
            self.enter_fullscreen(ui.ctx());
        }

        let total = self.duration();
        let pos = self.position().unwrap_or(self.resume_at).min(total);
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
                self.close();
                self.resume_at = Duration::ZERO;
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

fn clock_text(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use chrono::{TimeZone, Utc};
    use recorder_core::{ChannelId, RecordingId, RecordingKind};

    use super::*;

    /// A source that never produces anything (stands in for a DVR replay).
    struct Quiet;
    impl Source for Quiet {
        fn next(&mut self, timeout: Duration) -> Result<Next, MediaError> {
            std::thread::sleep(timeout.min(Duration::from_millis(20)));
            Ok(Next::Pending)
        }
        fn can_seek(&self) -> bool {
            true
        }
        fn seek(&mut self, _: Duration) -> Result<(), MediaError> {
            Ok(())
        }
    }

    /// Fails with `err` once, then opens quiet sources after `delay`.
    fn opener(delay: Duration, fail_first: Option<BackendError>) -> Opener {
        let fail = std::sync::Mutex::new(fail_first);
        Arc::new(move |_rec, tx| {
            if let Some(e) = fail.lock().expect("lock").take() {
                let _ = tx.send(Err(e));
                return;
            }
            std::thread::spawn(move || {
                std::thread::sleep(delay);
                let _ = tx.send(Ok(Opened {
                    source: Counted::new(Box::new(Quiet)),
                    seek_supported: true,
                }));
            });
        })
    }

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

    fn pump(v: &mut PlaybackView, ctx: &egui::Context, until: impl Fn(&PlaybackView) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !until(v) {
            assert!(Instant::now() < deadline, "timed out");
            v.update(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_sessions(n: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while open_sessions() != n {
            assert!(
                Instant::now() < deadline,
                "sessions {} != {n}",
                open_sessions()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn playing(v: &PlaybackView) -> bool {
        matches!(v.state, State::Playing { .. })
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

    // One test: the session count is global.
    #[test]
    fn playback_states_controls_and_single_session() {
        let ctx = egui::Context::default();

        // Controls per state, with reasons for anything disabled.
        let mut v = PlaybackView::new(opener(Duration::from_millis(30), None), clock());
        assert_eq!(v.controls(true).play_pause, None, "nothing selected");
        v.open(rec(1), "CH1".into());
        assert_eq!(v.controls(true).seek, Err("Opening…".into()));
        pump(&mut v, &ctx, playing);
        let c = v.controls(true);
        assert_eq!(
            (c.play_pause, c.stop, c.seek.clone()),
            (Some("Pause"), true, Ok(()))
        );
        assert!(v
            .controls(false)
            .seek
            .expect_err("seek disabled")
            .contains("does not support seeking"));
        v.toggle_pause();
        pump(&mut v, &ctx, |v| {
            v.controls(true).play_pause == Some("Play")
        });
        v.close();
        assert_eq!(
            v.controls(true).play_pause,
            Some("Play"),
            "stopped: play again"
        );
        wait_sessions(0);

        // Rapid switching: superseded opens and sessions are all closed.
        for n in 0..30 {
            v.open(rec(n % 50), "CH1".into());
            v.update(&ctx);
            if n % 7 == 0 {
                pump(&mut v, &ctx, playing);
            }
        }
        pump(&mut v, &ctx, playing);
        assert_eq!(v.recording().map(|r| r.id.0.clone()), Some("r29".into()));
        std::thread::sleep(Duration::from_millis(100)); // stale opens arrive
        v.update(&ctx);
        wait_sessions(1);
        v.close();
        wait_sessions(0);

        // Overwritten footage: a specific message, no retry, list untouched.
        let mut gone = PlaybackView::new(
            opener(Duration::ZERO, Some(BackendError::RecordingUnavailable)),
            clock(),
        );
        gone.open(rec(2), "CH1".into());
        pump(&mut gone, &ctx, |v| v.error().is_some());
        assert!(gone
            .error()
            .expect("msg")
            .contains("no longer on the recorder"));
        assert!(!gone.controls(true).retry);

        // Network loss: offered retry, which plays again.
        let mut lost = PlaybackView::new(
            opener(
                Duration::ZERO,
                Some(BackendError::Unreachable("reset".into())),
            ),
            clock(),
        );
        lost.open(rec(3), "CH1".into());
        pump(&mut lost, &ctx, |v| v.error().is_some());
        assert!(lost.controls(true).retry);
        assert!(lost.error().expect("msg").contains("Retry"));
        lost.retry();
        pump(&mut lost, &ctx, playing);
        lost.close();
        wait_sessions(0);
    }
}
