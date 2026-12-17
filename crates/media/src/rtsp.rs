//! Live RTSP as a [`Source`]: retina (Digest auth, RTP over TCP) on a
//! dedicated thread, producing Annex-B access units.
//!
//! Credentials go to retina in-process and never into the URL, so they
//! cannot appear in URLs, logs or process arguments (design decision 6).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures::StreamExt;
use recorder_core::{Credentials, StreamDescriptor};
use retina::client::{PlayOptions, SessionOptions, SetupOptions, Transport};
use retina::codec::{CodecItem, ParametersRef};

use crate::{h264, AccessUnit, MediaError, Next, Source};

#[derive(Debug, Clone)]
pub struct RtspOptions {
    /// TCP connection to the RTSP port.
    pub connect_timeout: Duration,
    /// Each RTSP request, and the longest gap between video frames.
    pub read_timeout: Duration,
    /// Access units buffered for the player; on overflow the source drops
    /// frames up to the next keyframe.
    pub queue: usize,
}

impl Default for RtspOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(5),
            read_timeout: Duration::from_secs(15),
            queue: 64,
        }
    }
}

type Item = Result<AccessUnit, MediaError>;

pub struct RtspSource {
    rx: Receiver<Item>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
}

impl RtspSource {
    /// Start connecting; failures arrive as the error of [`Source::next`].
    pub fn open(
        stream: &StreamDescriptor,
        creds: &Credentials,
        options: RtspOptions,
    ) -> Result<Self, MediaError> {
        let url = url::Url::parse(&format!(
            "rtsp://{}:{}{}",
            stream.host, stream.port, stream.path
        ))
        .map_err(|e| MediaError::Source(format!("bad stream address: {e}")))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(MediaError::Source(
                "credentials must not be part of the stream address".into(),
            ));
        }
        let (tx, rx) = mpsc::sync_channel(options.queue.max(1));
        let stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker = Worker {
            host: stream.host.clone(),
            port: stream.port,
            url,
            creds: creds.clone(),
            options,
            tx,
            stop: stop.clone(),
            dropped: dropped.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("rtsp-source".into())
            .spawn(move || worker.run())
            .map_err(|e| MediaError::Source(format!("spawn RTSP thread: {e}")))?;
        Ok(Self {
            rx,
            stop,
            thread: Some(thread),
            dropped,
        })
    }

    /// Access units dropped because the player fell behind.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Source for RtspSource {
    fn next(&mut self, timeout: Duration) -> Result<Next, MediaError> {
        match self.rx.recv_timeout(timeout) {
            Ok(Ok(u)) => Ok(Next::Unit(u)),
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Ok(Next::Pending),
            Err(RecvTimeoutError::Disconnected) => Ok(Next::End),
        }
    }
}

impl Drop for RtspSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// retina's errors are opaque; RTSP status codes appear in their text.
fn classify(step: &str, e: &retina::Error) -> MediaError {
    let text = e.to_string();
    if text.contains("401") {
        MediaError::Unauthorized
    } else if text.contains("403") {
        MediaError::Forbidden
    } else {
        MediaError::Source(format!("{step}: {text}"))
    }
}

fn stopped() -> MediaError {
    MediaError::Source("stopped".into())
}

/// How often the worker checks for stop while waiting.
const POLL: Duration = Duration::from_millis(100);

struct Worker {
    host: String,
    port: u16,
    url: url::Url,
    creds: Credentials,
    options: RtspOptions,
    tx: SyncSender<Item>,
    stop: Arc<AtomicBool>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
}

impl Worker {
    fn run(self) {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                let _ = self
                    .tx
                    .send(Err(MediaError::Source(format!("runtime: {e}"))));
                return;
            }
        };
        if let Err(e) = rt.block_on(self.stream()) {
            if !self.stop.load(Ordering::Relaxed) {
                let _ = self.tx.send(Err(e));
            }
        }
    }

    /// Resolves once stop is requested.
    async fn stopped(&self) {
        while !self.stop.load(Ordering::Relaxed) {
            tokio::time::sleep(POLL).await;
        }
    }

    /// Run `f` with a time limit, abandoning it as soon as stop is requested.
    async fn bounded<T>(
        &self,
        limit: Duration,
        f: impl std::future::Future<Output = T>,
    ) -> Result<Option<T>, ()> {
        let f = std::pin::pin!(tokio::time::timeout(limit, f));
        let stop = std::pin::pin!(self.stopped());
        match futures::future::select(f, stop).await {
            futures::future::Either::Left((Ok(v), _)) => Ok(Some(v)),
            futures::future::Either::Left((Err(_), _)) => Ok(None),
            futures::future::Either::Right(_) => Err(()),
        }
    }

    async fn timed<T>(
        &self,
        step: &str,
        f: impl std::future::Future<Output = Result<T, retina::Error>>,
    ) -> Result<T, MediaError> {
        match self.bounded(self.options.read_timeout, f).await {
            Ok(Some(r)) => r.map_err(|e| classify(step, &e)),
            Ok(None) => Err(MediaError::Timeout(format!("RTSP {step}"))),
            Err(()) => Err(stopped()),
        }
    }

    async fn stream(&self) -> Result<(), MediaError> {
        // retina has no connect timeout of its own: check the port first so
        // an unreachable recorder fails within the connect timeout.
        let addr = (self.host.as_str(), self.port);
        let connect = tokio::net::TcpStream::connect(addr);
        match self.bounded(self.options.connect_timeout, connect).await {
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => return Err(MediaError::Unreachable(format!("RTSP port: {e}"))),
            Ok(None) => return Err(MediaError::Timeout("RTSP connect".into())),
            Err(()) => return Err(stopped()),
        }
        let opts = SessionOptions::default()
            .creds(Some(retina::client::Credentials {
                username: self.creds.username.clone(),
                password: self.creds.expose_password().to_string(),
            }))
            .user_agent("swann-dvr-viewer".into());
        let mut session = self
            .timed(
                "DESCRIBE",
                retina::client::Session::describe(self.url.clone(), opts),
            )
            .await?;
        let video = session
            .streams()
            .iter()
            .position(|s| s.media() == "video" && s.encoding_name() == "h264")
            .ok_or_else(|| MediaError::Source("the stream has no H.264 video".into()))?;
        self.timed(
            "SETUP",
            session.setup(
                video,
                SetupOptions::default().transport(Transport::Tcp(Default::default())),
            ),
        )
        .await?;
        let playing = self
            .timed("PLAY", session.play(PlayOptions::default()))
            .await?;
        let mut demuxed = playing.demuxed().map_err(|e| classify("demux", &e))?;

        let mut config = Vec::new();
        let mut first_ts: Option<i64> = None;
        let mut need_keyframe = true;
        let mut last_frame = Instant::now();
        while !self.stop.load(Ordering::Relaxed) {
            let item = match tokio::time::timeout(POLL, demuxed.next()).await {
                Err(_) => {
                    if last_frame.elapsed() > self.options.read_timeout {
                        return Err(MediaError::Timeout(format!(
                            "no video for {} s",
                            self.options.read_timeout.as_secs()
                        )));
                    }
                    continue;
                }
                Ok(None) => return Ok(()),
                Ok(Some(i)) => i.map_err(|e| classify("stream", &e))?,
            };
            let CodecItem::VideoFrame(f) = item else {
                continue;
            };
            last_frame = Instant::now();
            if f.has_new_parameters() || config.is_empty() {
                if let Some(ParametersRef::Video(v)) = demuxed.streams()[video].parameters() {
                    config = h264::avcc_config_to_annexb(v.extra_data());
                }
            }
            let keyframe = f.is_random_access_point();
            if need_keyframe && !keyframe {
                continue;
            }
            let mut data = Vec::with_capacity(config.len() + f.data().len() + 16);
            if keyframe {
                data.extend_from_slice(&config);
            }
            h264::avcc_to_annexb(f.data(), &mut data);
            let ts = f.timestamp();
            let base = *first_ts.get_or_insert(ts.timestamp());
            let ticks = ts.timestamp().saturating_sub(base);
            // Media time from the first frame; `None` if the clock went back.
            let pts = u64::try_from(ticks).ok().map(|t| {
                let rate = u64::from(ts.clock_rate().get());
                Duration::from_secs(t / rate)
                    + Duration::from_nanos((t % rate) * 1_000_000_000 / rate)
            });
            match self.tx.try_send(Ok(AccessUnit {
                data,
                keyframe,
                pts,
            })) {
                Ok(()) => need_keyframe = false,
                Err(TrySendError::Full(_)) => {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                    need_keyframe = true;
                }
                Err(TrySendError::Disconnected(_)) => return Ok(()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(port: u16, path: &str) -> StreamDescriptor {
        StreamDescriptor {
            host: "127.0.0.1".into(),
            port,
            path: path.into(),
        }
    }

    fn first_error(mut s: RtspSource) -> MediaError {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline, "no error reported");
            match s.next(Duration::from_millis(100)) {
                Err(e) => return e,
                Ok(Next::Pending) => continue,
                Ok(other) => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn closed_port_is_unreachable() {
        // Bind then drop to get a port that refuses connections.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .expect("port");
        let s = RtspSource::open(
            &desc(port, "/ch01/1"),
            &Credentials::new("u", "p"),
            RtspOptions::default(),
        )
        .expect("open");
        assert!(matches!(first_error(s), MediaError::Unreachable(_)));
    }

    #[test]
    fn silent_server_times_out() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let opts = RtspOptions {
            read_timeout: Duration::from_millis(300),
            ..Default::default()
        };
        let s = RtspSource::open(&desc(port, "/ch01/1"), &Credentials::new("u", "p"), opts)
            .expect("open");
        let t = Instant::now();
        assert!(matches!(first_error(s), MediaError::Timeout(_)));
        assert!(t.elapsed() < Duration::from_secs(5));
        drop(listener);
    }

    #[test]
    fn credentials_in_the_address_are_refused() {
        let d = StreamDescriptor {
            host: "admin:pw@127.0.0.1".into(),
            port: 554,
            path: "/ch01/1".into(),
        };
        assert!(RtspSource::open(&d, &Credentials::new("u", "p"), RtspOptions::default()).is_err());
    }

    #[test]
    fn dropping_stops_the_worker_promptly() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let s = RtspSource::open(
            &desc(port, "/ch01/1"),
            &Credentials::new("u", "p"),
            RtspOptions::default(),
        )
        .expect("open");
        // The silent server leaves the worker waiting on DESCRIBE.
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        drop(s);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        drop(listener);
    }
}
