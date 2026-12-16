//! Recorder-independent models, the backend abstraction and time handling.
//!
//! Nothing here knows about any wire protocol: the conceptual contracts in the
//! spec are expressed as types and the [`backend::RecorderBackend`] trait.

pub mod backend;
pub mod error;
pub mod live;
pub mod model;
pub mod search;
pub mod time;

pub use backend::RecorderBackend;
pub use error::BackendError;
pub use model::*;
