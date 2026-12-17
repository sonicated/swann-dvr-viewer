//! Synthetic, clearly labelled mock backend and fixtures for tests and UI work.
//!
//! Every `Capabilities` it reports has `is_mock = true` and model
//! [`MOCK_LABEL`]; the UI must show a persistent marker when it is active.
//! Nothing here represents real recorder behavior.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use chrono::Duration;
use recorder_core::backend::Result;
use recorder_core::*;

pub const MOCK_LABEL: &str = "MOCK (synthetic data)";

/// Faults that tests can inject.
#[derive(Debug, Default)]
pub struct Faults {
    /// Returned (once) by the next `search_recordings` call.
    pub fail_next_search: Option<BackendError>,
    /// Returned by successive `search_recordings` calls, one each, after
    /// `fail_next_search`.
    pub search_failures: std::collections::VecDeque<BackendError>,
    /// Returned by `connect`.
    pub connect_error: Option<BackendError>,
    /// When set, `search_recordings` echoes the incoming cursor back.
    pub repeat_cursor: bool,
    /// Recordings that report as overwritten/unavailable when opened.
    pub unavailable: HashSet<RecordingId>,
    /// Replaces the capabilities reported (still marked as mock).
    pub capabilities: Option<Capabilities>,
    /// Returned by `open_live_stream`.
    pub live_error: Option<BackendError>,
}

pub struct MockBackend {
    pub channels: Vec<Channel>,
    pub recordings: Vec<Recording>,
    pub page_size: usize,
    pub archive_bounds: Option<TimeRange>,
    pub faults: Mutex<Faults>,
    next_handle: AtomicU64,
    open_sessions: Mutex<HashSet<SessionHandle>>,
    search_calls: AtomicU64,
}

pub struct MockSession;

impl MockBackend {
    pub fn new(channels: Vec<Channel>, mut recordings: Vec<Recording>) -> Self {
        recordings
            .sort_by(|a, b| (a.start, a.channel_id, &a.id).cmp(&(b.start, b.channel_id, &b.id)));
        let archive_bounds = match (
            recordings.first(),
            recordings.iter().map(Recording::effective_end).max(),
        ) {
            (Some(f), Some(end)) => Some(TimeRange {
                start: f.start,
                end,
            }),
            _ => None,
        };
        Self {
            channels,
            recordings,
            page_size: 100,
            archive_bounds,
            faults: Mutex::new(Faults::default()),
            next_handle: AtomicU64::new(1),
            open_sessions: Mutex::new(HashSet::new()),
            search_calls: AtomicU64::new(0),
        }
    }

    pub fn with_page_size(mut self, n: usize) -> Self {
        self.page_size = n.max(1);
        self
    }

    /// Four active cameras on channels 1-4; 5-8 present but unavailable.
    pub fn default_channels() -> Vec<Channel> {
        ChannelId::all()
            .map(|id| Channel {
                id,
                name: format!("Camera {}", id.get()),
                available: Some(id.get() <= 4),
            })
            .collect()
    }

    /// `search_recordings` calls so far (cancellation and retry checks).
    pub fn search_calls(&self) -> u64 {
        self.search_calls.load(Ordering::SeqCst)
    }

    /// Number of live/playback sessions currently open (leak checks).
    pub fn open_session_count(&self) -> usize {
        self.open_sessions.lock().map(|s| s.len()).unwrap_or(0)
    }

    fn new_handle(&self) -> SessionHandle {
        let h = SessionHandle(self.next_handle.fetch_add(1, Ordering::Relaxed));
        if let Ok(mut s) = self.open_sessions.lock() {
            s.insert(h);
        }
        h
    }

    fn close_handle(&self, h: SessionHandle) {
        if let Ok(mut s) = self.open_sessions.lock() {
            s.remove(&h);
        }
    }

    fn faults(&self) -> std::sync::MutexGuard<'_, Faults> {
        self.faults.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Deterministically generate recordings for `channels` from `start`, one every
/// `every`, each `len` long, `count` per channel. Kinds rotate.
pub fn generate_recordings(
    channels: &[ChannelId],
    start: Timestamp,
    every: Duration,
    len: Duration,
    count: usize,
) -> Vec<Recording> {
    const KINDS: [RecordingKind; 4] = [
        RecordingKind::Motion,
        RecordingKind::Continuous,
        RecordingKind::Manual,
        RecordingKind::Unknown,
    ];
    let mut out = Vec::with_capacity(channels.len().saturating_mul(count));
    for &ch in channels {
        for i in 0..count {
            let s = start + every * i as i32;
            out.push(Recording {
                id: RecordingId(format!("mock-{}-{i}", ch.get())),
                channel_id: ch,
                start: s,
                end: Some(s + len),
                kind: KINDS[i % KINDS.len()],
                duration: len.to_std().ok(),
                source_locator: format!("mock://{}/{i}", ch.get()),
            });
        }
    }
    out
}

#[async_trait]
impl RecorderBackend for MockBackend {
    type Session = MockSession;

    async fn connect(&self, _c: &ConnectionConfig, _cr: &Credentials) -> Result<MockSession> {
        match self.faults().connect_error.clone() {
            Some(e) => Err(e),
            None => Ok(MockSession),
        }
    }

    async fn get_capabilities(&self, _s: &MockSession) -> Result<Capabilities> {
        if let Some(c) = self.faults().capabilities.clone() {
            return Ok(Capabilities {
                is_mock: true,
                model: Some(MOCK_LABEL.into()),
                ..c
            });
        }
        Ok(Capabilities {
            model: Some(MOCK_LABEL.into()),
            firmware: Some("mock".into()),
            live: true,
            archive_search: true,
            replay: true,
            seek: true,
            archive_bounds: self.archive_bounds.is_some(),
            event_kinds: true,
            verified_live_streams: vec![StreamQuality::Main, StreamQuality::Sub],
            is_mock: true,
            notes: vec!["Synthetic mock backend: not real recorder data".into()],
        })
    }

    async fn list_channels(&self, _s: &MockSession) -> Result<Vec<Channel>> {
        Ok(self.channels.clone())
    }

    async fn open_live_stream(
        &self,
        _s: &MockSession,
        ch: ChannelId,
        q: StreamQuality,
    ) -> Result<LiveSource> {
        if let Some(e) = self.faults().live_error.clone() {
            return Err(e);
        }
        match self.channels.iter().find(|c| c.id == ch) {
            Some(c) if c.available != Some(false) => {}
            _ => return Err(BackendError::Unreachable(format!("{ch} has no camera"))),
        }
        let stream = if q == StreamQuality::Main { 0 } else { 1 };
        Ok(LiveSource {
            descriptor: StreamDescriptor {
                host: "mock".into(),
                port: 0,
                path: format!("/{}/{stream}", ch.rtsp_segment()),
            },
            channel_id: ch,
            quality: q,
            handle: self.new_handle(),
        })
    }

    async fn close_live_stream(&self, _s: &MockSession, h: SessionHandle) -> Result<()> {
        self.close_handle(h);
        Ok(())
    }

    async fn get_archive_bounds(&self, _s: &MockSession) -> Result<Option<TimeRange>> {
        Ok(self.archive_bounds)
    }

    async fn search_recordings(
        &self,
        _s: &MockSession,
        q: &RecordingQuery,
        cursor: Option<OpaqueCursor>,
    ) -> Result<RecordingPage> {
        self.search_calls.fetch_add(1, Ordering::SeqCst);
        let repeat = {
            let mut f = self.faults();
            if let Some(e) = f.fail_next_search.take() {
                return Err(e);
            }
            if let Some(e) = f.search_failures.pop_front() {
                return Err(e);
            }
            f.repeat_cursor
        };
        if q.start >= q.end {
            return Err(BackendError::Protocol(
                "empty or inverted time range".into(),
            ));
        }
        let offset = match &cursor {
            None => 0,
            Some(c) => {
                c.0.parse::<usize>()
                    .map_err(|_| BackendError::Protocol("bad cursor".into()))?
            }
        };
        // Overlap semantics: [rec.start, rec.end) intersects [q.start, q.end).
        let matching: Vec<&Recording> = self
            .recordings
            .iter()
            .filter(|r| q.channels.contains(&r.channel_id))
            .filter(|r| q.kind.is_none_or(|k| k == r.kind))
            .filter(|r| r.start < q.end && (r.effective_end() > q.start || r.start >= q.start))
            .collect();
        let items: Vec<Recording> = matching
            .iter()
            .skip(offset)
            .take(self.page_size)
            .map(|r| (*r).clone())
            .collect();
        let next = offset.saturating_add(items.len());
        let next_cursor = if repeat {
            cursor.or(Some(OpaqueCursor("0".into())))
        } else {
            (next < matching.len()).then(|| OpaqueCursor(next.to_string()))
        };
        Ok(RecordingPage {
            items,
            next_cursor,
            completeness: Completeness::Complete,
        })
    }

    async fn open_recording(
        &self,
        _s: &MockSession,
        id: &RecordingId,
        _off: StdDuration,
    ) -> Result<PlaybackSource> {
        if self.faults().unavailable.contains(id) {
            return Err(BackendError::RecordingUnavailable);
        }
        if !self.recordings.iter().any(|r| &r.id == id) {
            return Err(BackendError::RecordingUnavailable);
        }
        Ok(PlaybackSource::Replay {
            descriptor: StreamDescriptor {
                host: "mock".into(),
                port: 0,
                path: format!("/replay/{}", id.0),
            },
            handle: self.new_handle(),
        })
    }

    async fn close_recording(&self, _s: &MockSession, h: SessionHandle) -> Result<()> {
        self.close_handle(h);
        Ok(())
    }

    async fn disconnect(&self, _s: MockSession) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn t0() -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .single()
            .expect("t0")
    }
    fn chans(n: u8) -> Vec<ChannelId> {
        (1..=n).filter_map(ChannelId::new).collect()
    }
    fn creds() -> Credentials {
        Credentials::new("u", "p")
    }

    fn big_backend() -> MockBackend {
        // 4 channels x 2,600 = 10,400 recordings, one every 10 min, 5 min long.
        let recs = generate_recordings(
            &chans(4),
            t0(),
            Duration::minutes(10),
            Duration::minutes(5),
            2_600,
        );
        MockBackend::new(MockBackend::default_channels(), recs).with_page_size(250)
    }

    async fn collect_all(b: &MockBackend, q: &RecordingQuery) -> Vec<Recording> {
        let s = b
            .connect(&ConnectionConfig::default(), &creds())
            .await
            .expect("connect");
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let page = b.search_recordings(&s, q, cursor).await.expect("page");
            out.extend(page.items);
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        out
    }

    #[tokio::test]
    async fn reports_itself_as_mock() {
        let b = big_backend();
        let s = b
            .connect(&ConnectionConfig::default(), &creds())
            .await
            .expect("connect");
        let caps = b.get_capabilities(&s).await.expect("caps");
        assert!(caps.is_mock);
        assert_eq!(caps.model.as_deref(), Some(MOCK_LABEL));
    }

    #[tokio::test]
    async fn pages_through_more_than_10k_recordings() {
        let b = big_backend();
        assert!(b.recordings.len() >= 10_000);
        let q = RecordingQuery {
            channels: chans(4),
            start: t0(),
            end: t0() + Duration::days(30),
            kind: None,
        };
        let all = collect_all(&b, &q).await;
        assert_eq!(all.len(), b.recordings.len());
        let ids: HashSet<_> = all.iter().map(|r| r.id.clone()).collect();
        assert_eq!(ids.len(), all.len(), "no duplicates across pages");
    }

    #[tokio::test]
    async fn filters_channels_and_kind() {
        let b = big_backend();
        let ch2 = ChannelId::new(2).expect("ch");
        let q = RecordingQuery {
            channels: vec![ch2],
            start: t0(),
            end: t0() + Duration::days(1),
            kind: Some(RecordingKind::Motion),
        };
        let all = collect_all(&b, &q).await;
        assert!(!all.is_empty());
        assert!(all
            .iter()
            .all(|r| r.channel_id == ch2 && r.kind == RecordingKind::Motion));
    }

    #[tokio::test]
    async fn injected_faults() {
        let b = big_backend();
        let s = b
            .connect(&ConnectionConfig::default(), &creds())
            .await
            .expect("connect");
        let q = RecordingQuery {
            channels: chans(1),
            start: t0(),
            end: t0() + Duration::days(1),
            kind: None,
        };

        b.faults.lock().expect("lock").fail_next_search = Some(BackendError::Timeout("x".into()));
        assert_eq!(
            b.search_recordings(&s, &q, None).await,
            Err(BackendError::Timeout("x".into()))
        );
        assert!(
            b.search_recordings(&s, &q, None).await.is_ok(),
            "fault fires once"
        );

        b.faults.lock().expect("lock").repeat_cursor = true;
        let c = Some(OpaqueCursor("0".into()));
        let p = b.search_recordings(&s, &q, c.clone()).await.expect("page");
        assert_eq!(p.next_cursor, c);

        let id = RecordingId("mock-1-0".into());
        b.faults
            .lock()
            .expect("lock")
            .unavailable
            .insert(id.clone());
        assert_eq!(
            b.open_recording(&s, &id, StdDuration::ZERO).await,
            Err(BackendError::RecordingUnavailable)
        );

        b.faults.lock().expect("lock").connect_error = Some(BackendError::InvalidCredentials);
        assert!(b
            .connect(&ConnectionConfig::default(), &creds())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn session_handles_are_tracked() {
        let b = big_backend();
        let s = b
            .connect(&ConnectionConfig::default(), &creds())
            .await
            .expect("connect");
        let ch1 = ChannelId::new(1).expect("ch");
        let live = b
            .open_live_stream(&s, ch1, StreamQuality::Sub)
            .await
            .expect("live");
        assert_eq!(b.open_session_count(), 1);
        b.close_live_stream(&s, live.handle).await.expect("close");
        assert_eq!(b.open_session_count(), 0);
        // Channel 5 has no camera in the default layout.
        let ch5 = ChannelId::new(5).expect("ch");
        assert!(b
            .open_live_stream(&s, ch5, StreamQuality::Sub)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn empty_archive_has_no_bounds() {
        let b = MockBackend::new(MockBackend::default_channels(), vec![]);
        let s = b
            .connect(&ConnectionConfig::default(), &creds())
            .await
            .expect("connect");
        assert_eq!(b.get_archive_bounds(&s).await.expect("bounds"), None);
    }
}
