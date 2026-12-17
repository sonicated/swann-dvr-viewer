//! Recordings tab logic without a window: filters to queries, search state
//! to banners, recordings to table rows. Times are shown in the recorder's
//! zone, not the PC's (spec "Time handling").

use recorder_core::connection::failure_message;
use recorder_core::search::{SearchResults, SearchStatus, SortOrder};
use recorder_core::{BackendError, Recording};

pub use super::search::{kind_label, request, row, Filters, QuickRange};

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

/// Sorted copy of the results, computed when results or order change (not
/// per frame).
pub fn sorted(results: &SearchResults, order: SortOrder) -> Vec<Recording> {
    results.sorted(order).into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::{TimeZone, Utc};
    use recorder_core::time::RecorderClock;
    use recorder_core::{
        ChannelId, Completeness, RecordingId, RecordingKind, RecordingQuery, Timestamp,
    };

    use super::*;

    fn london() -> RecorderClock {
        RecorderClock::from_name("Europe/London").expect("tz")
    }
    fn utc(y: i32, m: u32, d: u32, h: u32, mi: u32) -> Timestamp {
        Utc.with_ymd_and_hms(y, m, d, h, mi, 0)
            .single()
            .expect("utc")
    }
    fn chans() -> Vec<ChannelId> {
        (1..=4).filter_map(ChannelId::new).collect()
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
