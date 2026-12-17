//! Live tiles for the app (design decision 3). Each [`LiveTile`] handle asks
//! the core's shared [`LiveDriver`] for one camera, in the grid or enlarged;
//! the driver opens exactly those streams (staggered, bounded, main stream
//! for an enlarged camera when verified) and a ticker reports each tile's
//! honest state to its listener. Closing or dropping the last handle closes
//! every stream.
//!
//! On Android each camera's pictures go straight into the app's `Surface`:
//! hardware decoding with a per-stream software fallback (`media`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use recorder_core::live::TileState;
use recorder_core::{ChannelId, StreamQuality};
use viewer_core::live::{badge, LiveDriver, StreamEnv};

use crate::core::lock;
use crate::{Core, CoreError};

/// How often tiles are advanced and their state reported.
const TICK: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TileStatus {
    Stopped,
    Connecting,
    /// Fresh pictures are arriving.
    Live,
    /// No new picture for a while: never shown as live.
    Stale,
    Reconnecting {
        attempt: u32,
    },
    Offline,
    Failed {
        error: CoreError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TileUpdate {
    pub status: TileStatus,
    /// The badge text, as on the desktop.
    pub text: String,
    /// Only a tile receiving fresh pictures is LIVE.
    pub live: bool,
    /// The last picture may stay on screen, dimmed.
    pub show_last_picture: bool,
    pub main_stream: bool,
}

fn update_for(state: &TileState, quality: StreamQuality) -> TileUpdate {
    let b = badge(state);
    TileUpdate {
        status: match state {
            TileState::Idle => TileStatus::Stopped,
            TileState::Connecting { .. } => TileStatus::Connecting,
            TileState::Live { .. } => TileStatus::Live,
            TileState::Stale { .. } => TileStatus::Stale,
            TileState::Reconnecting { attempt, .. } => {
                TileStatus::Reconnecting { attempt: *attempt }
            }
            TileState::Offline { .. } => TileStatus::Offline,
            TileState::Error(e) => TileStatus::Failed {
                error: e.clone().into(),
            },
        },
        text: b.text,
        live: b.live,
        show_last_picture: b.show_last_picture,
        main_stream: quality == StreamQuality::Main,
    }
}

/// Receives a tile's state whenever it changes, on a background thread.
#[uniffi::export(with_foreign)]
pub trait LiveTileListener: Send + Sync {
    fn on_update(&self, update: TileUpdate);
}

struct Entry {
    id: u64,
    channel: ChannelId,
    enlarged: bool,
    listener: Arc<dyn LiveTileListener>,
    last: Option<TileUpdate>,
    /// The handle's surface and when it was attached (newest is shown).
    #[cfg(target_os = "android")]
    window: Option<(u64, ndk::native_window::NativeWindow)>,
}

struct State {
    driver: LiveDriver,
    entries: Vec<Entry>,
}

impl State {
    /// Show what the open handles ask for: grid tiles, or the newest
    /// enlarged camera alone.
    fn apply(&mut self) {
        let mut visible: Vec<ChannelId> = Vec::new();
        for e in self.entries.iter().filter(|e| !e.enlarged) {
            if !visible.contains(&e.channel) {
                visible.push(e.channel);
            }
        }
        let enlarged = self.entries.iter().rev().find(|e| e.enlarged);
        self.driver.enlarge(enlarged.map(|e| e.channel));
        self.driver.set_visible(visible);
    }

    fn tick(&mut self, now: Instant) -> Vec<(Arc<dyn LiveTileListener>, TileUpdate)> {
        self.driver.sync(now);
        let _ = self.driver.update(now);
        let mut changed = Vec::new();
        for e in &mut self.entries {
            let Some(tile) = self.driver.tile(e.channel) else {
                continue;
            };
            let u = update_for(tile.state(), tile.quality);
            if e.last.as_ref() != Some(&u) {
                e.last = Some(u.clone());
                changed.push((e.listener.clone(), u));
            }
        }
        changed
    }
}

/// The core's live view: the driver while any tile is open.
#[derive(Default)]
pub(crate) struct Live {
    state: Mutex<Option<State>>,
    next_id: AtomicU64,
    /// Each camera's output surface (Android).
    #[cfg(target_os = "android")]
    surfaces: Mutex<HashMap<ChannelId, media::SurfaceHandle>>,
    #[cfg(not(target_os = "android"))]
    #[allow(dead_code)]
    surfaces: Mutex<HashMap<ChannelId, ()>>,
}

impl Live {
    /// Close every stream, e.g. when the core goes away.
    pub(crate) fn shutdown(&self) {
        let old = lock(&self.state).take();
        drop(old);
    }

    fn ticker(live: Weak<Live>) {
        let spawned = std::thread::Builder::new()
            .name("live-tiles".into())
            .spawn(move || loop {
                std::thread::sleep(TICK);
                let Some(live) = live.upgrade() else {
                    return;
                };
                let changed = match lock(&live.state).as_mut() {
                    Some(state) => state.tick(Instant::now()),
                    None => return,
                };
                for (listener, update) in changed {
                    listener.on_update(update);
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("could not start the live view: {e}");
        }
    }

    /// Plays a camera's stream into its surface (Android).
    #[cfg(target_os = "android")]
    fn surface_player(live: Weak<Live>) -> viewer_core::live::PlayerFactory {
        use media::{FallbackDecoder, MediaCodecDecoder, Pacing, Player, PlayerOptions};
        Arc::new(move |channel, src, wake| {
            let surface = match live.upgrade() {
                Some(l) => lock(&l.surfaces)
                    .entry(channel)
                    .or_insert_with(media::SurfaceHandle::detached)
                    .clone(),
                None => media::SurfaceHandle::detached(),
            };
            let hardware = MediaCodecDecoder::new(surface.clone());
            let decoder = FallbackDecoder::new(Box::new(hardware), format!("{channel} live"));
            Player::open_with_sink(
                src,
                Box::new(decoder),
                PlayerOptions {
                    pacing: Pacing::Live,
                    on_frame: Some(wake),
                },
                Arc::new(surface),
            )
        })
    }

    /// Show the newest attached window of `channel`, or none.
    #[cfg(target_os = "android")]
    fn show_surface(&self, state: &State, channel: ChannelId) -> Result<(), CoreError> {
        let newest = state
            .entries
            .iter()
            .filter(|e| e.channel == channel)
            .filter_map(|e| e.window.as_ref())
            .max_by_key(|(seq, _)| *seq)
            .map(|(_, w)| w.clone());
        let surface = lock(&self.surfaces)
            .entry(channel)
            .or_insert_with(media::SurfaceHandle::detached)
            .clone();
        let result = match newest {
            Some(w) => surface.set_surface(w),
            None => surface.detach(),
        };
        result.map_err(|e| CoreError::Internal {
            message: e.to_string(),
        })
    }

    fn close(&self, id: u64) {
        let mut guard = lock(&self.state);
        let Some(state) = guard.as_mut() else {
            return;
        };
        let Some(i) = state.entries.iter().position(|e| e.id == id) else {
            return;
        };
        let _entry = state.entries.remove(i);
        #[cfg(target_os = "android")]
        if let Err(e) = self.show_surface(state, _entry.channel) {
            tracing::warn!("{}: {e}", _entry.channel);
        }
        if state.entries.is_empty() {
            // Dropping the driver closes every stream.
            *guard = None;
            #[cfg(target_os = "android")]
            lock(&self.surfaces).clear();
        } else {
            state.apply();
        }
    }
}

/// One camera on screen, in the grid or enlarged. Close it when the tile
/// leaves the screen; dropping it closes it too.
#[derive(uniffi::Object)]
pub struct LiveTile {
    id: u64,
    channel: ChannelId,
    live: Arc<Live>,
    closed: AtomicBool,
}

#[uniffi::export]
impl LiveTile {
    pub fn channel(&self) -> u8 {
        self.channel.get()
    }

    /// Show the pictures in a window from `NativeSurface.acquire(surface)`;
    /// this takes over that reference.
    pub fn attach_surface(&self, window: u64) -> Result<(), CoreError> {
        #[cfg(target_os = "android")]
        {
            use std::ptr::NonNull;
            let ptr = NonNull::new(window as *mut ndk_sys::ANativeWindow).ok_or_else(|| {
                CoreError::Internal {
                    message: "no surface".into(),
                }
            })?;
            // SAFETY: `window` is a reference from `ANativeWindow_fromSurface`
            // that the caller hands over (see `surface::acquire`).
            let window = unsafe { ndk::native_window::NativeWindow::from_ptr(ptr) };
            let mut guard = lock(&self.live.state);
            let Some(state) = guard.as_mut() else {
                return Err(CoreError::Cancelled);
            };
            let seq = self.live.next_id.fetch_add(1, Ordering::SeqCst);
            if let Some(e) = state.entries.iter_mut().find(|e| e.id == self.id) {
                e.window = Some((seq, window));
            }
            self.live.show_surface(state, self.channel)
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = window;
            Err(CoreError::Unsupported {
                what: "surfaces on this platform".into(),
            })
        }
    }

    /// The surface is going away (e.g. rotation); the stream keeps running.
    pub fn detach_surface(&self) {
        #[cfg(target_os = "android")]
        {
            let mut guard = lock(&self.live.state);
            if let Some(state) = guard.as_mut() {
                if let Some(e) = state.entries.iter_mut().find(|e| e.id == self.id) {
                    e.window = None;
                }
                if let Err(e) = self.live.show_surface(state, self.channel) {
                    tracing::warn!("{}: {e}", self.channel);
                }
            }
        }
    }

    /// Stop showing this camera; its stream closes unless another tile
    /// shows it.
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.live.close(self.id);
        }
    }
}

impl Drop for LiveTile {
    fn drop(&mut self) {
        self.close();
    }
}

#[uniffi::export]
impl Core {
    /// Show `channel` (1 to 8) in the grid, or `enlarged` on its own (main
    /// stream when verified). `listener` hears the tile's state.
    pub fn open_live(
        &self,
        channel: u8,
        enlarged: bool,
        listener: Arc<dyn LiveTileListener>,
    ) -> Result<Arc<LiveTile>, CoreError> {
        let channel = ChannelId::new(channel).ok_or_else(|| CoreError::Unsupported {
            what: format!("channel {channel}"),
        })?;
        let inner = self.inner();
        let session = lock(&inner.session)
            .clone()
            .ok_or(CoreError::NotConnected)?;
        if !session.capabilities.live {
            return Err(CoreError::Unsupported {
                what: "live viewing".into(),
            });
        }
        let live = inner.live.clone();
        let id = live.next_id.fetch_add(1, Ordering::SeqCst);
        let mut guard = lock(&live.state);
        let start_ticker = guard.is_none();
        let state = guard.get_or_insert_with(|| {
            let cameras = ChannelId::all()
                .map(|id| {
                    let device = session.channels.iter().find(|c| c.id == id);
                    (id, session.profile.display_name(id, device))
                })
                .collect();
            let env = StreamEnv {
                open: inner.backend.stream_opener(&session),
                // The ticker polls; nothing to wake.
                wake: Arc::new(|| {}),
                #[cfg(target_os = "android")]
                player: Some(Live::surface_player(Arc::downgrade(&live))),
                #[cfg(not(target_os = "android"))]
                player: None,
            };
            State {
                driver: LiveDriver::new(
                    cameras,
                    session.capabilities.verified_live_streams.clone(),
                    env,
                ),
                entries: Vec::new(),
            }
        });
        state.entries.push(Entry {
            id,
            channel,
            enlarged,
            listener,
            last: None,
            #[cfg(target_os = "android")]
            window: None,
        });
        state.apply();
        drop(guard);
        if start_ticker {
            Live::ticker(Arc::downgrade(&live));
        }
        Ok(Arc::new(LiveTile {
            id,
            channel,
            live,
            closed: AtomicBool::new(false),
        }))
    }
}

#[cfg(test)]
mod tests {
    use media::{MediaError, Next, Source};
    use test_support::Faults;
    use viewer_core::live::open_streams;

    use super::*;
    use crate::connection::tests::{mock_core_with, wait};
    use crate::core::tests::TempDir;

    #[derive(Default)]
    struct Seen(Mutex<Vec<TileUpdate>>);
    impl LiveTileListener for Seen {
        fn on_update(&self, update: TileUpdate) {
            lock(&self.0).push(update);
        }
    }
    impl Seen {
        fn statuses(&self) -> Vec<TileStatus> {
            lock(&self.0).iter().map(|u| u.status.clone()).collect()
        }
        fn last(&self) -> Option<TileUpdate> {
            lock(&self.0).last().cloned()
        }
    }

    /// A demo camera that stops sending after `n` pictures.
    struct Stops(Box<dyn Source>, usize);
    impl Source for Stops {
        fn next(&mut self, timeout: Duration) -> Result<Next, MediaError> {
            if self.1 == 0 {
                std::thread::sleep(timeout.min(Duration::from_millis(50)));
                return Ok(Next::Pending);
            }
            let n = self.0.next(timeout)?;
            if matches!(n, Next::Unit(_)) {
                self.1 -= 1;
            }
            Ok(n)
        }
    }

    fn wait_until(what: &str, secs: u64, f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    // One test: the open-stream count is global.
    #[test]
    fn tiles_report_honest_states_switch_on_enlarge_and_never_leak() {
        let dir = TempDir::new("live");
        let core = mock_core_with(
            &dir,
            Faults::default,
            Arc::new(|ch, q| {
                let src = viewer_core::demo::live_source(ch, q)?;
                Ok(Box::new(Stops(
                    src,
                    if ch.get() == 1 { 12 } else { usize::MAX },
                )))
            }),
        );
        let seen = Arc::new(Seen::default());
        assert!(matches!(
            core.open_live(1, false, seen.clone()),
            Err(CoreError::NotConnected)
        ));
        wait(core.clone().connect(Some("live-test-password".into()))).expect("connect");

        // Connecting, then LIVE, then stale once CH1 stops sending.
        let tile = core.open_live(1, false, seen.clone()).expect("open");
        wait_until("stale", 15, || seen.statuses().contains(&TileStatus::Stale));
        let s = seen.statuses();
        let at = |x: &TileStatus| s.iter().position(|y| y == x).expect("status seen");
        assert!(at(&TileStatus::Connecting) < at(&TileStatus::Live));
        assert!(at(&TileStatus::Live) < at(&TileStatus::Stale));
        assert!(lock(&seen.0)
            .iter()
            .filter(|u| u.live)
            .all(|u| u.status == TileStatus::Live));
        assert!(!seen.last().expect("update").live, "stale is never LIVE");
        tile.close();
        wait_until("CH1 closed", 5, || open_streams() == 0);

        // Grid of two on sub streams; enlarging CH2 leaves only its main stream.
        let (a, b, big) = (
            Arc::new(Seen::default()),
            Arc::new(Seen::default()),
            Arc::new(Seen::default()),
        );
        let t2 = core.open_live(2, false, a.clone()).expect("CH2");
        let t3 = core.open_live(3, false, b.clone()).expect("CH3");
        wait_until("two live tiles", 10, || {
            a.last().is_some_and(|u| u.live) && b.last().is_some_and(|u| u.live)
        });
        assert_eq!(open_streams(), 2);
        assert!(!a.last().expect("update").main_stream);
        let enlarged = core.open_live(2, true, big.clone()).expect("enlarge");
        wait_until("CH2 alone on the main stream", 10, || {
            big.last().is_some_and(|u| u.live && u.main_stream) && open_streams() == 1
        });
        assert_eq!(b.last().map(|u| u.status), Some(TileStatus::Stopped));
        drop(enlarged); // back, as with the system back action
        wait_until("the grid again", 10, || {
            open_streams() == 2 && b.last().is_some_and(|u| u.live)
        });

        // Dropping the handles closes everything.
        drop((t2, t3));
        wait_until("no streams", 5, || open_streams() == 0);
    }
}
