//! Search result merging and completeness tracking (design decision 7).
//!
//! Pages from every channel × window branch are merged into one deduplicated
//! store. Completeness is computed from branch outcomes, never assumed.

use std::collections::{HashMap, HashSet};

use crate::model::{ChannelId, Completeness, OpaqueCursor, Recording, RecordingId, RecordingQuery};

/// Dedup key: the backend's stable recording ID, scoped by channel. Backends
/// without a stable ID must build a documented composite ID instead.
type Key = (ChannelId, RecordingId);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    NewestFirst,
    OldestFirst,
    /// By channel, newest first within each channel.
    Camera,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchStatus {
    Running,
    Complete,
    Partial(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct SearchResults {
    query: RecordingQuery,
    items: HashMap<Key, Recording>,
    rejected: usize,
    pending: usize,
    partial: Vec<String>,
    cancelled: bool,
}

impl SearchResults {
    /// `branches` is the number of channel × window traversals planned.
    pub fn new(query: RecordingQuery, branches: usize) -> Self {
        Self {
            query,
            items: HashMap::new(),
            rejected: 0,
            pending: branches,
            partial: Vec::new(),
            cancelled: false,
        }
    }

    /// Merge a page. Returns the number of recordings not seen before.
    pub fn add_page(&mut self, page: impl IntoIterator<Item = Recording>) -> usize {
        if self.cancelled {
            return 0;
        }
        let mut added = 0;
        for rec in page {
            if !self.accepts(&rec) {
                self.rejected += 1;
                continue;
            }
            match self.items.entry((rec.channel_id, rec.id.clone())) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(rec);
                    added += 1;
                }
                std::collections::hash_map::Entry::Occupied(mut o) => merge(o.get_mut(), rec),
            }
        }
        added
    }

    /// Record the outcome of one branch (all of its pages).
    pub fn branch_done(&mut self, outcome: Completeness) {
        if self.cancelled {
            return;
        }
        self.pending = self.pending.saturating_sub(1);
        if let Completeness::Partial(reason) = outcome {
            self.partial.push(reason);
        }
    }

    /// Stop accepting results; whatever has arrived is partial.
    pub fn cancel(&mut self) {
        if !self.cancelled && self.pending > 0 {
            self.cancelled = true;
            self.partial.push("cancelled".into());
        }
    }

    pub fn status(&self) -> SearchStatus {
        if !self.partial.is_empty() {
            if self.pending > 0 && !self.cancelled {
                SearchStatus::Running
            } else {
                SearchStatus::Partial(self.partial.clone())
            }
        } else if self.pending > 0 {
            SearchStatus::Running
        } else {
            SearchStatus::Complete
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Entries dropped as invalid or outside the query.
    pub fn rejected(&self) -> usize {
        self.rejected
    }

    pub fn sorted(&self, order: SortOrder) -> Vec<&Recording> {
        let mut v: Vec<&Recording> = self.items.values().collect();
        match order {
            SortOrder::NewestFirst => v.sort_by(|a, b| {
                (b.start, b.channel_id, &b.id).cmp(&(a.start, a.channel_id, &a.id))
            }),
            SortOrder::OldestFirst => v.sort_by(|a, b| {
                (a.start, a.channel_id, &a.id).cmp(&(b.start, b.channel_id, &b.id))
            }),
            SortOrder::Camera => v.sort_by(|a, b| {
                a.channel_id
                    .cmp(&b.channel_id)
                    .then_with(|| b.start.cmp(&a.start))
                    .then_with(|| a.id.cmp(&b.id))
            }),
        }
        v
    }

    /// Recordings are untrusted input: keep only well-formed entries from
    /// selected channels that overlap the half-open query range.
    fn accepts(&self, r: &Recording) -> bool {
        let q = &self.query;
        let well_formed = !r.id.0.is_empty() && r.end.is_none_or(|e| e >= r.start);
        well_formed && q.channels.contains(&r.channel_id) && overlaps(r, q)
    }
}

/// Overlap with `[start, end)`. A recording that began earlier (for example
/// before midnight) is included while it is still running at `start`; an
/// unknown end cannot rule that out, so long open recordings are kept.
fn overlaps(r: &Recording, q: &RecordingQuery) -> bool {
    r.start < q.end && (r.start >= q.start || r.end.is_none_or(|e| e > q.start))
}

/// The same recording seen in two windows: keep the most complete view.
fn merge(kept: &mut Recording, new: Recording) {
    if new.end.is_some() && (kept.end.is_none() || new.end > kept.end) {
        kept.end = new.end;
        kept.duration = new.duration.or(kept.duration);
    }
    if kept.duration.is_none() {
        kept.duration = new.duration;
    }
}

/// Follows one branch's pages, stopping on repeated cursors or a page limit.
#[derive(Debug, Clone)]
pub struct PageTraversal {
    seen: HashSet<OpaqueCursor>,
    pages: u32,
    max_pages: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextPage {
    Fetch(OpaqueCursor),
    /// No further cursor: the branch is complete.
    Done,
    /// Stop this branch and report it as partial.
    Stop(String),
}

impl PageTraversal {
    pub fn new(max_pages: u32) -> Self {
        Self {
            seen: HashSet::new(),
            pages: 0,
            max_pages,
        }
    }

    /// Call after each page with that page's `next_cursor`.
    pub fn after_page(&mut self, next: Option<OpaqueCursor>) -> NextPage {
        self.pages += 1;
        let Some(cursor) = next else {
            return NextPage::Done;
        };
        if !self.seen.insert(cursor.clone()) {
            return NextPage::Stop("recorder repeated a page cursor".into());
        }
        if self.pages >= self.max_pages {
            return NextPage::Stop(format!("stopped after {} pages", self.max_pages));
        }
        NextPage::Fetch(cursor)
    }
}

impl Completeness {
    pub fn from_next(next: &NextPage) -> Option<Self> {
        match next {
            NextPage::Fetch(_) => None,
            NextPage::Done => Some(Completeness::Complete),
            NextPage::Stop(reason) => Some(Completeness::Partial(reason.clone())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use chrono::{TimeZone, Utc};

    use super::*;
    use crate::model::{RecordingKind, Timestamp};
    use crate::time::RecorderClock;

    fn utc(d: u32, h: u32, m: u32) -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, d, h, m, 0)
            .single()
            .expect("utc")
    }
    fn ch(n: u8) -> ChannelId {
        ChannelId::new(n).expect("ch")
    }
    fn rec(id: &str, c: u8, start: Timestamp, end: Option<Timestamp>) -> Recording {
        Recording {
            id: RecordingId(id.into()),
            channel_id: ch(c),
            start,
            end,
            kind: RecordingKind::Motion,
            duration: None,
            source_locator: id.into(),
        }
    }
    fn query(chs: &[u8], start: Timestamp, end: Timestamp) -> RecordingQuery {
        RecordingQuery {
            channels: chs.iter().copied().map(ch).collect(),
            start,
            end,
            kind: None,
        }
    }
    fn ids(v: &[&Recording]) -> Vec<String> {
        v.iter().map(|r| r.id.0.clone()).collect()
    }

    #[test]
    fn overlapping_windows_return_a_recording_once() {
        let mut s = SearchResults::new(query(&[1], utc(16, 0, 0), utc(17, 0, 0)), 2);
        let a = rec("a", 1, utc(16, 11, 55), Some(utc(16, 12, 5)));
        assert_eq!(s.add_page([a.clone()]), 1);
        assert_eq!(
            s.add_page([a.clone(), rec("b", 1, utc(16, 13, 0), None)]),
            1
        );
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn same_id_on_different_channels_is_distinct() {
        let mut s = SearchResults::new(query(&[1, 2], utc(16, 0, 0), utc(17, 0, 0)), 1);
        let t = utc(16, 9, 0);
        s.add_page([rec("x", 1, t, None), rec("x", 2, t, None)]);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn duplicate_keeps_the_most_complete_end() {
        let mut s = SearchResults::new(query(&[1], utc(16, 0, 0), utc(17, 0, 0)), 2);
        s.add_page([rec("a", 1, utc(16, 9, 0), None)]);
        let mut full = rec("a", 1, utc(16, 9, 0), Some(utc(16, 10, 0)));
        full.duration = Some(Duration::from_secs(3600));
        s.add_page([full.clone()]);
        s.add_page([rec("a", 1, utc(16, 9, 0), Some(utc(16, 9, 30)))]);
        assert_eq!(s.sorted(SortOrder::NewestFirst), vec![&full]);
    }

    #[test]
    fn midnight_spanning_search_has_no_missing_duplicate_or_shifted_clips() {
        // 22:00 on the 16th to 02:00 on the 17th, split at local midnight
        // into two windows, each returning two pages.
        let clock = RecorderClock::from_name("Europe/London").expect("tz");
        let (start, end) = (utc(16, 22, 0), utc(17, 2, 0));
        let windows = clock.split_by_local_day(start, end);
        assert_eq!(windows.len(), 2);
        let spanning = rec("span", 1, utc(16, 23, 50), Some(utc(17, 0, 10)));
        let before = rec("pre", 1, utc(16, 22, 30), Some(utc(16, 22, 40)));
        let after = rec("post", 1, utc(17, 1, 0), Some(utc(17, 1, 5)));
        let at_start = rec("edge", 1, start, Some(utc(16, 22, 1)));

        let mut s = SearchResults::new(query(&[1], start, end), windows.len());
        // Window 1 pages
        s.add_page([at_start.clone(), before.clone()]);
        s.add_page([spanning.clone()]);
        s.branch_done(Completeness::Complete);
        assert_eq!(s.status(), SearchStatus::Running);
        // Window 2 pages: the spanning clip is reported again.
        s.add_page([spanning.clone()]);
        s.add_page([after.clone()]);
        s.branch_done(Completeness::Complete);

        assert_eq!(s.status(), SearchStatus::Complete);
        assert_eq!(
            s.sorted(SortOrder::OldestFirst),
            vec![&at_start, &before, &spanning, &after]
        );
    }

    #[test]
    fn half_open_query_boundaries() {
        let (start, end) = (utc(16, 0, 0), utc(17, 0, 0));
        let mut s = SearchResults::new(query(&[1], start, end), 1);
        s.add_page([
            rec("starts-at-end", 1, end, None),
            rec("ends-at-start", 1, utc(15, 23, 0), Some(start)),
            rec("running-at-start", 1, utc(15, 23, 0), Some(utc(16, 0, 1))),
            rec("open-ended-before", 1, utc(15, 23, 0), None),
            rec("last-second", 1, utc(16, 23, 59), None),
        ]);
        assert_eq!(
            ids(&s.sorted(SortOrder::OldestFirst)),
            ["open-ended-before", "running-at-start", "last-second"]
        );
        assert_eq!(s.rejected(), 2);
    }

    #[test]
    fn excluded_channels_and_malformed_entries_are_dropped() {
        let mut s = SearchResults::new(query(&[1, 3], utc(16, 0, 0), utc(17, 0, 0)), 1);
        let t = utc(16, 8, 0);
        s.add_page([
            rec("ok1", 1, t, None),
            rec("other", 2, t, None),
            rec("ok3", 3, t, None),
            rec("", 1, t, None),
            rec("backwards", 1, t, Some(utc(16, 7, 0))),
        ]);
        let got = s.sorted(SortOrder::Camera);
        assert!(got.iter().all(|r| r.channel_id != ch(2)));
        assert_eq!(ids(&got), ["ok1", "ok3"]);
        assert_eq!(s.rejected(), 3);
    }

    #[test]
    fn sort_orders() {
        let mut s = SearchResults::new(query(&[1, 2], utc(16, 0, 0), utc(17, 0, 0)), 1);
        s.add_page([
            rec("1a", 1, utc(16, 8, 0), None),
            rec("2a", 2, utc(16, 9, 0), None),
            rec("1b", 1, utc(16, 10, 0), None),
        ]);
        assert_eq!(ids(&s.sorted(SortOrder::NewestFirst)), ["1b", "2a", "1a"]);
        assert_eq!(ids(&s.sorted(SortOrder::OldestFirst)), ["1a", "2a", "1b"]);
        assert_eq!(ids(&s.sorted(SortOrder::Camera)), ["1b", "1a", "2a"]);
    }

    #[test]
    fn empty_success_is_complete_not_partial() {
        let mut s = SearchResults::new(query(&[1], utc(16, 0, 0), utc(17, 0, 0)), 1);
        s.add_page([]);
        s.branch_done(Completeness::Complete);
        assert_eq!(s.status(), SearchStatus::Complete);
        assert!(s.is_empty());
    }

    #[test]
    fn any_partial_branch_makes_the_search_partial() {
        let mut s = SearchResults::new(query(&[1], utc(16, 0, 0), utc(17, 0, 0)), 2);
        s.branch_done(Completeness::Partial("timed out".into()));
        assert_eq!(s.status(), SearchStatus::Running);
        s.branch_done(Completeness::Complete);
        assert_eq!(s.status(), SearchStatus::Partial(vec!["timed out".into()]));
    }

    #[test]
    fn cancel_is_partial_and_ignores_later_results() {
        let mut s = SearchResults::new(query(&[1], utc(16, 0, 0), utc(17, 0, 0)), 3);
        s.add_page([rec("a", 1, utc(16, 1, 0), None)]);
        s.branch_done(Completeness::Complete);
        s.cancel();
        assert_eq!(s.status(), SearchStatus::Partial(vec!["cancelled".into()]));
        assert_eq!(s.add_page([rec("b", 1, utc(16, 2, 0), None)]), 0);
        s.branch_done(Completeness::Complete);
        s.branch_done(Completeness::Complete);
        assert_eq!(s.len(), 1);
        assert_eq!(s.status(), SearchStatus::Partial(vec!["cancelled".into()]));
    }

    #[test]
    fn cancel_after_completion_keeps_complete() {
        let mut s = SearchResults::new(query(&[1], utc(16, 0, 0), utc(17, 0, 0)), 1);
        s.branch_done(Completeness::Complete);
        s.cancel();
        assert_eq!(s.status(), SearchStatus::Complete);
    }

    #[test]
    fn repeated_cursor_stops_branch_as_partial() {
        let c = |s: &str| Some(OpaqueCursor(s.into()));
        let mut t = PageTraversal::new(100);
        assert_eq!(
            t.after_page(c("p2")),
            NextPage::Fetch(OpaqueCursor("p2".into()))
        );
        assert_eq!(
            t.after_page(c("p3")),
            NextPage::Fetch(OpaqueCursor("p3".into()))
        );
        let stop = t.after_page(c("p2"));
        assert!(matches!(stop, NextPage::Stop(_)));
        assert!(matches!(
            Completeness::from_next(&stop),
            Some(Completeness::Partial(_))
        ));
    }

    #[test]
    fn traversal_ends_on_last_page_or_page_limit() {
        let mut t = PageTraversal::new(3);
        assert_eq!(t.after_page(None), NextPage::Done);
        assert_eq!(
            Completeness::from_next(&NextPage::Done),
            Some(Completeness::Complete)
        );
        let mut t = PageTraversal::new(3);
        assert!(matches!(
            t.after_page(Some(OpaqueCursor("a".into()))),
            NextPage::Fetch(_)
        ));
        assert!(matches!(
            t.after_page(Some(OpaqueCursor("b".into()))),
            NextPage::Fetch(_)
        ));
        assert!(matches!(
            t.after_page(Some(OpaqueCursor("c".into()))),
            NextPage::Stop(_)
        ));
    }
}
