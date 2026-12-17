//! Desktop side of searching; the runner lives in `viewer-core`.

use std::sync::Arc;

use eframe::egui;
use recorder_core::backend::RecorderBackend;
use recorder_core::{ConnectionConfig, Credentials};

pub use viewer_core::search::{
    kind_label, request, row, Filters, QuickRange, SearchUpdate, Starter,
};

/// [`viewer_core::search::starter`] that repaints the UI on every update.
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
    viewer_core::search::starter(
        make_backend,
        config,
        creds,
        Arc::new(move || repaint.request_repaint()),
    )
}
