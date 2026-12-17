//! One live tile: the pure [`TileMachine`] driving an RTSP [`Player`].

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
#[cfg(not(feature = "demo"))]
use media::rtsp::{RtspOptions, RtspSource};
use media::{OpenH264Decoder, Pacing, Player, PlayerOptions, PlayerState, Source};
use recorder_core::connection::failure_message;
use recorder_core::live::{TileAction, TileMachine, TilePolicy, TileState};
use recorder_core::{ChannelId, ConnectionConfig, Credentials, StreamQuality};

/// Players open across all tiles, counted until their stop has finished
/// (leak checks: superseded and hidden sessions must reach zero).
static OPEN_STREAMS: AtomicUsize = AtomicUsize::new(0);

pub fn open_streams() -> usize {
    OPEN_STREAMS.load(Ordering::SeqCst)
}

/// What a tile needs to open its stream.
#[derive(Clone)]
#[cfg_attr(feature = "demo", allow(dead_code))]
pub struct StreamEnv {
    pub config: ConnectionConfig,
    pub creds: Credentials,
    pub repaint: egui::Context,
}

/// The tile's state as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub text: String,
    /// Only a tile receiving fresh frames is LIVE (spec "Honest per-camera state").
    pub live: bool,
    /// The last picture may be shown, dimmed, under this badge.
    pub show_last_picture: bool,
}

pub fn badge(state: &TileState) -> Badge {
    let (text, live, show_last_picture) = match state {
        TileState::Idle => ("Stopped".to_string(), false, false),
        TileState::Connecting { .. } => ("Connecting…".into(), false, false),
        TileState::Live { .. } => ("LIVE".into(), true, true),
        TileState::Stale { .. } => ("No new video".into(), false, true),
        TileState::Reconnecting { attempt, .. } => {
            (format!("Reconnecting (attempt {attempt})…"), false, false)
        }
        TileState::Offline { .. } => ("Offline, retrying".into(), false, false),
        TileState::Error(e) => (failure_message(e), false, false),
    };
    Badge {
        text,
        live,
        show_last_picture,
    }
}

pub struct LiveTile {
    pub channel: ChannelId,
    pub name: String,
    pub quality: StreamQuality,
    machine: TileMachine,
    player: Option<Player>,
    texture: Option<egui::TextureHandle>,
}

impl LiveTile {
    pub fn new(channel: ChannelId, name: String, quality: StreamQuality) -> Self {
        Self {
            channel,
            name,
            quality,
            machine: TileMachine::new(TilePolicy::default()),
            player: None,
            texture: None,
        }
    }

    pub fn badge(&self) -> Badge {
        badge(self.machine.state())
    }

    pub fn texture(&self) -> Option<&egui::TextureHandle> {
        self.texture.as_ref()
    }

    pub fn is_running(&self) -> bool {
        !matches!(self.machine.state(), TileState::Idle)
    }

    pub fn start(&mut self, env: &StreamEnv, now: Instant) {
        let action = self.machine.start(now);
        self.perform(action, env);
    }

    /// Switch stream variant. A running tile closes its old session; the
    /// view then starts the new one in its staggered order.
    pub fn set_quality(&mut self, quality: StreamQuality, env: &StreamEnv) {
        if quality == self.quality {
            return;
        }
        self.quality = quality;
        if self.is_running() {
            self.stop(env);
        }
    }

    pub fn is_connecting(&self) -> bool {
        matches!(self.machine.state(), TileState::Connecting { .. })
    }

    pub fn stop(&mut self, env: &StreamEnv) {
        let action = self.machine.stop();
        self.perform(action, env);
        self.texture = None;
    }

    /// Per UI frame: take the newest picture and advance the state machine.
    pub fn update(&mut self, ctx: &egui::Context, env: &StreamEnv, now: Instant) {
        if let Some(player) = &self.player {
            if let Some(p) = player.take_picture() {
                let name = format!("live-{}", self.channel.get());
                crate::texture::upload(ctx, &mut self.texture, name, p.width, p.height, &p.rgba);
                self.machine.frame(now);
            }
            let failure = match player.state() {
                PlayerState::Failed(e) => Some(e.into()),
                PlayerState::Ended => Some(recorder_core::BackendError::Unreachable(
                    "the stream ended".into(),
                )),
                _ => None,
            };
            if let Some(err) = failure {
                let action = self.machine.failure(err, now);
                self.perform(action, env);
                // A failed player is never reused.
                self.close_player();
            }
        }
        let action = self.machine.tick(now);
        self.perform(action, env);
    }

    fn perform(&mut self, action: Option<TileAction>, env: &StreamEnv) {
        match action {
            Some(TileAction::Open) => {
                self.close_player();
                let repaint = env.repaint.clone();
                let opened = open_source(env, self.channel, self.quality).and_then(|src| {
                    Player::open(
                        src,
                        Box::new(OpenH264Decoder::new()?),
                        PlayerOptions {
                            pacing: Pacing::Live,
                            on_frame: Some(Arc::new(move || repaint.request_repaint())),
                        },
                    )
                });
                match opened {
                    Ok(p) => {
                        OPEN_STREAMS.fetch_add(1, Ordering::SeqCst);
                        self.player = Some(p);
                    }
                    Err(e) => {
                        let again = self.machine.failure(e.into(), Instant::now());
                        // A failure while opening never asks to open again.
                        debug_assert_ne!(again, Some(TileAction::Open));
                        self.close_player();
                    }
                }
            }
            Some(TileAction::Close) => self.close_player(),
            None => {}
        }
    }

    /// Stopping joins the stream threads; do it off the UI thread.
    fn close_player(&mut self) {
        if let Some(p) = self.player.take() {
            let spawned = std::thread::Builder::new()
                .name("tile-close".into())
                .spawn(move || {
                    p.stop();
                    OPEN_STREAMS.fetch_sub(1, Ordering::SeqCst);
                });
            if let Err(e) = spawned {
                // The closure, and with it the player, was dropped: stopped inline.
                OPEN_STREAMS.fetch_sub(1, Ordering::SeqCst);
                tracing::warn!("closed a stream inline: {e}");
            }
        }
    }
}

/// The tile's stream: RTSP from the recorder, or a drawn camera in the demo build.
fn open_source(
    env: &StreamEnv,
    channel: ChannelId,
    quality: StreamQuality,
) -> Result<Box<dyn Source>, media::MediaError> {
    #[cfg(feature = "demo")]
    {
        let _ = env;
        crate::demo::live_source(channel, quality)
    }
    #[cfg(not(feature = "demo"))]
    {
        let stream = env.config.rtsp_descriptor(channel, quality);
        Ok(Box::new(RtspSource::open(
            &stream,
            &env.creds,
            RtspOptions::default(),
        )?))
    }
}

impl Drop for LiveTile {
    fn drop(&mut self) {
        self.close_player();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use recorder_core::BackendError;

    use super::*;

    #[test]
    fn only_a_live_tile_shows_live() {
        let now = Instant::now();
        let states = [
            TileState::Idle,
            TileState::Connecting { since: now },
            TileState::Live { last_frame: now },
            TileState::Stale { last_frame: now },
            TileState::Reconnecting {
                attempt: 2,
                retry_at: now + Duration::from_secs(2),
                reason: "x".into(),
            },
            TileState::Offline {
                retry_at: now,
                reason: "x".into(),
            },
            TileState::Error(BackendError::InvalidCredentials),
        ];
        let live: Vec<bool> = states.iter().map(|s| badge(s).live).collect();
        assert_eq!(live, [false, false, true, false, false, false, false]);
        assert!(
            badge(&states[3]).show_last_picture,
            "stale shows the old picture, dimmed"
        );
        assert!(!badge(&states[3]).text.contains("LIVE"));
        assert!(badge(&states[4]).text.contains("attempt 2"));
        assert!(badge(&states[6]).text.contains("rejected"));
    }
}
