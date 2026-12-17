//! Playback of one [`Source`] through one [`VideoDecoder`] on its own thread,
//! presenting each frame through a [`FrameSink`] when it is due. By default
//! the sink is a [`PictureSlot`] holding the newest picture for the UI
//! (design decision 5: a slow UI drops frames instead of queueing them).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::{Frame, FrameSink, MediaError, Next, Picture, PictureSlot, Source, VideoDecoder};

/// How long one wait on the source or the command channel may last, which
/// bounds how quickly pause, seek and stop take effect.
const POLL: Duration = Duration::from_millis(50);
/// A timestamp further than this ahead of the playback clock is treated as a
/// discontinuity (the stream is untrusted) and playback re-anchors on it.
const MAX_AHEAD: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pacing {
    /// Show each picture as soon as it is decoded (live RTSP).
    Live,
    /// Show pictures at their timestamps (recordings).
    Realtime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerState {
    Playing,
    Paused,
    /// The source ended; a seek can resume playback.
    Ended,
    /// The source failed; the player must be stopped and reopened.
    Failed(MediaError),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerStats {
    pub decoded: u64,
    /// Pictures put in the hand-off slot.
    pub published: u64,
    /// Published pictures replaced before the UI took them.
    pub dropped: u64,
    pub decode_errors: u64,
}

pub type FrameNotify = Arc<dyn Fn() + Send + Sync>;

pub struct PlayerOptions {
    pub pacing: Pacing,
    /// Called after each published picture, e.g. to request a UI repaint.
    pub on_frame: Option<FrameNotify>,
}

enum Cmd {
    Play,
    Pause,
    Seek(Duration),
    Stop,
}

#[derive(Default)]
struct Counters {
    decoded: AtomicU64,
    published: AtomicU64,
    dropped: AtomicU64,
    decode_errors: AtomicU64,
}

struct Shared {
    sink: Arc<dyn FrameSink>,
    state: Mutex<PlayerState>,
    position: Mutex<Option<Duration>>,
    counters: Counters,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Player {
    cmd: Sender<Cmd>,
    shared: Arc<Shared>,
    /// The default sink, when the player was opened without one.
    slot: Option<Arc<PictureSlot>>,
    can_seek: bool,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// Start playing `source` immediately; take pictures with
    /// [`Player::take_picture`].
    pub fn open(
        source: Box<dyn Source>,
        decoder: Box<dyn VideoDecoder>,
        options: PlayerOptions,
    ) -> Result<Self, MediaError> {
        let slot = Arc::new(PictureSlot::default());
        let mut player = Self::open_with_sink(source, decoder, options, slot.clone())?;
        player.slot = Some(slot);
        Ok(player)
    }

    /// Start playing `source` immediately, presenting frames to `sink`.
    pub fn open_with_sink(
        source: Box<dyn Source>,
        decoder: Box<dyn VideoDecoder>,
        options: PlayerOptions,
        sink: Arc<dyn FrameSink>,
    ) -> Result<Self, MediaError> {
        let (cmd, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            sink,
            state: Mutex::new(PlayerState::Playing),
            position: Mutex::new(None),
            counters: Counters::default(),
        });
        let can_seek = source.can_seek();
        let worker = Worker {
            source,
            decoder,
            rx,
            shared: shared.clone(),
            pacing: options.pacing,
            on_frame: options.on_frame,
            anchor: None,
            need_keyframe: true,
            skip_before: None,
            paused: false,
            preview: false,
            draining: false,
        };
        let thread = thread::Builder::new()
            .name("media-player".into())
            .spawn(move || worker.run())
            .map_err(|e| MediaError::Source(format!("spawn player thread: {e}")))?;
        Ok(Self {
            cmd,
            shared,
            slot: None,
            can_seek,
            thread: Some(thread),
        })
    }

    pub fn play(&self) {
        let _ = self.cmd.send(Cmd::Play);
    }

    pub fn pause(&self) {
        let _ = self.cmd.send(Cmd::Pause);
    }

    pub fn can_seek(&self) -> bool {
        self.can_seek
    }

    /// Show the picture at `to` next. While paused, that picture is shown
    /// and playback stays paused.
    pub fn seek(&self, to: Duration) -> Result<(), MediaError> {
        if !self.can_seek {
            return Err(MediaError::Unsupported("seek"));
        }
        let _ = self.cmd.send(Cmd::Seek(to));
        Ok(())
    }

    /// The newest picture not yet taken, if any; always `None` when the
    /// player presents to its own sink.
    pub fn take_picture(&self) -> Option<Picture> {
        self.slot.as_ref().and_then(|s| s.take())
    }

    pub fn state(&self) -> PlayerState {
        lock(&self.shared.state).clone()
    }

    /// Timestamp of the last published picture.
    pub fn position(&self) -> Option<Duration> {
        *lock(&self.shared.position)
    }

    pub fn stats(&self) -> PlayerStats {
        let c = &self.shared.counters;
        PlayerStats {
            decoded: c.decoded.load(Ordering::Relaxed),
            published: c.published.load(Ordering::Relaxed),
            dropped: c.dropped.load(Ordering::Relaxed),
            decode_errors: c.decode_errors.load(Ordering::Relaxed),
        }
    }

    /// Stop playback and wait until the source and decoder are released.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = self.cmd.send(Cmd::Stop);
            let _ = t.join();
            self.shared.sink.clear();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Worker {
    source: Box<dyn Source>,
    decoder: Box<dyn VideoDecoder>,
    rx: Receiver<Cmd>,
    shared: Arc<Shared>,
    pacing: Pacing,
    on_frame: Option<FrameNotify>,
    /// Wall time at which the picture with this timestamp was due.
    anchor: Option<(Instant, Duration)>,
    /// Drop units until a keyframe (start, after a seek or a decode error).
    need_keyframe: bool,
    /// After a seek: decode but do not show pictures before this time.
    skip_before: Option<Duration>,
    paused: bool,
    /// Paused, but decode until the seek target is shown.
    preview: bool,
    /// The source ended; the decoder is giving up the pictures it holds.
    draining: bool,
}

enum Flow {
    Continue,
    Stop,
}

impl Worker {
    fn run(mut self) {
        loop {
            let idle = self.paused && !self.preview || self.ended_or_failed();
            let cmd = if idle {
                match self.rx.recv_timeout(POLL) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            } else {
                match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            };
            if let Some(c) = cmd {
                if let Flow::Stop = self.command(c) {
                    return;
                }
                continue;
            }
            if let Flow::Stop = self.step() {
                return;
            }
        }
    }

    fn ended_or_failed(&self) -> bool {
        matches!(
            *lock(&self.shared.state),
            PlayerState::Ended | PlayerState::Failed(_)
        )
    }

    fn set_state(&self, s: PlayerState) {
        *lock(&self.shared.state) = s;
    }

    fn command(&mut self, c: Cmd) -> Flow {
        if matches!(*lock(&self.shared.state), PlayerState::Failed(_)) {
            return match c {
                Cmd::Stop => Flow::Stop,
                _ => Flow::Continue,
            };
        }
        match c {
            Cmd::Play => {
                self.paused = false;
                self.preview = false;
                self.anchor = None;
                if !self.ended_or_failed() {
                    self.set_state(PlayerState::Playing);
                }
            }
            Cmd::Pause => {
                self.paused = true;
                self.preview = false;
                if !self.ended_or_failed() {
                    self.set_state(PlayerState::Paused);
                }
            }
            Cmd::Seek(to) => {
                if let Err(e) = self.source.seek(to).and_then(|()| self.decoder.reset()) {
                    self.set_state(PlayerState::Failed(e));
                    return Flow::Continue;
                }
                self.need_keyframe = true;
                self.draining = false;
                self.skip_before = Some(to);
                self.anchor = None;
                self.preview = self.paused;
                self.set_state(if self.paused {
                    PlayerState::Paused
                } else {
                    PlayerState::Playing
                });
            }
            Cmd::Stop => return Flow::Stop,
        }
        Flow::Continue
    }

    /// Read and decode one unit, publishing its picture when due.
    fn step(&mut self) -> Flow {
        if self.draining {
            return self.drain_step();
        }
        let unit = match self.source.next(POLL) {
            Ok(Next::Unit(u)) => u,
            Ok(Next::Pending) => return Flow::Continue,
            Ok(Next::End) => {
                self.draining = true;
                return Flow::Continue;
            }
            Err(e) => {
                self.set_state(PlayerState::Failed(e));
                return Flow::Continue;
            }
        };
        if self.need_keyframe && !unit.keyframe {
            return Flow::Continue;
        }
        self.need_keyframe = false;
        let decoded = self.decoder.decode_frame(&unit);
        self.show(decoded)
    }

    /// After the source ended: show what the decoder still holds, then end.
    fn drain_step(&mut self) -> Flow {
        match self.decoder.drain() {
            Ok(Some(frame)) => self.show(Ok(Some(frame))),
            Ok(None) | Err(_) => {
                self.draining = false;
                self.preview = false;
                self.set_state(PlayerState::Ended);
                Flow::Continue
            }
        }
    }

    /// Publish a decoded frame when it is due.
    fn show(&mut self, decoded: Result<Option<Frame>, MediaError>) -> Flow {
        let frame = match decoded {
            Ok(Some(f)) => f,
            Ok(None) => return Flow::Continue,
            Err(_) => {
                self.shared
                    .counters
                    .decode_errors
                    .fetch_add(1, Ordering::Relaxed);
                self.need_keyframe = true;
                return Flow::Continue;
            }
        };
        self.shared.counters.decoded.fetch_add(1, Ordering::Relaxed);
        if let (Some(min), Some(pts)) = (self.skip_before, frame.pts()) {
            if pts < min {
                return Flow::Continue;
            }
        }
        self.skip_before = None;
        if !self.preview {
            if let Flow::Stop = self.wait_until_due(frame.pts()) {
                return Flow::Stop;
            }
            // A command during the wait (pause, seek) supersedes this picture.
            if self.paused || self.need_keyframe {
                return Flow::Continue;
            }
        }
        self.publish(frame);
        self.preview = false;
        Flow::Continue
    }

    /// Sleep until `pts` is due, handling commands meanwhile.
    fn wait_until_due(&mut self, pts: Option<Duration>) -> Flow {
        let (Pacing::Realtime, Some(pts)) = (self.pacing, pts) else {
            return Flow::Continue;
        };
        let now = Instant::now();
        let due = match self.anchor {
            Some((t0, p0)) if pts >= p0 && t0 + (pts - p0) <= now + MAX_AHEAD => t0 + (pts - p0),
            _ => {
                self.anchor = Some((now, pts));
                return Flow::Continue;
            }
        };
        loop {
            let now = Instant::now();
            if now >= due {
                return Flow::Continue;
            }
            match self.rx.recv_timeout((due - now).min(POLL)) {
                Ok(c) => {
                    let stop = matches!(c, Cmd::Stop);
                    let flow = self.command(c);
                    if stop || self.paused || self.need_keyframe {
                        return flow;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Flow::Stop,
            }
        }
    }

    fn publish(&self, frame: Frame) {
        let c = &self.shared.counters;
        *lock(&self.shared.position) = frame.pts();
        match self.shared.sink.present(frame) {
            Ok(dropped) => {
                if dropped {
                    c.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            Err(e) => {
                self.set_state(PlayerState::Failed(e));
                return;
            }
        }
        c.published.fetch_add(1, Ordering::Relaxed);
        if let Some(f) = &self.on_frame {
            f();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::testing::{frame_index, stream};
    use crate::{AccessUnit, MemorySource, OpenH264Decoder};

    const STEP: Duration = Duration::from_millis(100);

    fn open(source: impl Source + 'static, pacing: Pacing) -> Player {
        Player::open(
            Box::new(source),
            Box::new(OpenH264Decoder::new().expect("decoder")),
            PlayerOptions {
                pacing,
                on_frame: None,
            },
        )
        .expect("open")
    }

    fn wait_for(p: &Player, what: &str, f: impl Fn(&Player) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f(p) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn live_plays_a_local_stream_to_the_end() {
        let p = open(MemorySource::new(stream(24, 8, STEP)), Pacing::Live);
        wait_for(&p, "end", |p| p.state() == PlayerState::Ended);
        let s = p.stats();
        assert_eq!((s.decoded, s.published, s.decode_errors), (24, 24, 0));
        let last = p.take_picture().expect("newest picture kept");
        assert_eq!(frame_index(&last), 23);
        assert_eq!(p.take_picture(), None, "taking empties the slot");
        assert_eq!(s.dropped, 23, "frames the UI never took were dropped");
    }

    #[test]
    fn realtime_paces_by_timestamp() {
        let step = Duration::from_millis(40);
        let start = Instant::now();
        let p = open(MemorySource::new(stream(10, 8, step)), Pacing::Realtime);
        wait_for(&p, "end", |p| p.state() == PlayerState::Ended);
        assert!(start.elapsed() >= step * 9, "took {:?}", start.elapsed());
        assert_eq!(p.position(), Some(step * 9));
    }

    #[test]
    fn pause_holds_position_and_play_resumes() {
        let p = open(MemorySource::new(stream(20, 8, STEP)), Pacing::Realtime);
        wait_for(&p, "a picture", |p| p.position().is_some());
        p.pause();
        wait_for(&p, "pause", |p| p.state() == PlayerState::Paused);
        let at = p.position();
        thread::sleep(STEP * 3);
        assert_eq!(p.position(), at);
        p.play();
        wait_for(&p, "progress", |p| p.position() > at);
        assert_eq!(p.state(), PlayerState::Playing);
    }

    #[test]
    fn seek_while_paused_shows_the_target_picture() {
        let p = open(MemorySource::new(stream(24, 8, STEP)), Pacing::Realtime);
        p.pause();
        wait_for(&p, "pause", |p| p.state() == PlayerState::Paused);
        p.take_picture();
        // The target falls between frames 12 and 13: decoding restarts at
        // keyframe 8 and the first picture at or after the target is shown.
        p.seek(STEP * 12 + Duration::from_millis(30)).expect("seek");
        wait_for(&p, "seek picture", |p| p.position() == Some(STEP * 13));
        let pic = p.take_picture().expect("picture");
        assert_eq!(frame_index(&pic), 13);
        thread::sleep(STEP * 3);
        assert_eq!(p.position(), Some(STEP * 13), "still paused");
        assert_eq!(p.state(), PlayerState::Paused);
    }

    #[test]
    fn seek_after_end_resumes_playback() {
        let p = open(MemorySource::new(stream(16, 8, STEP)), Pacing::Live);
        wait_for(&p, "end", |p| p.state() == PlayerState::Ended);
        p.seek(STEP * 8).expect("seek");
        wait_for(&p, "second end", |p| {
            p.state() == PlayerState::Ended && p.stats().published == 16 + 8
        });
    }

    /// A source that never ends and records being dropped.
    struct Endless(Arc<AtomicBool>);
    impl Source for Endless {
        fn next(&mut self, timeout: Duration) -> Result<Next, MediaError> {
            thread::sleep(timeout);
            Ok(Next::Pending)
        }
    }
    impl Drop for Endless {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    struct FlagDecoder(OpenH264Decoder, Arc<AtomicBool>);
    impl VideoDecoder for FlagDecoder {
        fn decode(&mut self, u: &AccessUnit) -> Result<Option<Picture>, MediaError> {
            self.0.decode(u)
        }
        fn reset(&mut self) -> Result<(), MediaError> {
            self.0.reset()
        }
    }
    impl Drop for FlagDecoder {
        fn drop(&mut self) {
            self.1.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn stop_releases_source_and_decoder() {
        let (src, dec) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let p = Player::open(
            Box::new(Endless(src.clone())),
            Box::new(FlagDecoder(
                OpenH264Decoder::new().expect("decoder"),
                dec.clone(),
            )),
            PlayerOptions {
                pacing: Pacing::Live,
                on_frame: None,
            },
        )
        .expect("open");
        assert!(!p.can_seek());
        assert_eq!(p.seek(STEP), Err(MediaError::Unsupported("seek")));
        let t = Instant::now();
        p.stop();
        assert!(src.load(Ordering::SeqCst) && dec.load(Ordering::SeqCst));
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    }

    #[test]
    fn dropping_the_player_releases_the_source() {
        let src = Arc::new(AtomicBool::new(false));
        drop(open(Endless(src.clone()), Pacing::Live));
        assert!(src.load(Ordering::SeqCst));
    }

    /// Fails decoding one unit, then behaves like OpenH264.
    struct FailOnce(OpenH264Decoder, usize);
    impl VideoDecoder for FailOnce {
        fn decode(&mut self, u: &AccessUnit) -> Result<Option<Picture>, MediaError> {
            self.1 = self.1.saturating_sub(1);
            if self.1 == 1 {
                return Err(MediaError::Decoder("corrupt".into()));
            }
            self.0.decode(u)
        }
        fn reset(&mut self) -> Result<(), MediaError> {
            self.0.reset()
        }
    }

    #[test]
    fn decode_error_resyncs_at_the_next_keyframe() {
        let notified = Arc::new(AtomicU64::new(0));
        let n = notified.clone();
        let p = Player::open(
            Box::new(MemorySource::new(stream(24, 8, STEP))),
            // Fails on the 3rd unit; units 3..7 are skipped until keyframe 8.
            Box::new(FailOnce(OpenH264Decoder::new().expect("decoder"), 4)),
            PlayerOptions {
                pacing: Pacing::Live,
                on_frame: Some(Arc::new(move || {
                    n.fetch_add(1, Ordering::Relaxed);
                })),
            },
        )
        .expect("open");
        wait_for(&p, "end", |p| p.state() == PlayerState::Ended);
        let s = p.stats();
        assert_eq!(s.decode_errors, 1);
        assert_eq!(s.published, 2 + 16);
        assert_eq!(notified.load(Ordering::Relaxed), s.published);
        assert_eq!(frame_index(&p.take_picture().expect("picture")), 23);
    }

    /// Records the frame indexes it is given; fails from `fail_at` on.
    struct Recording(Mutex<Vec<usize>>, usize);
    impl FrameSink for Recording {
        fn present(&self, frame: Frame) -> Result<bool, MediaError> {
            let Frame::Picture(p) = frame else {
                panic!("software decoding gives pictures");
            };
            let mut seen = lock(&self.0);
            if seen.len() == self.1 {
                return Err(MediaError::Decoder("surface lost".into()));
            }
            seen.push(frame_index(&p));
            Ok(false)
        }
    }

    #[test]
    fn frames_go_to_a_given_sink_and_its_failure_fails_the_player() {
        let open_with = |sink: Arc<Recording>| {
            Player::open_with_sink(
                Box::new(MemorySource::new(stream(16, 8, STEP))),
                Box::new(OpenH264Decoder::new().expect("decoder")),
                PlayerOptions {
                    pacing: Pacing::Live,
                    on_frame: None,
                },
                sink,
            )
            .expect("open")
        };
        let sink = Arc::new(Recording(Mutex::default(), usize::MAX));
        let p = open_with(sink.clone());
        wait_for(&p, "end", |p| p.state() == PlayerState::Ended);
        assert_eq!(*lock(&sink.0), (0..16).collect::<Vec<_>>());
        assert_eq!(p.take_picture(), None, "pictures went to the sink");
        assert_eq!(p.stats().published, 16);

        let failing = Arc::new(Recording(Mutex::default(), 3));
        let p = open_with(failing.clone());
        wait_for(&p, "failure", |p| {
            matches!(p.state(), PlayerState::Failed(_))
        });
        assert_eq!(p.stats().published, 3);
        p.stop();
    }

    struct Broken;
    impl Source for Broken {
        fn next(&mut self, _: Duration) -> Result<Next, MediaError> {
            Err(MediaError::Source("connection reset".into()))
        }
    }

    #[test]
    fn source_failure_is_reported_and_stop_still_works() {
        let p = open(Broken, Pacing::Live);
        wait_for(&p, "failure", |p| {
            matches!(p.state(), PlayerState::Failed(_))
        });
        p.play();
        assert_eq!(
            p.state(),
            PlayerState::Failed(MediaError::Source("connection reset".into()))
        );
        p.stop();
    }
}
