//! Search query planning and execution (design decision 7): split a query
//! into channel × time-window branches, run them with bounded concurrency,
//! retry transient failures with backoff, honour cancellation, and merge the
//! pages into [`SearchResults`] so completeness is computed, never assumed.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::stream::{self, StreamExt};

use crate::backend::RecorderBackend;
use crate::search::{NextPage, PageTraversal, SearchResults};
use crate::time::RecorderClock;
use crate::{BackendError, ChannelId, Completeness, RecordingQuery, Timestamp};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannerConfig {
    /// Longest window per request; windows also break at recorder-local
    /// midnight. The Swann DVR answers a day at once (archive.md).
    pub window: chrono::Duration,
    /// Branches in flight at once; clamped to 1–2 (spec "Responsive,
    /// scalable list").
    pub concurrency: usize,
    /// Tries per request for transient errors (timeouts, unreachable).
    pub max_attempts: u32,
    pub backoff_initial: Duration,
    pub backoff_max: Duration,
    /// Pages followed per branch before reporting it partial.
    pub max_pages: u32,
}

impl Default for PlannerConfig {
    fn default() -> Self {
        Self {
            window: chrono::Duration::days(1),
            concurrency: 2,
            max_attempts: 3,
            backoff_initial: Duration::from_secs(1),
            backoff_max: Duration::from_secs(8),
            max_pages: 1000,
        }
    }
}

/// One request series: one channel, one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Branch {
    pub channel: ChannelId,
    pub start: Timestamp,
    pub end: Timestamp,
}

/// Branches for `query`, newest window first, channels in order within a
/// window. Windows are half-open and tile the query range exactly.
pub fn plan(query: &RecordingQuery, clock: &RecorderClock, cfg: &PlannerConfig) -> Vec<Branch> {
    let step = cfg.window.max(chrono::Duration::minutes(1));
    let mut windows = Vec::new();
    for (day_start, day_end) in clock.split_by_local_day(query.start, query.end) {
        let mut s = day_start;
        while s < day_end {
            let e = (s + step).min(day_end);
            windows.push((s, e));
            s = e;
        }
    }
    windows.reverse();
    let mut channels = query.channels.clone();
    channels.sort();
    channels.dedup();
    windows
        .into_iter()
        .flat_map(|(start, end)| {
            channels.iter().map(move |&channel| Branch {
                channel,
                start,
                end,
            })
        })
        .collect()
}

/// Shared cancel flag; once set, no further requests are issued.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

fn backoff(cfg: &PlannerConfig, attempt: u32) -> Duration {
    let factor = 2u32.saturating_pow(attempt.saturating_sub(1));
    cfg.backoff_initial
        .saturating_mul(factor)
        .min(cfg.backoff_max)
}

enum BranchEnd {
    Done(Completeness),
    /// Credentials or permission: the whole search stops.
    Fatal(BackendError),
}

struct BranchResult {
    items: Vec<crate::Recording>,
    end: BranchEnd,
}

async fn run_branch<B, S, F>(
    backend: &B,
    session: &B::Session,
    base: &RecordingQuery,
    branch: Branch,
    cfg: &PlannerConfig,
    cancel: &CancelToken,
    sleep: &S,
) -> BranchResult
where
    B: RecorderBackend,
    S: Fn(Duration) -> F,
    F: Future<Output = ()>,
{
    let query = RecordingQuery {
        channels: vec![branch.channel],
        start: branch.start,
        end: branch.end,
        kind: base.kind,
    };
    let mut items = Vec::new();
    let mut pages = PageTraversal::new(cfg.max_pages);
    let mut cursor = None;
    loop {
        let mut attempt = 0;
        let page = loop {
            if cancel.is_cancelled() {
                return BranchResult {
                    items,
                    end: BranchEnd::Done(Completeness::Partial("cancelled".into())),
                };
            }
            attempt += 1;
            match backend
                .search_recordings(session, &query, cursor.clone())
                .await
            {
                Ok(p) => break p,
                Err(e) if e.is_terminal_auth() => {
                    return BranchResult {
                        items,
                        end: BranchEnd::Fatal(e),
                    }
                }
                Err(e) if e.is_transient() && attempt < cfg.max_attempts => {
                    sleep(backoff(cfg, attempt)).await;
                }
                Err(e) => {
                    let reason = format!(
                        "{} {}–{}: {e}",
                        branch.channel,
                        branch.start.format("%Y-%m-%d %H:%M"),
                        branch.end.format("%H:%M")
                    );
                    return BranchResult {
                        items,
                        end: BranchEnd::Done(Completeness::Partial(reason)),
                    };
                }
            }
        };
        let own_partial = match &page.completeness {
            Completeness::Partial(r) => Some(r.clone()),
            Completeness::Complete => None,
        };
        items.extend(page.items);
        let next = pages.after_page(page.next_cursor);
        match (next, own_partial) {
            (NextPage::Fetch(c), _) => cursor = Some(c),
            (_, Some(r)) => {
                return BranchResult {
                    items,
                    end: BranchEnd::Done(Completeness::Partial(r)),
                }
            }
            (done, None) => {
                let end = Completeness::from_next(&done).unwrap_or(Completeness::Complete);
                return BranchResult {
                    items,
                    end: BranchEnd::Done(end),
                };
            }
        }
    }
}

/// Run `query`: returns the merged results (complete, partial or cancelled),
/// or the authentication/permission error that stopped the search.
/// `on_progress` sees the results after each finished branch; `sleep`
/// provides the backoff delay (e.g. `tokio::time::sleep`).
#[allow(clippy::too_many_arguments)]
pub async fn run<B, S, F>(
    backend: &B,
    session: &B::Session,
    query: &RecordingQuery,
    clock: &RecorderClock,
    cfg: &PlannerConfig,
    cancel: &CancelToken,
    sleep: S,
    mut on_progress: impl FnMut(&SearchResults),
) -> Result<SearchResults, BackendError>
where
    B: RecorderBackend,
    S: Fn(Duration) -> F,
    F: Future<Output = ()>,
{
    if query.start >= query.end {
        return Err(BackendError::Protocol(
            "empty or inverted time range".into(),
        ));
    }
    let branches = plan(query, clock, cfg);
    let mut results = SearchResults::new(query.clone(), branches.len());
    let concurrency = cfg.concurrency.clamp(1, 2);
    let sleep = &sleep;
    let mut running = stream::iter(branches)
        .map(|b| run_branch(backend, session, query, b, cfg, cancel, sleep))
        .buffered(concurrency);
    while let Some(r) = running.next().await {
        if cancel.is_cancelled() {
            results.add_page(r.items);
            results.cancel();
            break;
        }
        results.add_page(r.items);
        match r.end {
            BranchEnd::Done(c) => results.branch_done(c),
            BranchEnd::Fatal(e) => return Err(e),
        }
        on_progress(&results);
    }
    Ok(results)
}

/// The range for an "All retained footage" search (spec "Whole-archive
/// browsing with honest completeness").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllRetained {
    /// The recorder reported its archive bounds; search all of them.
    Query(RecordingQuery),
    /// Bounds are unknown: the user must give a date range. The text
    /// states the limitation.
    NeedsRange(String),
}

/// Build the whole-archive query from the recorder's archive bounds, capped
/// at `now` (the recorder may still be writing). Never guesses a range.
pub async fn all_retained<B: RecorderBackend>(
    backend: &B,
    session: &B::Session,
    channels: Vec<ChannelId>,
    now: Timestamp,
) -> Result<AllRetained, BackendError> {
    let bounds = backend.get_archive_bounds(session).await?;
    // The PC clock may lag the recorder's (spec "Time handling"), so run to
    // whichever is later; the half-open end includes a recording still
    // being written.
    let range = bounds.map(|b| (b.start, b.end.max(now) + chrono::Duration::seconds(1)));
    Ok(match range {
        Some((start, end)) if start < end => AllRetained::Query(RecordingQuery {
            channels,
            start,
            end,
            kind: None,
        }),
        _ => AllRetained::NeedsRange(
            "This recorder does not report how far back its footage goes, so \"All retained \
             footage\" needs a date range: choose a start and end date."
                .into(),
        ),
    })
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::*;

    fn london() -> RecorderClock {
        RecorderClock::from_name("Europe/London").expect("tz")
    }
    fn utc(m: u32, d: u32, h: u32) -> Timestamp {
        Utc.with_ymd_and_hms(2026, m, d, h, 0, 0)
            .single()
            .expect("utc")
    }
    fn chans(v: &[u8]) -> Vec<ChannelId> {
        v.iter().filter_map(|&n| ChannelId::new(n)).collect()
    }
    fn q(start: Timestamp, end: Timestamp, ch: &[u8]) -> RecordingQuery {
        RecordingQuery {
            channels: chans(ch),
            start,
            end,
            kind: None,
        }
    }

    #[test]
    fn windows_break_at_local_midnight_and_tile_the_range() {
        let query = q(utc(12, 14, 18), utc(12, 16, 6), &[2, 1]);
        let b = plan(&query, &london(), &PlannerConfig::default());
        // 14th 18:00–24:00, all of the 15th, 16th 00:00–06:00; two channels.
        assert_eq!(b.len(), 6);
        assert_eq!(
            (b[0].start, b[0].end),
            (utc(12, 16, 0), utc(12, 16, 6)),
            "newest first"
        );
        assert_eq!(b[0].channel, chans(&[1])[0], "channels in order");
        let mut w: Vec<_> = b.iter().map(|x| (x.start, x.end)).collect();
        w.dedup();
        w.reverse();
        assert_eq!(w.first().map(|x| x.0), Some(query.start));
        assert_eq!(w.last().map(|x| x.1), Some(query.end));
        assert!(
            w.windows(2).all(|p| p[0].1 == p[1].0),
            "no gaps or overlaps"
        );
    }

    #[test]
    fn clock_change_days_and_small_windows() {
        // 25 Oct 2026: clocks go back, the local day is 25 h long.
        let query = q(utc(10, 24, 23), utc(10, 26, 0), &[1]);
        let cfg = PlannerConfig {
            window: chrono::Duration::hours(6),
            ..Default::default()
        };
        let b = plan(&query, &london(), &cfg);
        let total: i64 = b.iter().map(|x| (x.end - x.start).num_minutes()).sum();
        assert_eq!(total, (query.end - query.start).num_minutes());
        assert!(b.iter().all(|x| x.end - x.start <= cfg.window));
        assert_eq!(b.len(), 5, "25 h day in 6 h windows");
    }

    #[test]
    fn duplicate_channels_are_planned_once() {
        let b = plan(
            &q(utc(12, 1, 0), utc(12, 1, 12), &[3, 3, 1]),
            &london(),
            &PlannerConfig::default(),
        );
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        let cfg = PlannerConfig::default();
        let d: Vec<u64> = (1..=6).map(|a| backoff(&cfg, a).as_secs()).collect();
        assert_eq!(d, [1, 2, 4, 8, 8, 8]);
    }
}
