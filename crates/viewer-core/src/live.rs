//! Live View without a user interface: one [`LiveTile`] per camera (the pure
//! [`TileMachine`] driving a [`Player`]), and the [`LiveDriver`] that opens
//! exactly the visible streams, staggered and with bounded concurrency, and
//! switches between sub and main stream when a camera is enlarged.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use media::rtsp::{RtspOptions, RtspSource};
use media::{
    FrameNotify, MediaError, OpenH264Decoder, Pacing, Picture, Player, PlayerOptions, PlayerState,
    Source,
};
use recorder_core::connection::failure_message;
use recorder_core::live::{TileAction, TileMachine, TilePolicy, TileState};
use recorder_core::{BackendError, ChannelId, ConnectionConfig, Credentials, StreamQuality};

use crate::Wake;

/// Minimum time between starting two streams.
pub const START_STAGGER: Duration = Duration::from_millis(250);
/// Streams allowed to be connecting at once.
pub const MAX_CONNECTING: usize = 4;

/// Players open across all tiles, counted until their stop has finished
/// (leak checks: superseded and hidden sessions must reach zero).
static OPEN_STREAMS: AtomicUsize = AtomicUsize::new(0);

pub fn open_streams() -> usize {
    OPEN_STREAMS.load(Ordering::SeqCst)
}

/// Opens a camera's live stream.
pub type StreamOpener =
    Arc<dyn Fn(ChannelId, StreamQuality) -> Result<Box<dyn Source>, MediaError> + Send + Sync>;

/// Plays a camera's opened stream; `FrameNotify` is called after each
/// picture.
pub type PlayerFactory = Arc<
    dyn Fn(ChannelId, Box<dyn Source>, FrameNotify) -> Result<Player, MediaError> + Send + Sync,
>;

/// What a tile needs to open its stream.
#[derive(Clone)]
pub struct StreamEnv {
    pub open: StreamOpener,
    /// Called after each new picture.
    pub wake: Wake,
    /// How to play a stream; `None` decodes with OpenH264 into the player's
    /// picture slot, for a UI that takes pictures.
    pub player: Option<PlayerFactory>,
}

/// Decode with OpenH264 and keep the newest picture for the UI.
fn picture_player(src: Box<dyn Source>, wake: FrameNotify) -> Result<Player, MediaError> {
    Player::open(
        src,
        Box::new(OpenH264Decoder::new()?),
        PlayerOptions {
            pacing: Pacing::Live,
            on_frame: Some(wake),
        },
    )
}

impl StreamEnv {
    /// RTSP from the recorder.
    pub fn rtsp(config: ConnectionConfig, creds: Credentials, wake: Wake) -> Self {
        Self {
            open: Arc::new(move |channel, quality| {
                let stream = config.rtsp_descriptor(channel, quality);
                Ok(Box::new(RtspSource::open(
                    &stream,
                    &creds,
                    RtspOptions::default(),
                )?))
            }),
            wake,
            player: None,
        }
    }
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
    /// Pictures the current player had published at the last update.
    published: u64,
    /// Counts stops, so a UI can drop the picture it kept for this tile.
    stops: u64,
}

impl LiveTile {
    pub fn new(channel: ChannelId, name: String, quality: StreamQuality) -> Self {
        Self {
            channel,
            name,
            quality,
            machine: TileMachine::new(TilePolicy::default()),
            player: None,
            published: 0,
            stops: 0,
        }
    }

    pub fn state(&self) -> &TileState {
        self.machine.state()
    }

    pub fn badge(&self) -> Badge {
        badge(self.machine.state())
    }

    pub fn stops(&self) -> u64 {
        self.stops
    }

    pub fn is_running(&self) -> bool {
        !matches!(self.machine.state(), TileState::Idle)
    }

    pub fn start(&mut self, env: &StreamEnv, now: Instant) {
        let action = self.machine.start(now);
        self.perform(action, env);
    }

    /// Switch stream variant. A running tile closes its old session; the
    /// driver then starts the new one in its staggered order.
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
        self.stops += 1;
    }

    /// Take the newest picture (if the player keeps pictures) and advance
    /// the state machine.
    pub fn update(&mut self, env: &StreamEnv, now: Instant) -> Option<Picture> {
        let mut picture = None;
        if let Some(player) = &self.player {
            picture = player.take_picture();
            let published = player.stats().published;
            if published > self.published {
                self.published = published;
                self.machine.frame(now);
            }
            let failure = match player.state() {
                PlayerState::Failed(e) => Some(e.into()),
                PlayerState::Ended => Some(BackendError::Unreachable("the stream ended".into())),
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
        picture
    }

    fn perform(&mut self, action: Option<TileAction>, env: &StreamEnv) {
        match action {
            Some(TileAction::Open) => {
                self.close_player();
                let channel = self.channel;
                let opened = (env.open)(channel, self.quality).and_then(|src| match &env.player {
                    Some(play) => play(channel, src, env.wake.clone()),
                    None => picture_player(src, env.wake.clone()),
                });
                match opened {
                    Ok(p) => {
                        OPEN_STREAMS.fetch_add(1, Ordering::SeqCst);
                        self.published = 0;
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

impl Drop for LiveTile {
    fn drop(&mut self) {
        self.close_player();
    }
}

/// The per-view stream choice (spec "Stream quality selection").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityChoice {
    /// Sub stream in grids, main stream for one enlarged camera, limited to
    /// variants verified on the recorder.
    Auto,
    Main,
    Sub,
}

impl QualityChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Main => "Main stream",
            Self::Sub => "Sub stream",
        }
    }
}

/// The variant a tile uses. Auto never picks an unverified variant; the sub
/// stream is the assumed default until verified (design decision 5).
pub fn resolve(choice: QualityChoice, enlarged: bool, verified: &[StreamQuality]) -> StreamQuality {
    match choice {
        QualityChoice::Main => StreamQuality::Main,
        QualityChoice::Sub => StreamQuality::Sub,
        QualityChoice::Auto => {
            let preferred = if enlarged {
                StreamQuality::Main
            } else {
                StreamQuality::Sub
            };
            if verified.contains(&preferred) {
                preferred
            } else {
                StreamQuality::Sub
            }
        }
    }
}

/// The streams to keep open: the enlarged camera alone, or every visible
/// grid tile, each at its quality.
pub fn wanted(
    visible: &[ChannelId],
    enlarged: Option<ChannelId>,
    grid: QualityChoice,
    single: QualityChoice,
    verified: &[StreamQuality],
) -> Vec<(ChannelId, StreamQuality)> {
    match enlarged {
        Some(ch) => vec![(ch, resolve(single, true, verified))],
        None => visible
            .iter()
            .map(|&ch| (ch, resolve(grid, false, verified)))
            .collect(),
    }
}

/// The live tiles of the selected cameras and the streams they hold open.
pub struct LiveDriver {
    selected: Vec<ChannelId>,
    tiles: BTreeMap<ChannelId, LiveTile>,
    env: StreamEnv,
    /// The grid tiles the UI shows (hidden tiles never stream).
    visible: Vec<ChannelId>,
    enlarged: Option<ChannelId>,
    pub grid_quality: QualityChoice,
    pub single_quality: QualityChoice,
    verified: Vec<StreamQuality>,
    active: bool,
    last_start: Option<Instant>,
}

impl LiveDriver {
    /// `cameras`: the selected channels with their display names, in order.
    pub fn new(
        cameras: Vec<(ChannelId, String)>,
        verified: Vec<StreamQuality>,
        env: StreamEnv,
    ) -> Self {
        let selected: Vec<ChannelId> = cameras.iter().map(|(id, _)| *id).collect();
        let tiles = cameras
            .into_iter()
            .map(|(id, name)| (id, LiveTile::new(id, name, StreamQuality::Sub)))
            .collect();
        Self {
            visible: selected.clone(),
            selected,
            tiles,
            env,
            enlarged: None,
            grid_quality: QualityChoice::Auto,
            single_quality: QualityChoice::Auto,
            verified,
            active: true,
            last_start: None,
        }
    }

    pub fn selected(&self) -> &[ChannelId] {
        &self.selected
    }

    pub fn verified(&self) -> &[StreamQuality] {
        &self.verified
    }

    pub fn tile(&self, channel: ChannelId) -> Option<&LiveTile> {
        self.tiles.get(&channel)
    }

    pub fn tiles(&self) -> impl Iterator<Item = &LiveTile> {
        self.tiles.values()
    }

    pub fn enlarged(&self) -> Option<ChannelId> {
        self.enlarged
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Enlarge one selected camera (main stream when verified), or return
    /// to the grid with `None`.
    pub fn enlarge(&mut self, channel: Option<ChannelId>) {
        self.enlarged = channel.filter(|c| self.selected.contains(c));
    }

    /// The grid tiles currently on screen, in any order.
    pub fn set_visible(&mut self, visible: Vec<ChannelId>) {
        self.visible = visible;
    }

    /// The streams the driver keeps open now.
    pub fn wanted(&self) -> Vec<(ChannelId, StreamQuality)> {
        if !self.active {
            return Vec::new();
        }
        wanted(
            &self.visible,
            self.enlarged,
            self.grid_quality,
            self.single_quality,
            &self.verified,
        )
    }

    /// Open exactly the wanted streams: tiles that are no longer visible, or
    /// whose quality changed, close their session first; new sessions start
    /// staggered with bounded concurrency (live-view spec, design decision 5).
    pub fn sync(&mut self, now: Instant) {
        if !self.active {
            return;
        }
        let want = self.wanted();
        for (id, tile) in &mut self.tiles {
            match want.iter().find(|(c, _)| c == id) {
                Some(&(_, q)) => tile.set_quality(q, &self.env),
                None if tile.is_running() => tile.stop(&self.env),
                None => {}
            }
        }
        let mut connecting = self.tiles.values().filter(|t| t.is_connecting()).count();
        for (id, _) in &want {
            let due = self
                .last_start
                .is_none_or(|t| now.saturating_duration_since(t) >= START_STAGGER);
            if !due || connecting >= MAX_CONNECTING {
                break;
            }
            if let Some(tile) = self.tiles.get_mut(id).filter(|t| !t.is_running()) {
                tile.start(&self.env, now);
                self.last_start = Some(now);
                connecting += 1;
            }
        }
    }

    /// Advance every tile; returns the new pictures.
    pub fn update(&mut self, now: Instant) -> Vec<(ChannelId, Picture)> {
        let env = &self.env;
        self.tiles
            .iter_mut()
            .filter_map(|(id, t)| t.update(env, now).map(|p| (*id, p)))
            .collect()
    }

    /// Leaving Live View (another tab, or the app in the background) closes
    /// every stream; coming back reopens the visible ones.
    pub fn set_active(&mut self, active: bool) {
        if self.active && !active {
            self.stop_all();
        }
        self.active = active;
    }

    pub fn stop_all(&mut self) {
        for tile in self.tiles.values_mut() {
            tile.stop(&self.env);
        }
        tracing::info!(
            "live view stopped; {} stream(s) still closing",
            open_streams()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use QualityChoice::{Auto, Main, Sub};
    use StreamQuality as Q;

    fn chans(n: u8) -> Vec<ChannelId> {
        (1..=n).filter_map(ChannelId::new).collect()
    }
    fn ch(n: u8) -> ChannelId {
        ChannelId::new(n).expect("ch")
    }
    const BOTH: [Q; 2] = [Q::Main, Q::Sub];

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

    #[test]
    fn grid_uses_sub_and_enlarged_uses_main_when_verified() {
        let grid = wanted(&chans(4), None, Auto, Auto, &BOTH);
        assert_eq!(
            grid,
            chans(4)
                .into_iter()
                .map(|c| (c, Q::Sub))
                .collect::<Vec<_>>()
        );
        let big = wanted(&chans(4), Some(ch(3)), Auto, Auto, &BOTH);
        assert_eq!(
            big,
            vec![(ch(3), Q::Main)],
            "only the enlarged stream stays open"
        );
    }

    #[test]
    fn auto_never_picks_an_unverified_variant() {
        assert_eq!(resolve(Auto, true, &[]), Q::Sub);
        assert_eq!(resolve(Auto, true, &[Q::Sub]), Q::Sub);
        assert_eq!(
            resolve(Auto, false, &[Q::Main]),
            Q::Sub,
            "sub is the assumed default"
        );
        // An explicit choice is the user's to make.
        assert_eq!(resolve(Main, false, &[]), Q::Main);
        assert_eq!(resolve(Sub, true, &BOTH), Q::Sub);
    }

    #[test]
    fn per_view_overrides_are_independent() {
        let grid = wanted(&chans(1), None, Main, Sub, &BOTH);
        assert_eq!(grid, vec![(ch(1), Q::Main)]);
        let big = wanted(&chans(1), Some(ch(2)), Main, Sub, &BOTH);
        assert_eq!(big, vec![(ch(2), Q::Sub)]);
    }

    #[test]
    fn enlarging_an_unselected_channel_shows_the_grid() {
        let (mut d, _server) = silent_driver(2);
        d.enlarge(Some(ch(7)));
        assert_eq!(d.enlarged(), None);
        assert_eq!(d.wanted().len(), 2);
    }

    fn wait_for_streams(n: usize) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while open_streams() != n {
            assert!(
                Instant::now() < deadline,
                "open streams {} != {n}",
                open_streams()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A driver of real tiles against a local server that accepts but never
    /// answers, so sessions stay open (connecting) while the view changes.
    fn silent_driver(cameras: u8) -> (LiveDriver, std::net::TcpListener) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let config = ConnectionConfig {
            host: "127.0.0.1".into(),
            rtsp_port: server.local_addr().expect("addr").port(),
            ..Default::default()
        };
        let env = StreamEnv::rtsp(
            config,
            Credentials::new("u", "live-view-test-password"),
            Arc::new(|| {}),
        );
        let cameras = chans(cameras)
            .into_iter()
            .map(|c| (c, c.to_string()))
            .collect();
        (LiveDriver::new(cameras, BOTH.to_vec(), env), server)
    }

    /// Advance a synthetic clock one stagger step at a time until every
    /// wanted stream has started; returns the clock.
    fn settle(d: &mut LiveDriver, mut now: Instant) -> Instant {
        for _ in 0..20 {
            d.sync(now);
            now += START_STAGGER;
        }
        now
    }

    fn running(d: &LiveDriver) -> usize {
        d.tiles().filter(|t| t.is_running()).count()
    }

    // Tests that open streams share the global count, so they run in one test.
    #[test]
    fn stream_sessions_are_staggered_and_never_leak() {
        // Staggered start with bounded concurrency: one start per step, at
        // most MAX_CONNECTING connecting (the silent server never answers).
        let (mut d, _server) = silent_driver(8);
        let t0 = Instant::now();
        d.sync(t0);
        d.sync(t0 + START_STAGGER / 2);
        assert_eq!(running(&d), 1, "one start per stagger step");
        d.sync(t0 + START_STAGGER);
        assert_eq!(running(&d), 2);
        settle(&mut d, t0 + START_STAGGER * 2);
        assert_eq!(running(&d), MAX_CONNECTING, "bounded concurrency");
        d.stop_all();
        wait_for_streams(0);
        drop(d);

        // Superseded sessions close: enlarge swaps four sub streams for one main.
        let (mut d, _server) = silent_driver(4);
        let mut now = settle(&mut d, Instant::now());
        wait_for_streams(4);
        d.enlarge(Some(ch(2)));
        now = settle(&mut d, now);
        wait_for_streams(1);
        assert_eq!(
            d.tile(ch(2)).map(|t| t.quality),
            Some(Q::Main),
            "sub session replaced by main"
        );
        d.enlarge(None);
        now = settle(&mut d, now);
        wait_for_streams(4);
        assert!(d.tiles().all(|t| t.quality == Q::Sub));

        // 100 tab, layout and enlarge toggles: after each, exactly the visible
        // streams are open; afterwards none are.
        let layouts: [&[u8]; 4] = [&[1], &[1, 2, 3, 4], &[1, 2], &[]];
        for i in 0..100 {
            match i % 5 {
                0 => d.set_active(false), // to Recordings
                1 => d.set_active(true),  // back to Live View
                2 => d.set_visible(
                    layouts[(i / 5) % layouts.len()]
                        .iter()
                        .map(|&n| ch(n))
                        .collect(),
                ),
                3 => d.enlarge(Some(ch(1 + (i % 4) as u8))),
                _ => d.enlarge(None),
            }
            now = settle(&mut d, now);
            let expected = d.wanted().len();
            assert_eq!(running(&d), expected, "toggle {i}");
            wait_for_streams(expected);
        }
        d.set_active(false);
        wait_for_streams(0);
        drop(d);
        wait_for_streams(0);
    }
}
