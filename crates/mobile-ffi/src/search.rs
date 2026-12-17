//! Recording search for the app (recording-search spec). The filters become
//! recorder-local days exactly as on the desktop (`viewer_core::search`);
//! results arrive in pages as the planner finds them, each recording once.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use recorder_core::planner::CancelToken;
use recorder_core::search::{SearchResults, SearchStatus, SortOrder};
use recorder_core::time::RecorderClock;
use recorder_core::{ChannelId, Recording, RecordingKind};
use viewer_core::search::{self, Filters, QuickRange, SearchUpdate};

use crate::core::lock;
use crate::{Core, CoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RecordingType {
    Motion,
    Continuous,
    Manual,
    Other,
    Unknown,
}

impl From<RecordingKind> for RecordingType {
    fn from(k: RecordingKind) -> Self {
        match k {
            RecordingKind::Motion => Self::Motion,
            RecordingKind::Continuous => Self::Continuous,
            RecordingKind::Manual => Self::Manual,
            RecordingKind::Other => Self::Other,
            RecordingKind::Unknown => Self::Unknown,
        }
    }
}

impl From<RecordingType> for RecordingKind {
    fn from(k: RecordingType) -> Self {
        match k {
            RecordingType::Motion => Self::Motion,
            RecordingType::Continuous => Self::Continuous,
            RecordingType::Manual => Self::Manual,
            RecordingType::Other => Self::Other,
            RecordingType::Unknown => Self::Unknown,
        }
    }
}

/// Days in the recorder's time zone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DateRange {
    Today,
    Yesterday,
    Last7Days,
    Last30Days,
    /// Everything the recorder still holds.
    AllRetained,
    /// Inclusive recorder-local dates, `YYYY-MM-DD`.
    Days {
        from: String,
        to: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchFilters {
    pub cameras: Vec<u8>,
    pub range: DateRange,
    /// Only when the recorder reports recording types.
    pub kind: Option<RecordingType>,
}

/// One recording, with the desktop's recorder-local texts.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecordingRow {
    /// Pass back to open or download it.
    pub id: String,
    pub camera_id: u8,
    pub camera: String,
    /// Milliseconds since 1970 (UTC), for sorting.
    pub start_ms: i64,
    pub duration_ms: Option<u64>,
    pub kind: RecordingType,
    /// `2026-12-16 20:43:55`, recorder time.
    pub start_text: String,
    /// The end time; with its date if on another day, `—` if unknown.
    pub end_text: String,
    pub duration_text: String,
    pub kind_text: String,
}

fn recording_row(r: &Recording, camera: String, clock: &RecorderClock) -> RecordingRow {
    let row = search::row(r, camera, clock);
    RecordingRow {
        id: r.id.0.clone(),
        camera_id: r.channel_id.get(),
        camera: row.camera,
        start_ms: r.start.timestamp_millis(),
        duration_ms: Some(viewer_core::playback::length(r))
            .filter(|d| !d.is_zero())
            .and_then(|d| u64::try_from(d.as_millis()).ok()),
        kind: r.kind.into(),
        start_text: row.start,
        end_text: row.end,
        duration_text: row.duration,
        kind_text: row.kind.into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SearchOutcome {
    /// Every recording in the range was listed.
    Complete,
    /// Some were not (e.g. a page failed, or the search was cancelled); the
    /// list shows what arrived.
    Partial {
        reasons: Vec<String>,
    },
    /// The recorder could not say what it holds: ask for a date range.
    NeedsRange {
        reason: String,
    },
    Failed {
        error: CoreError,
    },
}

/// Called on a background thread.
#[uniffi::export(with_foreign)]
pub trait SearchListener: Send + Sync {
    /// Recordings found since the last call, each listed once.
    fn on_recordings(&self, added: Vec<RecordingRow>);
    /// The search is over; nothing follows.
    fn on_finished(&self, outcome: SearchOutcome);
}

/// A running search. Cancelling keeps what has arrived (Partial).
#[derive(uniffi::Object)]
pub struct Search {
    cancel: CancelToken,
}

#[uniffi::export]
impl Search {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn filters(f: &SearchFilters, clock: &RecorderClock) -> Result<Filters, CoreError> {
    let invalid = |m: String| CoreError::Profile { message: m };
    let channels = f
        .cameras
        .iter()
        .map(|&c| ChannelId::new(c).ok_or_else(|| invalid(format!("there is no camera {c}"))))
        .collect::<Result<Vec<_>, _>>()?;
    let today = clock.to_local(chrono::Utc::now()).date();
    let mut out = Filters::new(channels, today);
    out.kind = f.kind.map(Into::into);
    out.range = match &f.range {
        DateRange::Today => QuickRange::Today,
        DateRange::Yesterday => QuickRange::Yesterday,
        DateRange::Last7Days => QuickRange::Last7Days,
        DateRange::Last30Days => QuickRange::Last30Days,
        DateRange::AllRetained => QuickRange::AllRetained,
        DateRange::Days { from, to } => {
            let date = |s: &str| {
                NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    .map_err(|_| invalid(format!("{s} is not a date (YYYY-MM-DD)")))
            };
            out.from = date(from)?;
            out.to = date(to)?;
            QuickRange::Custom
        }
    };
    Ok(out)
}

/// Passes the starter's updates to the listener, each recording once.
fn forward(
    rx: Receiver<SearchUpdate>,
    listener: Arc<dyn SearchListener>,
    names: HashMap<ChannelId, String>,
    clock: RecorderClock,
    found: Arc<Mutex<HashMap<String, Recording>>>,
) {
    let mut sent: HashSet<String> = HashSet::new();
    let mut send_new = |r: &SearchResults| {
        let added: Vec<RecordingRow> = r
            .sorted(SortOrder::NewestFirst)
            .into_iter()
            .filter(|rec| sent.insert(rec.id.0.clone()))
            .map(|rec| {
                lock(&found).insert(rec.id.0.clone(), rec.clone());
                let camera = names.get(&rec.channel_id).cloned().unwrap_or_default();
                recording_row(rec, camera, &clock)
            })
            .collect();
        if !added.is_empty() {
            listener.on_recordings(added);
        }
    };
    let outcome = loop {
        match rx.recv() {
            Ok(SearchUpdate::Progress(r)) => send_new(&r),
            Ok(SearchUpdate::Done(Ok(r))) => {
                send_new(&r);
                break match r.status() {
                    SearchStatus::Partial(reasons) => SearchOutcome::Partial { reasons },
                    SearchStatus::Complete | SearchStatus::Running => SearchOutcome::Complete,
                };
            }
            Ok(SearchUpdate::Done(Err(e))) => break SearchOutcome::Failed { error: e.into() },
            Ok(SearchUpdate::NeedsRange(reason)) => break SearchOutcome::NeedsRange { reason },
            Err(_) => {
                break SearchOutcome::Failed {
                    error: CoreError::Internal {
                        message: "the search stopped".into(),
                    },
                }
            }
        }
    };
    listener.on_finished(outcome);
}

#[uniffi::export]
impl Core {
    /// Search the recorder. On firmware not verified for search the recorder
    /// backend refuses, and the search finishes as failed with that error,
    /// as on the desktop.
    pub fn search(
        &self,
        filters: SearchFilters,
        listener: Arc<dyn SearchListener>,
    ) -> Result<Arc<Search>, CoreError> {
        let inner = self.inner();
        let session = lock(&inner.session)
            .clone()
            .ok_or(CoreError::NotConnected)?;
        let clock = RecorderClock::from_name(&session.profile.connection.timezone)
            .map_err(|message| CoreError::Profile { message })?;
        let request = search::request(
            &self::filters(&filters, &clock)?,
            &clock,
            chrono::Utc::now(),
        )
        .map_err(|message| CoreError::Profile { message })?;
        let names = ChannelId::all()
            .map(|id| {
                let device = session.channels.iter().find(|c| c.id == id);
                (id, session.profile.display_name(id, device))
            })
            .collect();
        lock(&inner.recordings).clear();
        let found = inner.recordings.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = CancelToken::new();
        inner.backend.search_starter(&session)(request, cancel.clone(), tx);
        std::thread::Builder::new()
            .name("search-results".into())
            .spawn(move || forward(rx, listener, names, clock, found))
            .map_err(|e| CoreError::Internal {
                message: format!("could not start the search: {e}"),
            })?;
        Ok(Arc::new(Search { cancel }))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::{Duration, Instant};

    use chrono::Utc;
    use recorder_core::BackendError;
    use test_support::{generate_recordings, Faults, MockBackend};

    use super::*;
    use crate::connection::tests::wait;
    use crate::core::tests::TempDir;
    use crate::core::Backend;

    #[derive(Default)]
    pub(crate) struct Results {
        pub rows: Mutex<Vec<RecordingRow>>,
        pub outcome: Mutex<Option<SearchOutcome>>,
    }
    impl SearchListener for Results {
        fn on_recordings(&self, added: Vec<RecordingRow>) {
            lock(&self.rows).extend(added);
        }
        fn on_finished(&self, outcome: SearchOutcome) {
            *lock(&self.outcome) = Some(outcome);
        }
    }
    impl Results {
        pub(crate) fn wait(&self) -> SearchOutcome {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(o) = lock(&self.outcome).clone() {
                    return o;
                }
                assert!(Instant::now() < deadline, "search did not finish");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// A core over a mock recorder holding `per_camera` recordings a minute
    /// apart on CH1–CH4, ending now; pages of 10.
    pub(crate) fn core_with_recordings(
        dir: &TempDir,
        per_camera: usize,
        faults: impl Fn() -> Faults + Send + Sync + 'static,
    ) -> Arc<Core> {
        core_with_recordings_of(dir, per_camera, chrono::Duration::seconds(50), faults)
    }

    /// As [`core_with_recordings`], each recording `len` long.
    pub(crate) fn core_with_recordings_of(
        dir: &TempDir,
        per_camera: usize,
        len: chrono::Duration,
        faults: impl Fn() -> Faults + Send + Sync + 'static,
    ) -> Arc<Core> {
        let chans: Vec<ChannelId> = (1..=4).filter_map(ChannelId::new).collect();
        let start = Utc::now() - chrono::Duration::minutes(per_camera as i64 + 1);
        let recs =
            generate_recordings(&chans, start, chrono::Duration::minutes(1), len, per_camera);
        let make = move || {
            let m =
                MockBackend::new(MockBackend::default_channels(), recs.clone()).with_page_size(10);
            *m.faults.lock().unwrap_or_else(|p| p.into_inner()) = faults();
            m
        };
        let core = Core::with_backend(
            dir.path("files"),
            dir.path("logs"),
            None,
            Backend::Mock {
                make: Arc::new(make),
                live: Arc::new(viewer_core::demo::live_source),
                replay: viewer_core::demo::opener(Arc::new(|| {})),
            },
        )
        .expect("core");
        wait(core.clone().connect(Some("search-test-password".into()))).expect("connect");
        core
    }

    fn last_30_days(cameras: Vec<u8>) -> SearchFilters {
        SearchFilters {
            cameras,
            range: DateRange::Last30Days,
            kind: None,
        }
    }

    #[test]
    fn results_arrive_once_each_with_recorder_local_texts() {
        let dir = TempDir::new("search");
        let core = core_with_recordings(&dir, 30, Faults::default);
        let results = Arc::new(Results::default());
        let _search = core
            .search(last_30_days(vec![1, 2, 3, 4]), results.clone())
            .expect("search");
        assert_eq!(results.wait(), SearchOutcome::Complete);
        let rows = lock(&results.rows).clone();
        assert_eq!(rows.len(), 120);
        let ids: HashSet<_> = rows.iter().map(|r| &r.id).collect();
        assert_eq!(ids.len(), 120, "each recording once");
        let r = &rows[0];
        assert_eq!(r.camera, format!("Camera {}", r.camera_id));
        assert_eq!(r.duration_text, "0:50");
        assert_eq!(r.start_text.len(), "2026-12-16 20:43:55".len());
        assert_eq!(r.duration_ms, Some(50_000));
        assert!(
            lock(&core.inner().recordings).contains_key(&r.id),
            "playable by id"
        );
    }

    #[test]
    fn cancelling_mid_search_keeps_what_arrived_as_partial() {
        let dir = TempDir::new("cancel");
        let core = core_with_recordings(&dir, 2_500, Faults::default);
        let results = Arc::new(Results::default());
        let search = core
            .search(last_30_days(vec![1, 2, 3, 4]), results.clone())
            .expect("search");
        let deadline = Instant::now() + Duration::from_secs(10);
        while lock(&results.rows).is_empty() {
            assert!(Instant::now() < deadline, "no first page");
            std::thread::sleep(Duration::from_millis(1));
        }
        search.cancel();
        let outcome = results.wait();
        assert!(
            matches!(&outcome, SearchOutcome::Partial { reasons } if reasons.iter().any(|r| r.contains("cancel"))),
            "{outcome:?}"
        );
        let n = lock(&results.rows).len();
        assert!(n > 0 && n < 10_000, "{n} rows");
    }

    #[test]
    fn unverified_firmware_is_reported_with_its_reason() {
        let dir = TempDir::new("firmware");
        let core = core_with_recordings(&dir, 1, || Faults {
            fail_next_search: Some(BackendError::UnsupportedFirmware("9.9.9".into())),
            ..Default::default()
        });
        let results = Arc::new(Results::default());
        let _search = core
            .search(last_30_days(vec![1]), results.clone())
            .expect("search");
        // As on the desktop: the planner reports the refusal with its reason.
        let outcome = results.wait();
        assert!(
            matches!(&outcome, SearchOutcome::Partial { reasons }
                if reasons.iter().any(|r| r.contains("unsupported firmware: 9.9.9"))),
            "{outcome:?}"
        );
        assert!(lock(&results.rows).is_empty());
    }
}
