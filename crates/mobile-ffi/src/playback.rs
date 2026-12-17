//! Playback for the app (recording-playback spec) over the shared
//! `viewer_core::playback::PlaybackSession`: one recording at a time, over
//! the session's one kept-alive replay sign-in, with the desktop's controls
//! and messages. On Android the pictures go straight into a `Surface`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use media::PlayerState;
use viewer_core::playback::PlaybackSession;

use crate::core::lock;
use crate::{Core, CoreError};

const TICK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PlaybackState {
    Opening,
    Playing,
    Paused,
    Ended,
    /// Closed, or stopped by the user.
    Stopped,
    /// `message` is the desktop's; `retry` says whether Retry is offered.
    Failed {
        message: String,
        retry: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlaybackUpdate {
    pub state: PlaybackState,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// Why seeking is not possible right now; `None` when it is.
    pub seek_unavailable: Option<String>,
}

/// Called on a background thread whenever the update changes.
#[uniffi::export(with_foreign)]
pub trait PlaybackListener: Send + Sync {
    fn on_update(&self, update: PlaybackUpdate);
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

pub(crate) struct Shared {
    session: Mutex<PlaybackSession>,
    listener: Arc<dyn PlaybackListener>,
    seek_capability: bool,
    last: Mutex<Option<PlaybackUpdate>>,
    /// Where to go once the recording has opened, and whether to pause there.
    pending: Mutex<Option<(Duration, bool)>>,
    closed: AtomicBool,
    #[cfg(target_os = "android")]
    surface: media::SurfaceHandle,
}

impl Shared {
    fn update(&self) -> PlaybackUpdate {
        let mut s = lock(&self.session);
        let _ = s.update();
        if s.is_playing() {
            if let Some((at, paused)) = lock(&self.pending).take() {
                if !at.is_zero() {
                    s.seek(at);
                }
                if paused {
                    s.pause();
                }
            }
        }
        let controls = s.controls(self.seek_capability);
        let state = if self.closed.load(Ordering::SeqCst) {
            PlaybackState::Stopped
        } else if let Some(message) = s.error() {
            PlaybackState::Failed {
                message,
                retry: controls.retry,
            }
        } else if s.is_opening() {
            PlaybackState::Opening
        } else {
            match s.player_state() {
                Some(PlayerState::Paused) => PlaybackState::Paused,
                Some(PlayerState::Ended) => PlaybackState::Ended,
                Some(_) => PlaybackState::Playing,
                None => PlaybackState::Stopped,
            }
        };
        PlaybackUpdate {
            state,
            position_ms: millis(s.position().unwrap_or(s.resume_at())),
            duration_ms: millis(s.duration()),
            seek_unavailable: controls.seek.err(),
        }
    }

    /// Report the state if it changed.
    fn report(&self) {
        let u = self.update();
        let mut last = lock(&self.last);
        if last.as_ref() != Some(&u) {
            *last = Some(u.clone());
            drop(last);
            self.listener.on_update(u);
        }
    }

    fn ticker(shared: Weak<Shared>) {
        let spawned = std::thread::Builder::new()
            .name("playback".into())
            .spawn(move || loop {
                std::thread::sleep(TICK);
                let Some(s) = shared.upgrade() else {
                    return;
                };
                s.report();
                if s.closed.load(Ordering::SeqCst) {
                    return;
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("could not start playback updates: {e}");
        }
    }

    pub(crate) fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            lock(&self.session).close();
            self.report();
        }
    }
}

/// The open recording. Close it when leaving the player; dropping it, or
/// opening another recording, closes it too.
#[derive(uniffi::Object)]
pub struct Playback {
    shared: Arc<Shared>,
}

#[uniffi::export]
impl Playback {
    /// Play: continue when paused, from the start when ended, or reopen
    /// after a stop.
    pub fn play(&self) {
        lock(&self.shared.session).resume();
        self.shared.report();
    }

    pub fn pause(&self) {
        lock(&self.shared.session).pause();
        self.shared.report();
    }

    pub fn seek(&self, position_ms: u64) {
        lock(&self.shared.session).seek(Duration::from_millis(position_ms));
        self.shared.report();
    }

    /// Reopen after a failure, from where it stopped.
    pub fn retry(&self) {
        lock(&self.shared.session).retry();
        self.shared.report();
    }

    pub fn position_ms(&self) -> Option<u64> {
        lock(&self.shared.session).position().map(millis)
    }

    /// Show the pictures in a window from `NativeSurface.acquire(surface)`;
    /// this takes over that reference.
    pub fn attach_surface(&self, window: u64) -> Result<(), CoreError> {
        #[cfg(target_os = "android")]
        {
            let ptr =
                std::ptr::NonNull::new(window as *mut ndk_sys::ANativeWindow).ok_or_else(|| {
                    CoreError::Internal {
                        message: "no surface".into(),
                    }
                })?;
            // SAFETY: a reference from `ANativeWindow_fromSurface` that the
            // caller hands over (see `surface::acquire`).
            let window = unsafe { ndk::native_window::NativeWindow::from_ptr(ptr) };
            self.shared
                .surface
                .set_surface(window)
                .map_err(|e| CoreError::Internal {
                    message: e.to_string(),
                })
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = window;
            Err(CoreError::Unsupported {
                what: "surfaces on this platform".into(),
            })
        }
    }

    /// The surface is going away (e.g. rotation); playback continues.
    pub fn detach_surface(&self) {
        #[cfg(target_os = "android")]
        if let Err(e) = self.shared.surface.detach() {
            tracing::warn!("playback surface: {e}");
        }
    }

    /// Close the recording's replay session.
    pub fn close(&self) {
        self.shared.close();
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.shared.close();
    }
}

#[uniffi::export]
impl Core {
    /// Play a recording from the last search, from `start_ms`, paused there
    /// if `paused` (as when returning to the app). Any other playback is
    /// closed first: the recorder replays on one sign-in at a time.
    pub fn open_playback(
        &self,
        recording_id: String,
        start_ms: u64,
        paused: bool,
        listener: Arc<dyn PlaybackListener>,
    ) -> Result<Arc<Playback>, CoreError> {
        let inner = self.inner();
        let session = lock(&inner.session)
            .clone()
            .ok_or(CoreError::NotConnected)?;
        let recording = lock(&inner.recordings)
            .get(&recording_id)
            .cloned()
            .ok_or(CoreError::RecordingUnavailable)?;
        if let Some(old) = lock(&inner.playback).take().and_then(|w| w.upgrade()) {
            old.close();
        }
        let mut player = PlaybackSession::new(session.opener.clone(), Arc::new(|| {}));
        #[cfg(target_os = "android")]
        let surface = media::SurfaceHandle::detached();
        #[cfg(target_os = "android")]
        {
            use media::{FallbackDecoder, MediaCodecDecoder, Pacing, Player, PlayerOptions};
            let surface = surface.clone();
            player = player.with_player(Arc::new(move |src, wake| {
                let hardware = MediaCodecDecoder::new(surface.clone());
                Player::open_with_sink(
                    src,
                    Box::new(FallbackDecoder::new(Box::new(hardware), "playback")),
                    PlayerOptions {
                        pacing: Pacing::Realtime,
                        on_frame: Some(wake),
                    },
                    Arc::new(surface.clone()),
                )
            }));
        }
        player.open(recording);
        let shared = Arc::new(Shared {
            session: Mutex::new(player),
            listener,
            seek_capability: session.capabilities.seek,
            last: Mutex::new(None),
            pending: Mutex::new(Some((Duration::from_millis(start_ms), paused))),
            closed: AtomicBool::new(false),
            #[cfg(target_os = "android")]
            surface,
        });
        *lock(&inner.playback) = Some(Arc::downgrade(&shared));
        Shared::ticker(Arc::downgrade(&shared));
        shared.report();
        Ok(Arc::new(Playback { shared }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use test_support::Faults;
    use viewer_core::playback::open_sessions;

    use super::*;
    use crate::core::tests::TempDir;
    use crate::search::tests::{core_with_recordings, Results};
    use crate::{DateRange, SearchFilters};

    #[derive(Default)]
    struct Updates(Mutex<Vec<PlaybackUpdate>>);
    impl PlaybackListener for Updates {
        fn on_update(&self, update: PlaybackUpdate) {
            lock(&self.0).push(update);
        }
    }
    impl Updates {
        fn last(&self) -> Option<PlaybackUpdate> {
            lock(&self.0).last().cloned()
        }
        fn wait(&self, what: &str, f: impl Fn(&PlaybackUpdate) -> bool) -> PlaybackUpdate {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(u) = self.last().filter(|u| f(u)) {
                    return u;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {what}: {:?}",
                    self.last()
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    fn recording_ids(core: &Arc<Core>) -> Vec<String> {
        let results = Arc::new(Results::default());
        let _s = core
            .search(
                SearchFilters {
                    cameras: vec![1, 2],
                    range: DateRange::Last7Days,
                    kind: None,
                },
                results.clone(),
            )
            .expect("search");
        results.wait();
        let ids = lock(&results.rows).iter().map(|r| r.id.clone()).collect();
        ids
    }

    // One test: the replay session count is global.
    #[test]
    fn plays_seeks_restores_paused_and_keeps_one_session() {
        let _serial = lock(&crate::core::tests::REPLAYS);
        let dir = TempDir::new("playback");
        let core = core_with_recordings(&dir, 3, Faults::default);
        let ids = recording_ids(&core);
        assert!(matches!(
            core.open_playback("nope".into(), 0, false, Arc::new(Updates::default())),
            Err(CoreError::RecordingUnavailable)
        ));

        // Plays from the start; seeking moves the position.
        let first = Arc::new(Updates::default());
        let a = core
            .open_playback(ids[0].clone(), 0, false, first.clone())
            .expect("open");
        let u = first.wait("playing", |u| u.state == PlaybackState::Playing);
        assert_eq!(u.duration_ms, 50_000);
        assert_eq!(u.seek_unavailable, None);
        a.seek(30_000);
        first.wait("position after the seek", |u| u.position_ms >= 30_000);
        a.pause();
        let paused = first.wait("paused", |u| u.state == PlaybackState::Paused);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            first.last().map(|u| u.position_ms),
            Some(paused.position_ms)
        );
        assert_eq!(open_sessions(), 1);

        // A second recording closes the first: one replay session at a time.
        let second = Arc::new(Updates::default());
        let b = core
            .open_playback(ids[1].clone(), 20_000, true, second.clone())
            .expect("open second");
        first.wait("first stopped", |u| u.state == PlaybackState::Stopped);
        let restored = second.wait("restored paused", |u| {
            u.state == PlaybackState::Paused && u.position_ms >= 20_000
        });
        assert!(restored.position_ms < 25_000, "{restored:?}");
        let deadline = Instant::now() + Duration::from_secs(5);
        while open_sessions() != 1 {
            assert!(Instant::now() < deadline, "sessions: {}", open_sessions());
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(a);

        // Closing (or dropping) leaves no replay session open.
        b.close();
        second.wait("stopped", |u| u.state == PlaybackState::Stopped);
        let deadline = Instant::now() + Duration::from_secs(5);
        while open_sessions() != 0 {
            assert!(Instant::now() < deadline, "sessions: {}", open_sessions());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
