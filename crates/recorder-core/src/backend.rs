use async_trait::async_trait;

use crate::error::BackendError;
use crate::model::*;

pub type Result<T> = std::result::Result<T, BackendError>;

/// Conceptual backend contract (spec §6.1). `Session` is backend-defined.
///
/// This is a contract, not a wire format: implementations must be backed by
/// verified recorder behavior (see the protocol-discovery capability).
#[async_trait]
pub trait RecorderBackend: Send + Sync {
    type Session: Send + Sync;

    async fn connect(
        &self,
        config: &ConnectionConfig,
        creds: &Credentials,
    ) -> Result<Self::Session>;
    async fn get_capabilities(&self, s: &Self::Session) -> Result<Capabilities>;
    async fn list_channels(&self, s: &Self::Session) -> Result<Vec<Channel>>;
    async fn open_live_stream(
        &self,
        s: &Self::Session,
        channel: ChannelId,
        quality: StreamQuality,
    ) -> Result<LiveSource>;
    async fn close_live_stream(&self, s: &Self::Session, handle: SessionHandle) -> Result<()>;
    async fn get_archive_bounds(&self, s: &Self::Session) -> Result<Option<TimeRange>>;
    async fn search_recordings(
        &self,
        s: &Self::Session,
        query: &RecordingQuery,
        cursor: Option<OpaqueCursor>,
    ) -> Result<RecordingPage>;
    async fn open_recording(
        &self,
        s: &Self::Session,
        id: &RecordingId,
        offset: std::time::Duration,
    ) -> Result<PlaybackSource>;
    async fn close_recording(&self, s: &Self::Session, handle: SessionHandle) -> Result<()>;
    async fn disconnect(&self, s: Self::Session) -> Result<()>;
}
