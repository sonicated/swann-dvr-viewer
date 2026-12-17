//! Runs searches off the UI thread: sign in, plan, stream progress back.

use std::sync::mpsc::Sender;
use std::sync::Arc;

use chrono::NaiveDate;
use recorder_core::backend::RecorderBackend;
use recorder_core::planner::{self, AllRetained, CancelToken, PlannerConfig};
use recorder_core::search::SearchResults;
use recorder_core::time::RecorderClock;
use recorder_core::{
    BackendError, ChannelId, ConnectionConfig, Credentials, Recording, RecordingKind,
    RecordingQuery, Timestamp,
};

use crate::Wake;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickRange {
    Today,
    Yesterday,
    Last7Days,
    Last30Days,
    AllRetained,
    /// The From/To dates in the filter panel.
    Custom,
}

impl QuickRange {
    pub const ALL: [QuickRange; 6] = [
        Self::Today,
        Self::Yesterday,
        Self::Last7Days,
        Self::Last30Days,
        Self::AllRetained,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::Last7Days => "Last 7 days",
            Self::Last30Days => "Last 30 days",
            Self::AllRetained => "All retained footage",
            Self::Custom => "Date range",
        }
    }
}

/// The filter panel's state; it survives tab switches with the view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    pub channels: Vec<ChannelId>,
    pub range: QuickRange,
    /// Inclusive local dates for [`QuickRange::Custom`].
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// Only offered when the recorder reports recording types.
    pub kind: Option<RecordingKind>,
}

impl Filters {
    /// Default search: today, all selected cameras (spec).
    pub fn new(channels: Vec<ChannelId>, today: NaiveDate) -> Self {
        Self {
            channels,
            range: QuickRange::Today,
            from: today,
            to: today,
            kind: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub camera: String,
    pub start: String,
    pub end: String,
    pub duration: String,
    pub kind: &'static str,
}

pub fn kind_label(k: RecordingKind) -> &'static str {
    match k {
        RecordingKind::Motion => "Motion",
        RecordingKind::Continuous => "Continuous",
        RecordingKind::Manual => "Manual",
        RecordingKind::Other => "Other",
        RecordingKind::Unknown => "Unknown",
    }
}

fn duration_text(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// One table row, in recorder local time. An end on another day shows its date.
pub fn row(r: &Recording, camera: String, clock: &RecorderClock) -> Row {
    let start = clock.to_local(r.start);
    let end = r.end.map(|e| clock.to_local(e));
    let end_text = match end {
        Some(e) if e.date() == start.date() => e.format("%H:%M:%S").to_string(),
        Some(e) => e.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => "—".into(),
    };
    let secs = r.duration.map(|d| d.as_secs()).or_else(|| {
        r.end
            .and_then(|e| (e - r.start).to_std().ok())
            .map(|d| d.as_secs())
    });
    Row {
        camera,
        start: start.format("%Y-%m-%d %H:%M:%S").to_string(),
        end: end_text,
        duration: secs.map(duration_text).unwrap_or_else(|| "—".into()),
        kind: kind_label(r.kind),
    }
}

/// What to search, ready for the search runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchRequest {
    Range(RecordingQuery),
    /// The runner asks the recorder for its archive bounds first.
    AllRetained {
        channels: Vec<ChannelId>,
        kind: Option<RecordingKind>,
    },
}

/// Turn the filters into a request: local calendar days in the recorder's
/// zone, half-open `[first day 00:00, day after last 00:00)`.
pub fn request(
    f: &Filters,
    clock: &RecorderClock,
    now: Timestamp,
) -> Result<SearchRequest, String> {
    if f.channels.is_empty() {
        return Err("Select at least one camera.".into());
    }
    let today = clock.to_local(now).date();
    let days_back = |n: i64| today - chrono::Duration::days(n);
    let (first, last) = match f.range {
        QuickRange::Today => (today, today),
        QuickRange::Yesterday => (days_back(1), days_back(1)),
        QuickRange::Last7Days => (days_back(6), today),
        QuickRange::Last30Days => (days_back(29), today),
        QuickRange::Custom => {
            if f.from > f.to {
                return Err("The start date is after the end date.".into());
            }
            (f.from, f.to)
        }
        QuickRange::AllRetained => {
            return Ok(SearchRequest::AllRetained {
                channels: f.channels.clone(),
                kind: f.kind,
            })
        }
    };
    let next = last.succ_opt().ok_or("date out of range")?;
    Ok(SearchRequest::Range(RecordingQuery {
        channels: f.channels.clone(),
        start: clock.start_of_day(first),
        end: clock.start_of_day(next),
        kind: f.kind,
    }))
}

#[derive(Debug)]
pub enum SearchUpdate {
    Progress(SearchResults),
    Done(Result<SearchResults, BackendError>),
    NeedsRange(String),
}

/// Starts one search; updates arrive on the sender until `Done` or
/// `NeedsRange`, each followed by a call to the starter's [`Wake`].
/// Cancelling stops further requests.
pub type Starter = Arc<dyn Fn(SearchRequest, CancelToken, Sender<SearchUpdate>) + Send + Sync>;

pub fn starter<B, F>(
    make_backend: F,
    config: ConnectionConfig,
    creds: Credentials,
    wake: Wake,
) -> Starter
where
    B: RecorderBackend + 'static,
    F: Fn() -> B + Send + Sync + 'static,
{
    let make_backend = Arc::new(make_backend);
    Arc::new(move |request, cancel, tx| {
        let (make, config, creds, wake) = (
            make_backend.clone(),
            config.clone(),
            creds.clone(),
            wake.clone(),
        );
        let fail_tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("search".into())
            .spawn(move || {
                let notify = |u: SearchUpdate| {
                    let _ = tx.send(u);
                    wake();
                };
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        return notify(SearchUpdate::Done(Err(BackendError::Protocol(format!(
                            "runtime: {e}"
                        )))))
                    }
                };
                let backend = make();
                let outcome =
                    rt.block_on(search(&backend, &config, &creds, request, &cancel, &notify));
                notify(outcome);
            });
        if let Err(e) = spawned {
            let _ = fail_tx.send(SearchUpdate::Done(Err(BackendError::Protocol(format!(
                "could not start the search: {e}"
            )))));
        }
    })
}

async fn search<B: RecorderBackend>(
    backend: &B,
    config: &ConnectionConfig,
    creds: &Credentials,
    request: SearchRequest,
    cancel: &CancelToken,
    notify: &impl Fn(SearchUpdate),
) -> SearchUpdate {
    let clock = match RecorderClock::from_name(&config.timezone) {
        Ok(c) => c,
        Err(e) => return SearchUpdate::Done(Err(BackendError::Protocol(e))),
    };
    let session = match backend.connect(config, creds).await {
        Ok(s) => s,
        Err(e) => return SearchUpdate::Done(Err(e)),
    };
    let query = match request {
        SearchRequest::Range(q) => Ok(q),
        SearchRequest::AllRetained { channels, kind } => {
            match planner::all_retained(backend, &session, channels, chrono::Utc::now()).await {
                Ok(AllRetained::Query(q)) => Ok(RecordingQuery { kind, ..q }),
                Ok(AllRetained::NeedsRange(why)) => Err(SearchUpdate::NeedsRange(why)),
                Err(e) => Err(SearchUpdate::Done(Err(e))),
            }
        }
    };
    let update = match query {
        Ok(q) => SearchUpdate::Done(
            planner::run(
                backend,
                &session,
                &q,
                &clock,
                &PlannerConfig::default(),
                cancel,
                tokio::time::sleep,
                |r| notify(SearchUpdate::Progress(r.clone())),
            )
            .await,
        ),
        Err(u) => u,
    };
    let _ = backend.disconnect(session).await;
    update
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use chrono::{Duration as CDuration, TimeZone, Utc};
    use recorder_core::search::SearchStatus;
    use test_support::{generate_recordings, MockBackend};

    use super::*;

    fn london() -> RecorderClock {
        RecorderClock::from_name("Europe/London").expect("tz")
    }
    fn utc(y: i32, m: u32, d: u32, h: u32, mi: u32) -> Timestamp {
        Utc.with_ymd_and_hms(y, m, d, h, mi, 0)
            .single()
            .expect("utc")
    }
    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).expect("date")
    }
    fn chans() -> Vec<ChannelId> {
        (1..=4).filter_map(ChannelId::new).collect()
    }
    fn range(r: &SearchRequest) -> (Timestamp, Timestamp) {
        match r {
            SearchRequest::Range(q) => (q.start, q.end),
            other => panic!("expected a range, got {other:?}"),
        }
    }

    #[test]
    fn quick_ranges_are_recorder_local_days() {
        let clock = london();
        // 00:30 BST on 1 July is still 30 June in UTC.
        let now = utc(2026, 6, 30, 23, 30);
        let mut f = Filters::new(chans(), date(2026, 7, 1));
        assert_eq!(
            range(&request(&f, &clock, now).expect("today")),
            (utc(2026, 6, 30, 23, 0), utc(2026, 7, 1, 23, 0))
        );
        f.range = QuickRange::Yesterday;
        assert_eq!(
            range(&request(&f, &clock, now).expect("y")).0,
            utc(2026, 6, 29, 23, 0)
        );
        f.range = QuickRange::Last7Days;
        let (s, e) = range(&request(&f, &clock, now).expect("7"));
        assert_eq!((e - s).num_days(), 7);
        f.range = QuickRange::Last30Days;
        let (s, e) = range(&request(&f, &clock, now).expect("30"));
        assert_eq!((e - s).num_days(), 30);
        f.range = QuickRange::AllRetained;
        assert!(matches!(
            request(&f, &clock, now),
            Ok(SearchRequest::AllRetained { .. })
        ));
    }

    #[test]
    fn custom_range_covers_whole_days_across_a_clock_change() {
        let clock = london();
        let noon = utc(2026, 10, 25, 12, 0);
        let mut f = Filters::new(chans(), date(2026, 10, 25));
        f.range = QuickRange::Custom;
        let (s, e) = range(&request(&f, &clock, noon).expect("ok"));
        assert_eq!((e - s).num_hours(), 25, "clocks go back: a 25 hour day");
        f.from = date(2026, 10, 26);
        assert!(request(&f, &clock, noon).is_err(), "from after to");
        f.channels.clear();
        assert!(request(&f, &clock, noon).is_err(), "no cameras");
    }

    #[test]
    fn updates_stream_through_the_channel_and_wake_without_a_ui() {
        let chans: Vec<ChannelId> = (1..=2).filter_map(ChannelId::new).collect();
        let t0 = Utc
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .single()
            .expect("t0");
        let recs = generate_recordings(
            &chans,
            t0,
            CDuration::minutes(1),
            CDuration::seconds(50),
            50,
        );
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = wakes.clone();
        let start = starter(
            move || {
                MockBackend::new(MockBackend::default_channels(), recs.clone()).with_page_size(10)
            },
            ConnectionConfig::default(),
            Credentials::new("u", "search-test-password"),
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let (tx, rx) = mpsc::channel();
        let query = RecordingQuery {
            channels: chans,
            start: t0,
            end: t0 + CDuration::days(1),
            kind: None,
        };
        start(SearchRequest::Range(query), CancelToken::new(), tx);

        let mut updates = 0;
        let mut progress = 0;
        let done = loop {
            let u = rx.recv_timeout(Duration::from_secs(10)).expect("update");
            updates += 1;
            match u {
                SearchUpdate::Progress(_) => progress += 1,
                SearchUpdate::Done(r) => break r.expect("search"),
                SearchUpdate::NeedsRange(why) => panic!("needs range: {why}"),
            }
        };
        assert!(progress > 0, "pages are reported as they arrive");
        assert_eq!(done.len(), 100);
        assert_eq!(done.status(), SearchStatus::Complete);
        assert_eq!(wakes.load(Ordering::SeqCst), updates);
    }
}
