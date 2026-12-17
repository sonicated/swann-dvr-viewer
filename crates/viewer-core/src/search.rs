//! Runs searches off the UI thread: sign in, plan, stream progress back.

use std::sync::mpsc::Sender;
use std::sync::Arc;

use recorder_core::backend::RecorderBackend;
use recorder_core::planner::{self, AllRetained, CancelToken, PlannerConfig};
use recorder_core::search::SearchResults;
use recorder_core::time::RecorderClock;
use recorder_core::{
    BackendError, ChannelId, ConnectionConfig, Credentials, RecordingKind, RecordingQuery,
};

use crate::Wake;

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
