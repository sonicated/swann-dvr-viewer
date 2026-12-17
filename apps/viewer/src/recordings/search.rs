//! Runs searches off the UI thread: sign in, plan, stream progress back.

use std::sync::mpsc::Sender;
use std::sync::Arc;

use eframe::egui;
use recorder_core::backend::RecorderBackend;
use recorder_core::planner::{self, AllRetained, CancelToken, PlannerConfig};
use recorder_core::search::SearchResults;
use recorder_core::time::RecorderClock;
use recorder_core::{BackendError, ConnectionConfig, Credentials, RecordingQuery};

use super::model::SearchRequest;

#[derive(Debug)]
pub enum SearchUpdate {
    Progress(SearchResults),
    Done(Result<SearchResults, BackendError>),
    NeedsRange(String),
}

/// Starts one search; updates arrive on the sender until `Done` or
/// `NeedsRange`. Cancelling stops further requests.
pub type Starter = Arc<dyn Fn(SearchRequest, CancelToken, Sender<SearchUpdate>) + Send + Sync>;

pub fn starter<B, F>(
    make_backend: F,
    config: ConnectionConfig,
    creds: Credentials,
    repaint: egui::Context,
) -> Starter
where
    B: RecorderBackend + 'static,
    F: Fn() -> B + Send + Sync + 'static,
{
    let make_backend = Arc::new(make_backend);
    Arc::new(move |request, cancel, tx| {
        let (make, config, creds, repaint) = (
            make_backend.clone(),
            config.clone(),
            creds.clone(),
            repaint.clone(),
        );
        let fail_tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("search".into())
            .spawn(move || {
                let notify = |u: SearchUpdate| {
                    let _ = tx.send(u);
                    repaint.request_repaint();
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
