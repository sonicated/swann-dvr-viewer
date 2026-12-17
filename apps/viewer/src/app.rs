//! The application shell: sign in, then Live View (spec "Live View tab and
//! navigation": Live View is shown after a successful connection).

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui;
use recorder_core::backend::RecorderBackend;
use recorder_core::connection::failure_message;
use recorder_core::secrets::{Lookup, PasswordVault, SaveOutcome};
use recorder_core::time::RecorderClock;
use recorder_core::{BackendError, Capabilities, ConnectionConfig, Credentials, Profile};
use swann::backend::{SwannBackend, SwannSession};

use crate::live::tile::StreamEnv;
use crate::live::LiveView;
use crate::recordings::playback::{Counted, Opened, Opener};
use crate::recordings::{search, RecordingsView};
use crate::settings::{self, SettingsForm};

enum Phase {
    SignIn(SignIn),
    Connecting {
        creds: Credentials,
        /// Remember the password once the recorder accepts it.
        entered: bool,
        result: Receiver<Result<Capabilities, BackendError>>,
    },
    Live(Box<LiveView>, Box<RecordingsView>),
}

#[derive(Default)]
struct SignIn {
    password: String,
    error: Option<String>,
    notice: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Live,
    Recordings,
}

pub struct App {
    tab: Tab,
    profile: Profile,
    profile_path: Option<PathBuf>,
    vault: PasswordVault,
    phase: Phase,
    notice: Option<String>,
    /// Shown over the current phase; live streams pause while it is open.
    settings: Option<SettingsForm>,
    /// Credentials of the current sign-in, for Test Connection.
    session: Option<Credentials>,
    #[cfg(feature = "demo")]
    tour: Option<crate::demo::Tour>,
}

impl App {
    #[cfg_attr(feature = "demo", allow(dead_code))]
    pub fn new(
        ctx: &egui::Context,
        profile: Profile,
        profile_path: Option<PathBuf>,
        mut vault: PasswordVault,
        startup_error: Option<String>,
        first_run: bool,
    ) -> Self {
        let phase = match vault.lookup(&profile) {
            Lookup::Found(creds) => connect(ctx, &profile, creds, false),
            // Development only: unattended runs against the DVR. Compiled out
            // of release builds; the password is used for this session only.
            #[cfg(debug_assertions)]
            Lookup::Prompt { .. } if std::env::var_os("SWANN_PASSWORD").is_some() => {
                let pw = std::env::var("SWANN_PASSWORD").unwrap_or_default();
                connect(
                    ctx,
                    &profile,
                    Credentials::new(profile.username.clone(), pw),
                    false,
                )
            }
            Lookup::Prompt { reason } => Phase::SignIn(SignIn {
                error: startup_error,
                notice: reason.map(|r| format!("Saved password not used: {r}")),
                ..Default::default()
            }),
        };
        // Development only: open on a given tab for unattended checks.
        #[cfg(debug_assertions)]
        let tab = match std::env::var("SWANN_VIEWER_TAB").as_deref() {
            Ok("recordings") => Tab::Recordings,
            _ => Tab::Live,
        };
        #[cfg(not(debug_assertions))]
        let tab = Tab::Live;
        let settings = (first_run && matches!(phase, Phase::SignIn(_)))
            .then(|| SettingsForm::new(&profile, None, true));
        Self {
            tab,
            profile,
            profile_path,
            vault,
            phase,
            notice: None,
            settings,
            session: None,
            #[cfg(feature = "demo")]
            tour: None,
        }
    }

    /// Demo build: straight to Live View on synthetic cameras and recordings.
    #[cfg(feature = "demo")]
    pub fn demo(ctx: &egui::Context, vault: PasswordVault) -> Self {
        use crate::demo;
        ctx.set_theme(egui::Theme::Dark);
        let profile = demo::profile();
        let caps = demo::capabilities();
        let clock = RecorderClock::from_name(&profile.connection.timezone)
            .expect("the demo profile has a valid time zone");
        let recordings = RecordingsView::new(
            &profile,
            clock,
            caps.event_kinds,
            caps.is_mock,
            demo::starter(ctx),
            demo::opener(ctx),
            caps.seek,
        );
        let env = StreamEnv {
            config: profile.connection.clone(),
            creds: Credentials::new("demo", ""),
            repaint: ctx.clone(),
        };
        let live = LiveView::new(&profile, &caps, env);
        Self {
            tab: Tab::Live,
            profile,
            profile_path: None,
            vault,
            phase: Phase::Live(Box::new(live), Box::new(recordings)),
            notice: None,
            settings: None,
            session: None,
            tour: demo::Tour::from_env(),
        }
    }

    /// Demo build: one step of the screenshot tour.
    #[cfg(feature = "demo")]
    fn run_tour(&mut self, ctx: &egui::Context) {
        use crate::demo::Step;
        let Some(step) = self.tour.as_mut().and_then(|t| t.poll(ctx)) else {
            return;
        };
        match step {
            Step::Settings => return self.open_settings(),
            Step::Quit => return ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
        let Phase::Live(view, recordings) = &mut self.phase else {
            return;
        };
        match step {
            Step::EnlargeFirst => view.enlarge(recorder_core::ChannelId::new(1)),
            Step::Grid => view.enlarge(None),
            Step::Recordings => {
                self.tab = Tab::Recordings;
                view.set_active(false);
                recordings.shown();
            }
            Step::PlayRow(i) => recordings.play_index(i),
            Step::Shoot(_) | Step::Settings | Step::Quit => {}
        }
    }

    fn save_profile(&mut self) {
        if let Some(path) = &self.profile_path {
            if let Err(e) = self.profile.save(path) {
                tracing::warn!("saving profile: {e}");
                self.notice = Some(format!("Settings not saved: {e}"));
            }
        }
    }

    fn sign_in_ui(&mut self, ui: &mut egui::Ui) -> Option<Phase> {
        let Phase::SignIn(form) = &mut self.phase else {
            return None;
        };
        let mut next = None;
        let mut open_settings = false;
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.heading("Swann DVR Viewer");
            ui.add_space(12.0);
            ui.label(format!(
                "Sign in to {} as {}",
                self.profile.connection.host, self.profile.username
            ));
            ui.add_space(8.0);
            let field = ui.add(
                egui::TextEdit::singleline(&mut form.password)
                    .password(true)
                    .hint_text("DVR password"),
            );
            ui.checkbox(
                &mut self.profile.save_password,
                "Save password in the system credential store",
            );
            let submit = ui.button("Sign in").clicked()
                || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if let Some(e) = &form.error {
                ui.colored_label(egui::Color32::LIGHT_RED, e);
            }
            if let Some(n) = &form.notice {
                ui.weak(n);
            }
            ui.add_space(8.0);
            if ui.button("Settings…").clicked() {
                open_settings = true;
            }
            if submit && !form.password.is_empty() {
                let creds = Credentials::new(self.profile.username.clone(), form.password.as_str());
                form.password.clear();
                next = Some(connect(ui.ctx(), &self.profile, creds, true));
            }
        });
        if open_settings {
            self.settings = Some(SettingsForm::new(
                &self.profile,
                self.session.clone(),
                false,
            ));
        }
        next
    }

    /// Open settings; live streams close while it is shown.
    fn open_settings(&mut self) {
        if let Phase::Live(view, recordings) = &mut self.phase {
            view.set_active(false);
            if self.tab == Tab::Recordings {
                recordings.hidden();
            }
        }
        self.settings = Some(SettingsForm::new(
            &self.profile,
            self.session.clone(),
            false,
        ));
    }

    /// Back from settings without changes.
    fn close_settings(&mut self) {
        self.settings = None;
        if let Phase::Live(view, recordings) = &mut self.phase {
            view.set_active(self.tab == Tab::Live);
            if self.tab == Tab::Recordings {
                recordings.shown();
            }
        }
    }

    /// Apply saved settings: stop everything and sign in again.
    fn apply_settings(&mut self, ctx: &egui::Context, profile: Profile, password: Option<String>) {
        self.settings = None;
        if let Phase::Live(view, recordings) = &mut self.phase {
            view.stop_all();
            recordings.shutdown();
        }
        let same_account = self.profile.connection.host == profile.connection.host
            && self.profile.username == profile.username;
        if !same_account {
            self.vault.clear_session();
            self.session = None;
        }
        if self.profile.save_password && !profile.save_password {
            // Opting out removes the stored copy now, not at the next sign-in.
            let _ = self.vault.forget(&self.profile);
        }
        self.profile = profile;
        self.save_profile();
        self.phase = match password {
            Some(pw) => connect(
                ctx,
                &self.profile,
                Credentials::new(self.profile.username.clone(), pw),
                true,
            ),
            None => match self.vault.lookup(&self.profile) {
                Lookup::Found(creds) => connect(ctx, &self.profile, creds, false),
                Lookup::Prompt { reason } => Phase::SignIn(SignIn {
                    notice: reason.map(|r| format!("Saved password not used: {r}")),
                    ..Default::default()
                }),
            },
        };
    }

    fn poll_connect(&mut self, ctx: &egui::Context) -> Option<Phase> {
        let Phase::Connecting {
            creds,
            entered,
            result,
        } = &self.phase
        else {
            return None;
        };
        let outcome = match result.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(BackendError::Protocol("connection check stopped".into()))
            }
        };
        match outcome {
            Ok(caps) => {
                let creds = creds.clone();
                self.session = Some(creds.clone());
                if *entered {
                    match self.vault.remember(&self.profile, creds.expose_password()) {
                        SaveOutcome::NotStored(e) => {
                            self.notice = Some(format!(
                                "Password not saved: {e}. You will be asked again next time."
                            ));
                            self.profile.save_password = false;
                        }
                        SaveOutcome::Stored | SaveOutcome::SessionOnly => {}
                    }
                    if !self.profile.save_password {
                        let _ = self.vault.forget(&self.profile);
                        let _ = self.vault.remember(&self.profile, creds.expose_password());
                    }
                    self.save_profile();
                }
                let clock = match RecorderClock::from_name(&self.profile.connection.timezone) {
                    Ok(c) => c,
                    Err(e) => {
                        return Some(Phase::SignIn(SignIn {
                            error: Some(e),
                            ..Default::default()
                        }))
                    }
                };
                let starter = search::starter(
                    SwannBackend::new,
                    self.profile.connection.clone(),
                    creds.clone(),
                    ctx.clone(),
                );
                let recordings = RecordingsView::new(
                    &self.profile,
                    clock,
                    caps.event_kinds,
                    caps.is_mock,
                    starter,
                    replay_opener(self.profile.connection.clone(), creds.clone(), ctx.clone()),
                    caps.seek,
                );
                let env = StreamEnv {
                    config: self.profile.connection.clone(),
                    creds,
                    repaint: ctx.clone(),
                };
                Some(Phase::Live(
                    Box::new(LiveView::new(&self.profile, &caps, env)),
                    Box::new(recordings),
                ))
            }
            Err(e) => {
                // A rejected password is not kept, even for this session.
                if e.is_terminal_auth() {
                    self.vault.clear_session();
                }
                Some(Phase::SignIn(SignIn {
                    error: Some(failure_message(&e)),
                    ..Default::default()
                }))
            }
        }
    }
}

/// Opens DVR replays off the UI thread over one shared sign-in: the
/// recorder refuses a replay on a second sign-in while another replays
/// (ack 322), so playback never signs in twice. The sign-in is kept alive by
/// the backend's heartbeat and re-established once if a replay is refused.
fn replay_opener(config: ConnectionConfig, creds: Credentials, repaint: egui::Context) -> Opener {
    let backend = Arc::new(SwannBackend::new());
    let shared: Arc<tokio::sync::Mutex<Option<Arc<SwannSession>>>> = Arc::default();
    Arc::new(move |rec, tx| {
        let (config, creds, repaint) = (config.clone(), creds.clone(), repaint.clone());
        let (backend, shared) = (backend.clone(), shared.clone());
        let spawned = std::thread::Builder::new()
            .name("open-replay".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| BackendError::Protocol(format!("runtime: {e}")))
                    .and_then(|rt| {
                        rt.block_on(async {
                            // One sign-in at a time: concurrent opens wait here.
                            let mut slot = shared.lock().await;
                            for attempt in 0..2 {
                                let session = match slot.as_ref() {
                                    Some(s) if attempt == 0 => s.clone(),
                                    _ => {
                                        let s = Arc::new(backend.connect(&config, &creds).await?);
                                        *slot = Some(s.clone());
                                        s
                                    }
                                };
                                match backend.replay_source(&session, &rec.id) {
                                    Ok(source) => {
                                        return Ok(Opened {
                                            source: Counted::new(Box::new(source)),
                                            seek_supported: true,
                                        })
                                    }
                                    Err(e) if attempt == 0 && !e.is_terminal_auth() => {
                                        tracing::info!("replay refused ({e}); signing in again");
                                    }
                                    Err(e) => return Err(e),
                                }
                            }
                            Err(BackendError::Protocol("replay could not be opened".into()))
                        })
                    });
                let _ = tx.send(result);
                repaint.request_repaint();
            });
        if let Err(e) = spawned {
            tracing::warn!("could not start opening a recording: {e}");
        }
    })
}

/// Sign in to the recorder on a background thread (the UI never blocks).
fn connect(ctx: &egui::Context, profile: &Profile, creds: Credentials, entered: bool) -> Phase {
    let (tx, rx) = mpsc::channel();
    let config = profile.connection.clone();
    let c = creds.clone();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("sign-in".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| BackendError::Protocol(format!("runtime: {e}")))
                .and_then(|rt| {
                    rt.block_on(async {
                        let backend = SwannBackend::new();
                        let session = backend.connect(&config, &c).await?;
                        let caps = backend.get_capabilities(&session).await;
                        let _ = backend.disconnect(session).await;
                        caps
                    })
                });
            let _ = tx.send(result);
            repaint.request_repaint();
        });
    if let Err(e) = spawned {
        return Phase::SignIn(SignIn {
            error: Some(format!("could not start sign-in: {e}")),
            ..Default::default()
        });
    }
    Phase::Connecting {
        creds,
        entered,
        result: rx,
    }
}

/// Development only: `SWANN_VIEWER_SCREENSHOT=out.ppm` saves this window
/// (never the rest of the desktop) as a PPM image 10 s after start.
#[cfg(debug_assertions)]
fn dev_screenshot(ctx: &egui::Context) {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    static REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(path) = std::env::var_os("SWANN_VIEWER_SCREENSHOT") else {
        return;
    };
    let start = *START.get_or_init(Instant::now);
    if start.elapsed() >= Duration::from_secs(10)
        && !REQUESTED.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
    }
    ctx.input(|i| {
        for e in &i.raw.events {
            if let egui::Event::Screenshot { image, .. } = e {
                let [w, h] = image.size;
                let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                for p in &image.pixels {
                    ppm.extend_from_slice(&[p.r(), p.g(), p.b()]);
                }
                let _ = std::fs::write(&path, ppm);
            }
        }
    });
    ctx.request_repaint_after(Duration::from_millis(250));
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        dev_screenshot(ctx);
        #[cfg(feature = "demo")]
        self.run_tour(ctx);
        let next = match &self.phase {
            Phase::Connecting { .. } => self.poll_connect(ctx),
            _ => None,
        };
        if let Some(p) = next {
            self.phase = p;
        }
        // Recording fullscreen: the video alone, no tabs, panels or controls.
        if let Phase::Live(_, recordings) = &mut self.phase {
            if self.tab == Tab::Recordings && recordings.playback_fullscreen() {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(egui::Color32::BLACK))
                    .show(ctx, |ui| recordings.playback_fullscreen_ui(ui));
                return;
            }
        }
        if let Some(n) = self.notice.clone() {
            egui::TopBottomPanel::bottom("notice").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(&n);
                    if ui.small_button("Dismiss").clicked() {
                        self.notice = None;
                    }
                });
            });
        }
        if self.settings.is_some() {
            let mut action = settings::Action::None;
            egui::CentralPanel::default().show(ctx, |ui| {
                if let Some(form) = &mut self.settings {
                    action = form.ui(ui);
                }
            });
            match action {
                settings::Action::None => {}
                settings::Action::Cancel => self.close_settings(),
                settings::Action::Save { profile, password } => {
                    self.apply_settings(ctx, *profile, password)
                }
            }
            return;
        }
        let mut wants_settings = false;
        egui::CentralPanel::default().show(ctx, |ui| {
            let next = match &mut self.phase {
                Phase::SignIn(_) => self.sign_in_ui(ui),
                Phase::Connecting { .. } => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        ui.spinner();
                        ui.label(format!("Connecting to {}…", self.profile.connection.host));
                    });
                    None
                }
                Phase::Live(view, recordings) => {
                    let before = self.tab;
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.tab, Tab::Live, "Live View");
                        ui.selectable_value(&mut self.tab, Tab::Recordings, "Recordings");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Settings").clicked() {
                                wants_settings = true;
                            }
                        });
                    });
                    if self.tab != before {
                        // Leaving Live View closes its streams (live-view spec).
                        view.set_active(self.tab == Tab::Live);
                        if self.tab == Tab::Recordings {
                            recordings.shown();
                        } else {
                            recordings.hidden();
                        }
                    }
                    ui.separator();
                    match self.tab {
                        Tab::Live => view.ui(ui),
                        Tab::Recordings => recordings.ui(ui),
                    }
                    None
                }
            };
            if let Some(p) = next {
                self.phase = p;
            }
        });
        if wants_settings {
            self.open_settings();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Phase::Live(view, recordings) = &mut self.phase {
            view.stop_all();
            recordings.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use recorder_core::{ChannelId, RecordingQuery};

    use super::*;
    use crate::recordings::playback::open_sessions;

    fn local(key: &str) -> Option<String> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../probe.local.toml");
        let text = std::fs::read_to_string(path).ok()?;
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            let v = v.trim().trim_matches('"');
            (k.trim() == key && !v.is_empty()).then(|| v.to_string())
        })
    }

    fn open(opener: &Opener, rec: &recorder_core::Recording) -> Result<Opened, BackendError> {
        let (tx, rx) = mpsc::channel();
        opener(rec.clone(), tx);
        rx.recv_timeout(Duration::from_secs(20))
            .map_err(|e| BackendError::Timeout(e.to_string()))?
    }

    /// Opt-in: `cargo test -p viewer -- --ignored dvr_playback_opener`.
    /// Regression for "ack 1 for message type 121" (expired sign-in) and
    /// ack 322 (a second sign-in replaying): switching recordings back to
    /// back, and opening after 30 s idle, both work.
    #[test]
    #[ignore = "needs the DVR and credentials"]
    fn dvr_playback_opener_survives_switching_and_idle() {
        let Some(password) = std::env::var("SWANN_PASSWORD")
            .ok()
            .or_else(|| local("password"))
        else {
            eprintln!("skipped: no SWANN_PASSWORD or probe.local.toml");
            return;
        };
        let mut config = ConnectionConfig::default();
        if let Some(h) = local("host") {
            config.host = h;
        }
        let creds = Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let recs = rt.block_on(async {
            let b = SwannBackend::new();
            let s = b.connect(&config, &creds).await.expect("connect");
            let bounds = b
                .get_archive_bounds(&s)
                .await
                .expect("bounds")
                .expect("recordings");
            let q = RecordingQuery {
                channels: vec![ChannelId::new(2).expect("ch2")],
                start: bounds.end - chrono::Duration::days(7),
                end: bounds.end,
                kind: None,
            };
            b.search_recordings(&s, &q, None)
                .await
                .expect("search")
                .items
        });
        assert!(recs.len() >= 3, "need three CH2 recordings");
        let opener = replay_opener(config, creds, egui::Context::default());

        // Back to back: each open while the previous replay is still open.
        let mut held = Vec::new();
        for r in &recs[..3] {
            let t = Instant::now();
            let opened = open(&opener, r).unwrap_or_else(|e| panic!("{}: {e}", r.id.0));
            eprintln!("opened {} in {:.2} s", r.id.0, t.elapsed().as_secs_f64());
            held.push(opened);
        }
        drop(held);
        assert_eq!(open_sessions(), 0);

        std::thread::sleep(Duration::from_secs(30));
        let opened = open(&opener, &recs[0]).expect("open after 30 s idle");
        drop(opened);
        eprintln!("open after 30 s idle: ok");
    }
    /// Opt-in (task 8.6): `cargo test -p viewer -- --ignored dvr_download`.
    #[test]
    #[ignore = "needs the DVR and credentials"]
    fn dvr_download_writes_mp4_and_original() {
        use crate::recordings::download::{self, Control, Format};

        let Some(password) = std::env::var("SWANN_PASSWORD")
            .ok()
            .or_else(|| local("password"))
        else {
            eprintln!("skipped: no SWANN_PASSWORD or probe.local.toml");
            return;
        };
        let mut config = ConnectionConfig::default();
        if let Some(h) = local("host") {
            config.host = h;
        }
        let creds = Credentials::new(local("user").unwrap_or_else(|| "admin".into()), password);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        let rec = rt.block_on(async {
            let b = SwannBackend::new();
            let s = b.connect(&config, &creds).await.expect("connect");
            let bounds = b
                .get_archive_bounds(&s)
                .await
                .expect("bounds")
                .expect("recordings");
            let q = RecordingQuery {
                channels: vec![ChannelId::new(2).expect("ch2")],
                start: bounds.end - chrono::Duration::days(7),
                end: bounds.end,
                kind: None,
            };
            b.search_recordings(&s, &q, None)
                .await
                .expect("search")
                .items
                .into_iter()
                .find(|r| r.duration.is_some_and(|d| d >= Duration::from_secs(20)))
                .expect("a CH2 recording of 20 s or more")
        });
        let length = rec.duration.expect("duration");
        let opener = replay_opener(config, creds, egui::Context::default());
        let dir = std::env::temp_dir().join(format!("viewer-dvr-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        // A recording keeps playing (its replay stays open) during the downloads.
        let playing = open(&opener, &rec).expect("open playback");
        for format in [Format::Mp4, Format::Original] {
            let mut opened = open(&opener, &rec).expect("open");
            let dest = dir.join(format!("clip.{}", format.extension()));
            let ctl = Control::default();
            let t = Instant::now();
            let path = download::to_file(&mut opened.source, &dest, format, length, &ctl)
                .expect("download");
            let size = std::fs::metadata(&path).expect("file").len();
            eprintln!(
                "{format:?}: {} bytes in {:.1} s",
                size,
                t.elapsed().as_secs_f64()
            );
            assert!(size > 100_000);
            let ffprobe = std::process::Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&path)
                .output();
            if let (Format::Mp4, Ok(out)) = (format, &ffprobe) {
                let secs: f64 = String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .parse()
                    .unwrap_or(0.0);
                eprintln!(
                    "MP4 duration {secs:.2} s, recording {:.0} s",
                    length.as_secs_f64()
                );
                assert!(
                    (secs - length.as_secs_f64()).abs() <= 1.5,
                    "duration {secs} vs {length:?}"
                );
                let decode = std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-i"])
                    .arg(&path)
                    .args(["-f", "null", "-"])
                    .output()
                    .expect("ffmpeg");
                assert!(
                    decode.status.success() && decode.stderr.is_empty(),
                    "{}",
                    String::from_utf8_lossy(&decode.stderr)
                );
            }
            if format == Format::Original {
                let head = std::fs::read(&path).expect("read");
                assert!(
                    media::h264::is_keyframe(&head[..head.len().min(1 << 20)]),
                    "starts with a keyframe"
                );
            }
        }
        drop(playing);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .expect("dir")
            .map(|e| e.expect("e").file_name())
            .collect();
        assert_eq!(left.len(), 2, "no .part files: {left:?}");
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
