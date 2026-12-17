//! Recordings tab logic without a window: filters to queries, search state
//! to banners, recordings to table rows. Times are shown in the recorder's
//! zone, not the PC's (spec "Time handling").

use chrono::NaiveDate;
use recorder_core::connection::failure_message;
use recorder_core::search::{SearchResults, SearchStatus, SortOrder};
use recorder_core::time::RecorderClock;
use recorder_core::{BackendError, ChannelId, Recording, RecordingKind, RecordingQuery, Timestamp};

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

#[derive(Debug, Clone)]
pub enum SearchState {
    Idle,
    Running(SearchResults),
    Finished(SearchResults),
    Failed(BackendError),
    /// "All retained" without archive bounds: the user must pick dates.
    NeedsRange(String),
}

impl SearchState {
    pub fn results(&self) -> Option<&SearchResults> {
        match self {
            Self::Running(r) | Self::Finished(r) => Some(r),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Banner {
    /// Synthetic data: shown for as long as the mock backend is in use.
    Mock,
    Searching(usize),
    /// The search succeeded and found nothing: not an error.
    Empty,
    Partial(Vec<String>),
    /// The recorder could not be reached.
    Offline(String),
    Failed(String),
    NeedsRange(String),
}

/// The banners for a state; empty, partial, failed and offline are always
/// distinguishable (spec "Distinct result states").
pub fn banners(state: &SearchState, is_mock: bool) -> Vec<Banner> {
    let mut out = Vec::new();
    if is_mock {
        out.push(Banner::Mock);
    }
    match state {
        SearchState::Idle => {}
        SearchState::Running(r) => out.push(Banner::Searching(r.len())),
        SearchState::Finished(r) => match r.status() {
            SearchStatus::Complete if r.is_empty() => out.push(Banner::Empty),
            SearchStatus::Complete | SearchStatus::Running => {}
            SearchStatus::Partial(reasons) => out.push(Banner::Partial(reasons)),
        },
        SearchState::Failed(e) if e.is_transient() => out.push(Banner::Offline(failure_message(e))),
        SearchState::Failed(e) => out.push(Banner::Failed(failure_message(e))),
        SearchState::NeedsRange(why) => out.push(Banner::NeedsRange(why.clone())),
    }
    out
}

impl Banner {
    pub fn text(&self) -> String {
        match self {
            Self::Mock => "MOCK DATA: synthetic recordings, not from the recorder".into(),
            Self::Searching(n) => format!("Searching… {n} recording(s) so far"),
            Self::Empty => "No recordings in this range for the selected cameras.".into(),
            Self::Partial(reasons) => format!(
                "Partial results: the search did not finish ({}). Recordings may be missing.",
                reasons.join("; ")
            ),
            Self::Offline(m) => format!("Recorder offline. {m}"),
            Self::Failed(m) => format!("Search failed. {m}"),
            Self::NeedsRange(m) => m.clone(),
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

/// Sorted copy of the results, computed when results or order change (not
/// per frame).
pub fn sorted(results: &SearchResults, order: SortOrder) -> Vec<Recording> {
    results.sorted(order).into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::{TimeZone, Utc};
    use recorder_core::{Completeness, RecordingId};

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

    fn rec(id: &str, start: Timestamp, end: Option<Timestamp>) -> Recording {
        Recording {
            id: RecordingId(id.into()),
            channel_id: chans()[0],
            start,
            end,
            kind: RecordingKind::Unknown,
            duration: None,
            source_locator: String::new(),
        }
    }

    fn finished(items: Vec<Recording>, outcome: Completeness) -> SearchState {
        let q = RecordingQuery {
            channels: chans(),
            start: utc(2026, 12, 1, 0, 0),
            end: utc(2026, 12, 2, 0, 0),
            kind: None,
        };
        let mut r = SearchResults::new(q, 1);
        r.add_page(items);
        r.branch_done(outcome);
        SearchState::Finished(r)
    }

    #[test]
    fn empty_partial_failed_and_offline_are_distinct() {
        let one = vec![rec(
            "a",
            utc(2026, 12, 1, 9, 0),
            Some(utc(2026, 12, 1, 9, 5)),
        )];
        let cases = [
            (
                finished(vec![], Completeness::Complete),
                Some(Banner::Empty),
            ),
            (finished(one.clone(), Completeness::Complete), None),
            (
                finished(one, Completeness::Partial("CH1: timed out".into())),
                Some(Banner::Partial(vec!["CH1: timed out".into()])),
            ),
        ];
        for (state, want) in cases {
            assert_eq!(banners(&state, false).first().cloned(), want);
        }
        let offline = banners(
            &SearchState::Failed(BackendError::Unreachable("no route".into())),
            false,
        );
        assert!(matches!(offline.as_slice(), [Banner::Offline(_)]));
        let failed = banners(
            &SearchState::Failed(BackendError::Protocol("bad reply".into())),
            false,
        );
        assert!(matches!(failed.as_slice(), [Banner::Failed(_)]));
        let auth = banners(
            &SearchState::Failed(BackendError::InvalidCredentials),
            false,
        );
        assert!(auth[0].text().contains("rejected"), "{:?}", auth[0]);
        let mut texts: Vec<String> = [
            Banner::Empty,
            Banner::Partial(vec![]),
            Banner::Offline(String::new()),
            Banner::Failed(String::new()),
        ]
        .iter()
        .map(Banner::text)
        .collect();
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), 4);
    }

    #[test]
    fn mock_marker_is_always_first() {
        for s in [SearchState::Idle, finished(vec![], Completeness::Complete)] {
            assert_eq!(banners(&s, true).first(), Some(&Banner::Mock));
        }
    }

    #[test]
    fn rows_use_recorder_time_and_show_unknowns_honestly() {
        let clock = london();
        let r = Recording {
            duration: Some(Duration::from_secs(3725)),
            ..rec("a", utc(2026, 7, 1, 22, 30), Some(utc(2026, 7, 1, 23, 32)))
        };
        let row = row(&r, "Drive".into(), &clock);
        assert_eq!(row.start, "2026-07-01 23:30:00", "BST");
        assert_eq!(
            row.end, "2026-07-02 00:32:00",
            "crosses midnight: date shown"
        );
        assert_eq!(row.duration, "1:02:05");
        assert_eq!(row.kind, "Unknown");
        let open = super::row(&rec("b", utc(2026, 12, 1, 9, 0), None), "x".into(), &clock);
        assert_eq!((open.end.as_str(), open.duration.as_str()), ("—", "—"));
    }
}
