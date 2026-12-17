//! The search planner against the labelled mock backend (task 7.1).

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, TimeZone, Utc};
use recorder_core::backend::{RecorderBackend, Result as BResult};
use recorder_core::planner::{run, CancelToken, PlannerConfig};
use recorder_core::search::SearchStatus;
use recorder_core::time::RecorderClock;
use recorder_core::*;
use test_support::{generate_recordings, MockBackend, MockSession};

fn t0() -> Timestamp {
    Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
        .single()
        .expect("t0")
}
fn chans(n: u8) -> Vec<ChannelId> {
    (1..=n).filter_map(ChannelId::new).collect()
}
fn clock() -> RecorderClock {
    RecorderClock::from_name("Europe/London").expect("tz")
}
/// Three days, a 40-minute recording every hour on CH1–CH4, starting at
/// 23:40 so some recordings cross midnight.
fn backend(page: usize) -> MockBackend {
    let start = t0() - ChronoDuration::minutes(20);
    MockBackend::new(
        MockBackend::default_channels(),
        generate_recordings(
            &chans(4),
            start,
            ChronoDuration::hours(1),
            ChronoDuration::minutes(40),
            72,
        ),
    )
    .with_page_size(page)
}
fn query() -> RecordingQuery {
    RecordingQuery {
        channels: chans(4),
        start: t0(),
        end: t0() + ChronoDuration::days(3),
        kind: None,
    }
}

type Sleeps = Arc<Mutex<Vec<Duration>>>;

fn sleeper(log: &Sleeps) -> impl Fn(Duration) -> std::future::Ready<()> + '_ {
    move |d| {
        log.lock().expect("lock").push(d);
        std::future::ready(())
    }
}

#[tokio::test]
async fn multi_day_search_with_paging_is_complete_and_deduplicated() {
    let b = backend(7);
    let log = Sleeps::default();
    let mut progress = 0;
    let r = run(
        &b,
        &MockSession,
        &query(),
        &clock(),
        &PlannerConfig::default(),
        &CancelToken::new(),
        sleeper(&log),
        |_| progress += 1,
    )
    .await
    .expect("search");
    assert_eq!(r.status(), SearchStatus::Complete);
    // 72 per channel from 23:40 the day before; all overlap the 3 days.
    assert_eq!(r.len(), 4 * 72, "recordings across midnight counted once");
    assert_eq!(progress, 4 * 3, "incremental progress per branch");
    assert!(log.lock().expect("lock").is_empty(), "no retries needed");
}

#[tokio::test]
async fn transient_failures_are_retried_with_backoff() {
    let b = backend(100);
    b.faults.lock().expect("lock").search_failures = [
        BackendError::Timeout("slow".into()),
        BackendError::Unreachable("reset".into()),
    ]
    .into();
    let log = Sleeps::default();
    let r = run(
        &b,
        &MockSession,
        &query(),
        &clock(),
        &PlannerConfig::default(),
        &CancelToken::new(),
        sleeper(&log),
        |_| {},
    )
    .await
    .expect("search");
    assert_eq!(r.status(), SearchStatus::Complete);
    assert_eq!(
        *log.lock().expect("lock"),
        [Duration::from_secs(1), Duration::from_secs(2)]
    );
    assert_eq!(b.search_calls(), 12 + 2);
}

#[tokio::test]
async fn a_branch_that_keeps_failing_makes_the_result_partial() {
    let b = backend(100);
    b.faults.lock().expect("lock").search_failures =
        std::iter::repeat_n(BackendError::Timeout("down".into()), 3).collect();
    let log = Sleeps::default();
    let r = run(
        &b,
        &MockSession,
        &query(),
        &clock(),
        &PlannerConfig {
            concurrency: 1,
            ..Default::default()
        },
        &CancelToken::new(),
        sleeper(&log),
        |_| {},
    )
    .await
    .expect("search");
    match r.status() {
        SearchStatus::Partial(reasons) => {
            assert_eq!(reasons.len(), 1);
            assert!(
                reasons[0].contains("CH1") && reasons[0].contains("down"),
                "{reasons:?}"
            );
        }
        other => panic!("expected partial, got {other:?}"),
    }
    // The failed branch is CH1's newest day; its 23:40 recording from the
    // evening before is still found by the previous day's window.
    assert_eq!(r.len(), 4 * 72 - 23, "the other branches' results are kept");
}

#[tokio::test]
async fn auth_errors_stop_the_whole_search() {
    let b = backend(100);
    b.faults.lock().expect("lock").fail_next_search = Some(BackendError::InvalidCredentials);
    let log = Sleeps::default();
    let r = run(
        &b,
        &MockSession,
        &query(),
        &clock(),
        &PlannerConfig {
            concurrency: 1,
            ..Default::default()
        },
        &CancelToken::new(),
        sleeper(&log),
        |_| {},
    )
    .await;
    assert_eq!(r.err(), Some(BackendError::InvalidCredentials));
    assert_eq!(b.search_calls(), 1, "no retry, no further branches");
}

#[tokio::test]
async fn cancel_stops_further_queries_and_marks_partial() {
    let b = backend(5);
    let cancel = CancelToken::new();
    let log = Sleeps::default();
    let calls_at_cancel = Mutex::new(None);
    let r = run(
        &b,
        &MockSession,
        &query(),
        &clock(),
        &PlannerConfig::default(),
        &cancel,
        sleeper(&log),
        |res| {
            if calls_at_cancel.lock().expect("lock").is_none() {
                cancel.cancel();
                *calls_at_cancel.lock().expect("lock") = Some((b.search_calls(), res.len()));
            }
        },
    )
    .await
    .expect("search");
    let (calls, len) = calls_at_cancel.lock().expect("lock").expect("cancelled");
    assert_eq!(b.search_calls(), calls, "no query after cancel");
    assert!(
        matches!(r.status(), SearchStatus::Partial(ref v) if v.contains(&"cancelled".to_string()))
    );
    assert!(r.len() >= len && r.len() < 4 * 72);
}

/// Yields once mid-request so concurrent branches really overlap.
struct YieldOnce(bool);
impl Future for YieldOnce {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

struct Overlapping {
    inner: MockBackend,
    in_flight: AtomicUsize,
    max: AtomicUsize,
}

#[async_trait]
impl RecorderBackend for Overlapping {
    type Session = MockSession;
    async fn connect(&self, c: &ConnectionConfig, cr: &Credentials) -> BResult<MockSession> {
        self.inner.connect(c, cr).await
    }
    async fn get_capabilities(&self, s: &MockSession) -> BResult<Capabilities> {
        self.inner.get_capabilities(s).await
    }
    async fn list_channels(&self, s: &MockSession) -> BResult<Vec<Channel>> {
        self.inner.list_channels(s).await
    }
    async fn open_live_stream(
        &self,
        s: &MockSession,
        c: ChannelId,
        q: StreamQuality,
    ) -> BResult<LiveSource> {
        self.inner.open_live_stream(s, c, q).await
    }
    async fn close_live_stream(&self, s: &MockSession, h: SessionHandle) -> BResult<()> {
        self.inner.close_live_stream(s, h).await
    }
    async fn get_archive_bounds(&self, s: &MockSession) -> BResult<Option<TimeRange>> {
        self.inner.get_archive_bounds(s).await
    }
    async fn search_recordings(
        &self,
        s: &MockSession,
        q: &RecordingQuery,
        c: Option<OpaqueCursor>,
    ) -> BResult<RecordingPage> {
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max.fetch_max(now, Ordering::SeqCst);
        YieldOnce(false).await;
        let r = self.inner.search_recordings(s, q, c).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        r
    }
    async fn open_recording(
        &self,
        s: &MockSession,
        id: &RecordingId,
        o: Duration,
    ) -> BResult<PlaybackSource> {
        self.inner.open_recording(s, id, o).await
    }
    async fn close_recording(&self, s: &MockSession, h: SessionHandle) -> BResult<()> {
        self.inner.close_recording(s, h).await
    }
    async fn disconnect(&self, s: MockSession) -> BResult<()> {
        self.inner.disconnect(s).await
    }
}

#[tokio::test]
async fn concurrency_is_limited_to_two() {
    for (asked, allowed) in [(1, 1), (2, 2), (8, 2), (0, 1)] {
        let b = Overlapping {
            inner: backend(100),
            in_flight: AtomicUsize::new(0),
            max: AtomicUsize::new(0),
        };
        let log = Sleeps::default();
        let cfg = PlannerConfig {
            concurrency: asked,
            ..Default::default()
        };
        let r = run(
            &b,
            &MockSession,
            &query(),
            &clock(),
            &cfg,
            &CancelToken::new(),
            sleeper(&log),
            |_| {},
        )
        .await
        .expect("search");
        assert_eq!(r.status(), SearchStatus::Complete);
        assert_eq!(b.max.load(Ordering::SeqCst), allowed, "asked for {asked}");
    }
}

mod all_retained {
    use recorder_core::planner::{all_retained, AllRetained};

    use super::*;

    async fn whole_archive(b: &MockBackend, now: Timestamp) -> RecordingQuery {
        match all_retained(b, &MockSession, chans(4), now)
            .await
            .expect("bounds")
        {
            AllRetained::Query(q) => q,
            AllRetained::NeedsRange(why) => panic!("expected bounds: {why}"),
        }
    }

    #[tokio::test]
    async fn known_bounds_search_the_whole_archive() {
        let b = backend(10);
        let q = whole_archive(&b, t0() + ChronoDuration::days(3)).await;
        let log = Sleeps::default();
        let mut seen = Vec::new();
        let r = run(
            &b,
            &MockSession,
            &q,
            &clock(),
            &PlannerConfig::default(),
            &CancelToken::new(),
            sleeper(&log),
            |res| seen.push(res.len()),
        )
        .await
        .expect("search");
        assert_eq!(r.status(), SearchStatus::Complete);
        assert_eq!(r.len(), 4 * 72);
        assert!(
            seen.windows(2).all(|w| w[0] <= w[1]) && seen.len() > 1,
            "results arrive incrementally"
        );
    }

    #[tokio::test]
    async fn a_recorder_clock_ahead_of_the_pc_is_still_covered() {
        let b = backend(100);
        // PC clock a day behind the last recording.
        let q = whole_archive(&b, t0() + ChronoDuration::days(1)).await;
        assert!(
            q.end > t0() + ChronoDuration::days(2),
            "runs to the recorder's last recording"
        );
    }

    #[tokio::test]
    async fn unknown_bounds_require_a_date_range() {
        let b = MockBackend::new(MockBackend::default_channels(), Vec::new());
        match all_retained(&b, &MockSession, chans(4), t0())
            .await
            .expect("ok")
        {
            AllRetained::NeedsRange(why) => assert!(why.contains("date range"), "{why}"),
            other => panic!("expected NeedsRange, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn completeness_is_never_shown_after_cancel_or_failure() {
        let now = t0() + ChronoDuration::days(3);
        for stop_after in 1..=12 {
            let b = backend(10);
            let q = whole_archive(&b, now).await;
            let cancel = CancelToken::new();
            let log = Sleeps::default();
            let mut n = 0;
            let r = run(
                &b,
                &MockSession,
                &q,
                &clock(),
                &PlannerConfig::default(),
                &cancel,
                sleeper(&log),
                |res| {
                    n += 1;
                    assert_ne!(
                        res.status(),
                        SearchStatus::Complete,
                        "complete before the end"
                    );
                    if n == stop_after {
                        cancel.cancel();
                    }
                },
            )
            .await
            .expect("search");
            assert!(
                matches!(r.status(), SearchStatus::Partial(_)),
                "cancel after {stop_after}: {:?}",
                r.status()
            );
        }
        let b = backend(10);
        let q = whole_archive(&b, now).await;
        b.faults.lock().expect("lock").search_failures =
            std::iter::repeat_n(BackendError::Protocol("bad reply".into()), 1).collect();
        let log = Sleeps::default();
        let r = run(
            &b,
            &MockSession,
            &q,
            &clock(),
            &PlannerConfig::default(),
            &CancelToken::new(),
            sleeper(&log),
            |_| {},
        )
        .await
        .expect("search");
        assert!(
            matches!(r.status(), SearchStatus::Partial(_)),
            "failure: {:?}",
            r.status()
        );
    }
}
