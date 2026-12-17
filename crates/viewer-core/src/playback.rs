//! Playback of one recording at a time (spec "Recording playback"), without
//! any user interface: opening replays over one shared sign-in, the playback
//! state machine, and downloads that run alongside playback.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use media::{
    FrameNotify, MediaError, Next, OpenH264Decoder, Pacing, Picture, Player, PlayerOptions,
    PlayerState, Source,
};
use recorder_core::backend::RecorderBackend;
use recorder_core::connection::failure_message;
use recorder_core::{BackendError, ConnectionConfig, Credentials, Recording};
use swann::backend::{SwannBackend, SwannSession};

use crate::download::{self, Control, DownloadError, Format};
use crate::Wake;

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

/// Plays an opened recording (paced in real time); `FrameNotify` is called
/// after each picture.
pub type PlayerFactory =
    Arc<dyn Fn(Box<dyn Source>, FrameNotify) -> Result<Player, MediaError> + Send + Sync>;

/// Opens DVR replays off the UI thread over one shared sign-in: the
/// recorder refuses a replay on a second sign-in while another replays
/// (ack 322), so playback never signs in twice. The sign-in is kept alive by
/// the backend's heartbeat and re-established once if a replay is refused.
pub fn replay_opener(config: ConnectionConfig, creds: Credentials, wake: Wake) -> Opener {
    let backend = Arc::new(SwannBackend::new());
    let shared: Arc<tokio::sync::Mutex<Option<Arc<SwannSession>>>> = Arc::default();
    Arc::new(move |rec, tx| {
        let (config, creds, wake) = (config.clone(), creds.clone(), wake.clone());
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
                wake();
            });
        if let Err(e) = spawned {
            tracing::warn!("could not start opening a recording: {e}");
        }
    })
}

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

/// One recording's playback: at most one replay session open at a time.
pub struct PlaybackSession {
    opener: Opener,
    wake: Wake,
    /// `None`: OpenH264 into the player's picture slot ([`Self::update`]).
    player: Option<PlayerFactory>,
    recording: Option<Recording>,
    state: State,
    generation: u64,
    /// Where to resume after a failure (retry).
    resume_at: Duration,
}

impl PlaybackSession {
    /// `wake` is called when an opened recording arrives and after each
    /// new picture.
    pub fn new(opener: Opener, wake: Wake) -> Self {
        Self {
            opener,
            wake,
            player: None,
            recording: None,
            state: State::Idle,
            generation: 0,
            resume_at: Duration::ZERO,
        }
    }

    /// Play through `player` instead, e.g. into a surface.
    pub fn with_player(mut self, player: PlayerFactory) -> Self {
        self.player = Some(player);
        self
    }

    pub fn opener(&self) -> &Opener {
        &self.opener
    }

    pub fn recording(&self) -> Option<&Recording> {
        self.recording.as_ref()
    }

    pub fn is_active(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    pub fn is_opening(&self) -> bool {
        matches!(self.state, State::Opening(..))
    }

    pub fn is_playing(&self) -> bool {
        matches!(self.state, State::Playing { .. })
    }

    /// Play `rec` from its start. Any earlier session is closed first.
    pub fn open(&mut self, rec: Recording) {
        self.close();
        self.recording = Some(rec);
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
        tracing::debug!(
            "playback closed; {} replay session(s) open",
            open_sessions()
        );
    }

    /// Close and forget the position, so Play starts from the beginning.
    pub fn stop(&mut self) {
        self.close();
        self.resume_at = Duration::ZERO;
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

    /// The position playback resumes from (retry, or Play after a stop).
    pub fn resume_at(&self) -> Duration {
        self.resume_at
    }

    /// Advance: receive an opened source, notice failures, and return the
    /// newest picture if there is one.
    pub fn update(&mut self) -> Option<Picture> {
        if let State::Opening(gen, rx) = &self.state {
            let gen = *gen;
            match rx.try_recv() {
                Ok(_) if gen != self.generation => {} // superseded: dropped here
                Ok(Ok(opened)) => self.play(opened),
                Ok(Err(e)) => self.state = State::Failed(e),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.state = State::Failed(BackendError::Protocol("opening stopped".into()))
                }
            }
        }
        let mut picture = None;
        if let State::Playing { player, .. } = &self.state {
            picture = player.take_picture();
            if let Some(pos) = player.position() {
                self.resume_at = pos;
            }
            if let PlayerState::Failed(e) = player.state() {
                let err: BackendError = e.into();
                self.close();
                self.state = State::Failed(err);
            }
        }
        picture
    }

    fn play(&mut self, opened: Opened) {
        let source: Box<dyn Source> = Box::new(opened.source);
        let player = match &self.player {
            Some(play) => play(source, self.wake.clone()),
            None => OpenH264Decoder::new().and_then(|decoder| {
                Player::open(
                    source,
                    Box::new(decoder),
                    PlayerOptions {
                        pacing: Pacing::Realtime,
                        on_frame: Some(self.wake.clone()),
                    },
                )
            }),
        };
        match player {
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
        match self.player_state() {
            Some(PlayerState::Paused | PlayerState::Ended) | None => self.resume(),
            Some(_) => self.pause(),
        }
    }

    /// Play: continue when paused, from the start when ended, or open the
    /// selected recording again when stopped.
    pub fn resume(&mut self) {
        match &self.state {
            State::Playing { player, .. } => match player.state() {
                PlayerState::Paused => player.play(),
                PlayerState::Ended => {
                    let _ = player.seek(Duration::ZERO);
                    player.play();
                }
                _ => {}
            },
            State::Idle if self.recording.is_some() => self.start(),
            _ => {}
        }
    }

    pub fn pause(&mut self) {
        if let State::Playing { player, .. } = &self.state {
            player.pause();
        }
    }

    /// The player's state while a recording is open.
    pub fn player_state(&self) -> Option<PlayerState> {
        match &self.state {
            State::Playing { player, .. } => Some(player.state()),
            _ => None,
        }
    }

    pub fn seek(&mut self, to: Duration) {
        if let State::Playing { player, .. } = &self.state {
            let _ = player.seek(to);
            self.resume_at = to;
        }
    }

    /// The selected recording's length, or zero if unknown.
    pub fn duration(&self) -> Duration {
        self.recording.as_ref().map(length).unwrap_or_default()
    }
}

/// A recording's length from its duration or its end.
pub fn length(r: &Recording) -> Duration {
    r.duration
        .or_else(|| r.end.and_then(|e| (e - r.start).to_std().ok()))
        .unwrap_or_default()
}

/// A download running on its own thread. It opens its own replay through
/// the opener, so with [`replay_opener`] it shares playback's sign-in and
/// playback can continue meanwhile.
pub struct DownloadJob {
    ctl: Control,
    result: Receiver<Result<PathBuf, DownloadError>>,
}

impl DownloadJob {
    /// Download `rec` into `dest` (see [`download::to_file`]).
    pub fn start(
        opener: Opener,
        rec: Recording,
        dest: PathBuf,
        format: Format,
    ) -> Result<Self, String> {
        let duration = length(&rec);
        let ctl = Control::default();
        let (tx, rx) = mpsc::channel();
        let thread_ctl = ctl.clone();
        std::thread::Builder::new()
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
            })
            .map_err(|e| format!("could not start the download: {e}"))?;
        Ok(Self { ctl, result: rx })
    }

    /// Progress in thousandths.
    pub fn permille(&self) -> u32 {
        self.ctl.permille.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.ctl.cancel.store(true, Ordering::Relaxed);
    }

    /// The outcome once finished, as the user sees it: the saved file or
    /// a message saying why nothing was kept.
    pub fn poll(&self) -> Option<Result<PathBuf, String>> {
        let outcome = match self.result.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(DownloadError::Failed("the download stopped".into()))
            }
        };
        Some(match outcome {
            Ok(path) => Ok(path),
            Err(DownloadError::Cancelled) => Err("Download cancelled; no file was kept.".into()),
            Err(e) => Err(format!("Download failed: {e}. No partial file was kept.")),
        })
    }

    /// Cancel and give the download a moment to remove its partial file.
    pub fn cancel_and_wait(self) {
        self.cancel();
        let _ = self.result.recv_timeout(Duration::from_secs(3));
    }
}

pub fn clock_text(d: Duration) -> String {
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

    fn session(opener: Opener) -> PlaybackSession {
        PlaybackSession::new(opener, Arc::new(|| {}))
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

    fn pump(v: &mut PlaybackSession, until: impl Fn(&PlaybackSession) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !until(v) {
            assert!(Instant::now() < deadline, "timed out");
            v.update();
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

    fn playing(v: &PlaybackSession) -> bool {
        v.is_playing()
    }

    // One test: the session count is global.
    #[test]
    fn playback_states_controls_and_single_session() {
        // Controls per state, with reasons for anything disabled.
        let mut v = session(opener(Duration::from_millis(30), None));
        assert_eq!(v.controls(true).play_pause, None, "nothing selected");
        v.open(rec(1));
        assert_eq!(v.controls(true).seek, Err("Opening…".into()));
        pump(&mut v, playing);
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
        pump(&mut v, |v| v.controls(true).play_pause == Some("Play"));
        v.close();
        assert_eq!(
            v.controls(true).play_pause,
            Some("Play"),
            "stopped: play again"
        );
        wait_sessions(0);

        // Rapid switching: superseded opens and sessions are all closed.
        for n in 0..30 {
            v.open(rec(n % 50));
            v.update();
            if n % 7 == 0 {
                pump(&mut v, playing);
            }
        }
        pump(&mut v, playing);
        assert_eq!(v.recording().map(|r| r.id.0.clone()), Some("r29".into()));
        std::thread::sleep(Duration::from_millis(100)); // stale opens arrive
        v.update();
        wait_sessions(1);
        v.close();
        wait_sessions(0);

        // Overwritten footage: a specific message, no retry, list untouched.
        let mut gone = session(opener(
            Duration::ZERO,
            Some(BackendError::RecordingUnavailable),
        ));
        gone.open(rec(2));
        pump(&mut gone, |v| v.error().is_some());
        assert!(gone
            .error()
            .expect("msg")
            .contains("no longer on the recorder"));
        assert!(!gone.controls(true).retry);

        // Network loss: offered retry, which plays again.
        let mut lost = session(opener(
            Duration::ZERO,
            Some(BackendError::Unreachable("reset".into())),
        ));
        lost.open(rec(3));
        pump(&mut lost, |v| v.error().is_some());
        assert!(lost.controls(true).retry);
        assert!(lost.error().expect("msg").contains("Retry"));
        lost.retry();
        pump(&mut lost, playing);
        lost.close();
        wait_sessions(0);
    }
}
