//! A recording replayed from the DVR as a [`media::Source`] (121 replay
//! over its own connection, docs/protocol/archive.md). Seeking reopens the
//! replay at the new time, the recorder's verified seek mechanism.

use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use chrono::NaiveDateTime;
use media::{AccessUnit, MediaError, Next, Source};

use crate::client;
use crate::media::FrameReader;
use crate::msg::DvrTime;
use crate::Error;

/// Frames buffered ahead of the player. A full queue makes the reader wait
/// (TCP flow control slows the recorder); recorded frames are never dropped.
const QUEUE: usize = 64;

fn media_error(e: Error) -> MediaError {
    match e {
        Error::Io(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            MediaError::Timeout("replay".into())
        }
        Error::Io(e) => MediaError::Unreachable(format!("replay: {e}")),
        // Measured 2026-12-16 (archive.md "Replay sessions").
        Error::Ack { ack: 322, .. } => MediaError::Source(
            "the recorder is already playing back for another sign-in (for example the Swann \
             app); try again when it has finished"
                .into(),
        ),
        Error::Ack { ack: 1, .. } => MediaError::Source(
            "the recorder refused the replay; its sign-in may have expired".into(),
        ),
        other => MediaError::Source(format!("replay: {other}")),
    }
}

struct Worker {
    rx: Receiver<Result<AccessUnit, MediaError>>,
    stop: Arc<AtomicBool>,
    socket: Option<TcpStream>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(s) = self.socket.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub struct ReplaySource {
    control: Arc<Mutex<client::Session>>,
    channel_index: u32,
    start: NaiveDateTime,
    end: NaiveDateTime,
    worker: Option<Worker>,
}

fn to_dvr(t: NaiveDateTime) -> Result<DvrTime, MediaError> {
    use chrono::{Datelike, Timelike};
    let year =
        u16::try_from(t.year()).map_err(|_| MediaError::Source("year out of range".into()))?;
    Ok(DvrTime::new(
        year,
        t.month() as u8,
        t.day() as u8,
        t.hour() as u8,
        t.minute() as u8,
        t.second() as u8,
    ))
}

impl ReplaySource {
    /// Replay `channel_index` (0-based) over `[start, end]`, recorder wall
    /// clock, starting at `start`.
    pub fn open(
        control: Arc<Mutex<client::Session>>,
        channel_index: u32,
        start: NaiveDateTime,
        end: NaiveDateTime,
    ) -> Result<Self, MediaError> {
        let mut s = Self {
            control,
            channel_index,
            start,
            end,
            worker: None,
        };
        s.open_at(start)?;
        Ok(s)
    }

    pub fn duration(&self) -> Duration {
        (self.end - self.start).to_std().unwrap_or_default()
    }

    fn open_at(&mut self, from: NaiveDateTime) -> Result<(), MediaError> {
        if let Some(mut w) = self.worker.take() {
            w.shutdown();
        }
        let reader = self
            .control
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .open_replay(self.channel_index, to_dvr(from)?, to_dvr(self.end)?)
            .map_err(media_error)?;
        let mut reader = reader;
        let socket = reader.get_mut().try_clone().ok();
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        let base_us = self.start.and_utc().timestamp_micros();
        // Frames carry wall-clock µs; the end second is inclusive.
        let end_us = self.end.and_utc().timestamp_micros() + 1_000_000;
        let stop2 = stop.clone();
        let thread = std::thread::Builder::new()
            .name("replay".into())
            .spawn(move || pump(reader, tx, stop2, base_us, end_us))
            .map_err(|e| MediaError::Source(format!("spawn replay thread: {e}")))?;
        self.worker = Some(Worker {
            rx,
            stop,
            socket,
            thread: Some(thread),
        });
        Ok(())
    }
}

/// Queue `item`, waiting while the player is behind; false once stopped.
fn send(
    tx: &SyncSender<Result<AccessUnit, MediaError>>,
    stop: &AtomicBool,
    mut item: Result<AccessUnit, MediaError>,
) -> bool {
    loop {
        match tx.try_send(item) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(back)) => {
                if stop.load(Ordering::SeqCst) {
                    return false;
                }
                item = back;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn pump(
    mut reader: FrameReader<TcpStream>,
    tx: SyncSender<Result<AccessUnit, MediaError>>,
    stop: Arc<AtomicBool>,
    base_us: i64,
    end_us: i64,
) {
    let mut frames = 0u64;
    loop {
        match reader.next_frame() {
            Ok(Some(f)) => {
                let ts = i64::try_from(f.timestamp_us).unwrap_or(i64::MAX);
                // The recorder keeps streaming into the next record; stop at
                // the end of the requested range.
                if ts >= end_us {
                    if frames == 0 {
                        let _ = send(&tx, &stop, Err(MediaError::Unavailable));
                    }
                    return;
                }
                frames += 1;
                let offset = ts.saturating_sub(base_us);
                let unit = AccessUnit {
                    keyframe: f.kind == b'I' || media::h264::is_keyframe(&f.h264),
                    pts: Some(Duration::from_micros(u64::try_from(offset).unwrap_or(0))),
                    data: f.h264,
                };
                if !send(&tx, &stop, Ok(unit)) {
                    return;
                }
            }
            Ok(None) => {
                // The recorder ended the replay. With no frame at all, the
                // footage is gone (overwritten) or was never there.
                if frames == 0 {
                    let _ = send(&tx, &stop, Err(MediaError::Unavailable));
                }
                return;
            }
            Err(e) => {
                if !stop.load(Ordering::SeqCst) {
                    let _ = send(&tx, &stop, Err(media_error(e)));
                }
                return;
            }
        }
    }
}

impl Source for ReplaySource {
    fn next(&mut self, timeout: Duration) -> Result<Next, MediaError> {
        let Some(w) = &self.worker else {
            return Ok(Next::End);
        };
        match w.rx.recv_timeout(timeout) {
            Ok(Ok(u)) => Ok(Next::Unit(u)),
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Ok(Next::Pending),
            Err(RecvTimeoutError::Disconnected) => Ok(Next::End),
        }
    }

    fn can_seek(&self) -> bool {
        true
    }

    /// Reopen the replay at `to` from the recording's start (to the second,
    /// as the recorder seeks); the decoder starts at its first keyframe.
    fn seek(&mut self, to: Duration) -> Result<(), MediaError> {
        let total = self.duration();
        let to = chrono::Duration::from_std(to.min(total))
            .map_err(|_| MediaError::Source("seek out of range".into()))?;
        self.open_at(self.start + to)
    }
}

impl Drop for ReplaySource {
    fn drop(&mut self) {
        if let Some(mut w) = self.worker.take() {
            w.shutdown();
        }
    }
}
