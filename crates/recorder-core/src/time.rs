//! Recorder-local ↔ UTC conversion. UTC is used internally; the recorder's
//! configured zone (not the PC clock) is used for display and day boundaries.

use chrono::{Duration, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

use crate::model::Timestamp;

/// Result of interpreting a recorder-local wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalTime {
    Unique(Timestamp),
    /// Clocks went back: the wall time occurred twice.
    Ambiguous {
        earlier: Timestamp,
        later: Timestamp,
    },
    /// Clocks went forward: the wall time never occurred.
    Nonexistent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecorderClock {
    tz: Tz,
}

impl RecorderClock {
    pub fn new(tz: Tz) -> Self {
        Self { tz }
    }

    pub fn from_name(name: &str) -> Result<Self, String> {
        name.parse::<Tz>()
            .map(Self::new)
            .map_err(|e| format!("unknown time zone {name:?}: {e}"))
    }

    pub fn tz(&self) -> Tz {
        self.tz
    }

    pub fn to_utc(&self, local: NaiveDateTime) -> LocalTime {
        match self.tz.from_local_datetime(&local) {
            LocalResult::Single(t) => LocalTime::Unique(t.with_timezone(&Utc)),
            LocalResult::Ambiguous(a, b) => LocalTime::Ambiguous {
                earlier: a.with_timezone(&Utc).min(b.with_timezone(&Utc)),
                later: a.with_timezone(&Utc).max(b.with_timezone(&Utc)),
            },
            LocalResult::None => LocalTime::Nonexistent,
        }
    }

    pub fn to_local(&self, t: Timestamp) -> NaiveDateTime {
        t.with_timezone(&self.tz).naive_local()
    }

    /// First instant of a local date. Midnight never falls in a UK DST gap,
    /// but other zones may skip it, so step forward to the first valid time.
    pub fn start_of_day(&self, date: NaiveDate) -> Timestamp {
        let mut t = date.and_hms_opt(0, 0, 0).unwrap_or_default();
        for _ in 0..(24 * 4) {
            match self.to_utc(t) {
                LocalTime::Unique(u) => return u,
                LocalTime::Ambiguous { earlier, .. } => return earlier,
                LocalTime::Nonexistent => t += Duration::minutes(15),
            }
        }
        Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap_or_default())
    }

    /// Half-open UTC range `[start, end)` covering one local calendar day
    /// (23 h or 25 h on DST transition days).
    pub fn day_range(&self, date: NaiveDate) -> (Timestamp, Timestamp) {
        let next = date.succ_opt().unwrap_or(date);
        (self.start_of_day(date), self.start_of_day(next))
    }

    /// Split a UTC range at local midnights, e.g. to group or query per day.
    pub fn split_by_local_day(
        &self,
        start: Timestamp,
        end: Timestamp,
    ) -> Vec<(Timestamp, Timestamp)> {
        let mut out = Vec::new();
        let mut cur = start;
        while cur < end {
            let date = self.to_local(cur).date();
            let (_, day_end) = self.day_range(date);
            let seg_end = day_end.min(end);
            if seg_end <= cur {
                break; // defensive: never loop forever
            }
            out.push((cur, seg_end));
            cur = seg_end;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn london() -> RecorderClock {
        RecorderClock::from_name("Europe/London").expect("tz")
    }
    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("date")
    }
    fn utc(y: i32, m: u32, day: u32, h: u32, mi: u32) -> Timestamp {
        Utc.with_ymd_and_hms(y, m, day, h, mi, 0)
            .single()
            .expect("utc")
    }

    #[test]
    fn winter_is_gmt_summer_is_bst() {
        let c = london();
        let w = d(2026, 12, 16).and_hms_opt(12, 0, 0).expect("t");
        assert_eq!(c.to_utc(w), LocalTime::Unique(utc(2026, 12, 16, 12, 0)));
        let s = d(2026, 7, 1).and_hms_opt(12, 0, 0).expect("t");
        assert_eq!(c.to_utc(s), LocalTime::Unique(utc(2026, 7, 1, 11, 0)));
    }

    #[test]
    fn bst_start_gap_is_nonexistent_and_day_is_23h() {
        let c = london();
        // 2026-03-29: 01:00 GMT -> 02:00 BST
        let gap = d(2026, 3, 29).and_hms_opt(1, 30, 0).expect("t");
        assert_eq!(c.to_utc(gap), LocalTime::Nonexistent);
        let (s, e) = c.day_range(d(2026, 3, 29));
        assert_eq!(e - s, Duration::hours(23));
    }

    #[test]
    fn bst_end_overlap_is_ambiguous_and_day_is_25h() {
        let c = london();
        // 2026-10-25: 02:00 BST -> 01:00 GMT
        let dup = d(2026, 10, 25).and_hms_opt(1, 30, 0).expect("t");
        assert_eq!(
            c.to_utc(dup),
            LocalTime::Ambiguous {
                earlier: utc(2026, 10, 25, 0, 30),
                later: utc(2026, 10, 25, 1, 30)
            }
        );
        let (s, e) = c.day_range(d(2026, 10, 25));
        assert_eq!(e - s, Duration::hours(25));
    }

    #[test]
    fn split_midnight_spanning_range() {
        let c = london();
        // 22:00 on 16 Dec to 02:00 on 18 Dec (GMT == UTC in winter)
        let parts = c.split_by_local_day(utc(2026, 12, 16, 22, 0), utc(2026, 12, 18, 2, 0));
        assert_eq!(
            parts,
            vec![
                (utc(2026, 12, 16, 22, 0), utc(2026, 12, 17, 0, 0)),
                (utc(2026, 12, 17, 0, 0), utc(2026, 12, 18, 0, 0)),
                (utc(2026, 12, 18, 0, 0), utc(2026, 12, 18, 2, 0)),
            ]
        );
    }

    #[test]
    fn split_across_bst_end_uses_local_midnight() {
        let c = london();
        let parts = c.split_by_local_day(utc(2026, 10, 24, 12, 0), utc(2026, 10, 26, 12, 0));
        // Local midnight 25 Oct is 23:00 UTC on 24 Oct (BST); 26 Oct is 00:00 UTC (GMT).
        assert_eq!(parts[0].1, utc(2026, 10, 24, 23, 0));
        assert_eq!(
            parts[1],
            (utc(2026, 10, 24, 23, 0), utc(2026, 10, 26, 0, 0))
        );
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn unknown_zone_rejected() {
        assert!(RecorderClock::from_name("Mars/Olympus").is_err());
    }
}
