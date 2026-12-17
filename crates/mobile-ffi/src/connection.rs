//! Test Connection, connect and disconnect (recorder-connection spec). The
//! checks are the shared `recorder_core::connection` ones; each result also
//! carries the desktop's wording so both apps say the same thing.

use std::sync::Arc;

use recorder_core::backend::RecorderBackend;
use recorder_core::connection::{self, Check};
use recorder_core::secrets::Lookup;
use recorder_core::{BackendError, Capabilities, Channel, Credentials, Profile, StreamQuality};

use crate::core::{lock, Backend, Inner, Session};
use crate::profile::ProfileData;
use crate::secrets::PasswordSaved;
use crate::{Core, CoreError};

/// Run `$body` with `$b` bound to the core's backend.
macro_rules! with_backend {
    ($backend:expr, |$b:ident| $body:expr) => {
        match $backend {
            Backend::Swann => {
                let $b = swann::backend::SwannBackend::new();
                $body
            }
            #[cfg(feature = "demo")]
            Backend::Demo => {
                let $b = viewer_core::demo::backend();
                $body
            }
            #[cfg(test)]
            Backend::Mock { make, .. } => {
                let $b = make();
                $body
            }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CameraInfo {
    pub id: u8,
    /// The user's name, else the recorder's, else `CHn`.
    pub name: String,
    /// Whether the recorder reports a camera; `None` if it does not say.
    pub available: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecorderInfo {
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub live: bool,
    /// Recording search; `false` on firmware that is not verified.
    pub search: bool,
    pub replay: bool,
    pub seek: bool,
    /// The main stream is verified, so an enlarged camera may use it.
    pub verified_main_stream: bool,
    /// Synthetic data: the app must show a persistent marker.
    pub is_mock: bool,
    /// Why anything is unavailable.
    pub notes: Vec<String>,
    pub cameras: Vec<CameraInfo>,
}

impl RecorderInfo {
    fn new(caps: &Capabilities, channels: &[Channel], profile: &Profile) -> Self {
        Self {
            model: caps.model.clone(),
            firmware: caps.firmware.clone(),
            live: caps.live,
            search: caps.archive_search,
            replay: caps.replay,
            seek: caps.seek,
            verified_main_stream: caps.verified_live_streams.contains(&StreamQuality::Main),
            is_mock: caps.is_mock,
            notes: caps.notes.clone(),
            cameras: recorder_core::ChannelId::all()
                .map(|id| {
                    let device = channels.iter().find(|c| c.id == id);
                    CameraInfo {
                        id: id.get(),
                        name: profile.display_name(id, device),
                        available: device.and_then(|c| c.available),
                    }
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CheckResult {
    /// Exercised successfully.
    Available,
    /// Not offered by the recorder, or unverified on this firmware.
    Unavailable { reason: String },
    /// Offered, but exercising it failed.
    Failed { error: CoreError },
    /// Offered, but could not be exercised.
    NotChecked { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CheckReport {
    pub result: CheckResult,
    /// The result in the desktop's words.
    pub text: String,
}

impl From<Check> for CheckReport {
    fn from(c: Check) -> Self {
        let text = c.to_string();
        let result = match c {
            Check::Available => CheckResult::Available,
            Check::Unavailable(reason) => CheckResult::Unavailable { reason },
            Check::Failed(e) => CheckResult::Failed { error: e.into() },
            Check::NotChecked(reason) => CheckResult::NotChecked { reason },
        };
        Self { result, text }
    }
}

/// Live viewing, recording search and replay, each checked separately.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConnectionReport {
    pub recorder: RecorderInfo,
    /// The camera the checks used.
    pub probe_channel: u8,
    pub live: CheckReport,
    pub search: CheckReport,
    pub replay: CheckReport,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Connected {
    pub recorder: RecorderInfo,
    /// Where an entered password was kept; `None` if none was entered.
    pub password: Option<PasswordSaved>,
}

/// Credentials for `profile`: the entered password, else the session's or
/// saved one; the bool says it was entered.
fn credentials(
    inner: &Inner,
    profile: &Profile,
    password: Option<String>,
) -> Result<(Credentials, bool), CoreError> {
    if inner.backend.is_demo() {
        return Ok((Credentials::new("demo", ""), false));
    }
    if let Some(pw) = password {
        return Ok((Credentials::new(profile.username.clone(), pw), true));
    }
    match inner.vault().lookup(profile) {
        Lookup::Found(c) => Ok((c, false)),
        Lookup::Prompt { reason } => Err(CoreError::PasswordNeeded {
            reason: reason.map(|r| r.to_string()),
        }),
    }
}

/// The demo's own capabilities, instead of the mock's marked ones.
fn demo_capabilities(inner: &Inner) -> Option<Capabilities> {
    #[cfg(feature = "demo")]
    if inner.backend.is_demo() {
        return Some(viewer_core::demo::capabilities());
    }
    let _ = inner;
    None
}

async fn sign_in<B: RecorderBackend>(
    backend: &B,
    profile: &Profile,
    creds: &Credentials,
) -> Result<(Capabilities, Vec<Channel>), BackendError> {
    let session = backend.connect(&profile.connection, creds).await?;
    let caps = backend.get_capabilities(&session).await;
    let channels = backend.list_channels(&session).await.unwrap_or_default();
    let _ = backend.disconnect(session).await;
    Ok((caps?, channels))
}

#[uniffi::export]
impl Core {
    /// Check `profile` (e.g. unsaved settings) against the recorder. Uses
    /// `password` if given, else the session's or saved one.
    pub async fn test_connection(
        self: Arc<Self>,
        profile: ProfileData,
        password: Option<String>,
    ) -> Result<ConnectionReport, CoreError> {
        let inner = self.inner().clone();
        let draft = profile.apply(&inner.profile()?)?;
        let (creds, _) = credentials(&inner, &draft, password)?;
        tracing::info!("testing the connection to {}", draft.connection.host);
        self.spawn(async move {
            let report = with_backend!(&inner.backend, |b| {
                connection::test_connection(&b, &draft, &creds, chrono::Utc::now()).await
            })
            .inspect_err(|e| tracing::warn!("connection test failed: {e}"))?;
            tracing::info!(
                "connection test: live {}, search {}, replay {}",
                report.live,
                report.search,
                report.replay
            );
            let caps = demo_capabilities(&inner).unwrap_or(report.capabilities);
            Ok(ConnectionReport {
                recorder: RecorderInfo::new(&caps, &report.channels, &draft),
                probe_channel: report.probe_channel.get(),
                live: report.live.into(),
                search: report.search.into(),
                replay: report.replay.into(),
            })
        })
        .await
    }

    /// Sign in with the saved settings. An entered `password` is kept once it
    /// authenticated (saved too if the user opted in); a saved password the
    /// recorder rejects is forgotten for this session, and never retried.
    pub async fn connect(
        self: Arc<Self>,
        password: Option<String>,
    ) -> Result<Connected, CoreError> {
        let inner = self.inner().clone();
        let profile = inner.profile()?;
        let (creds, entered) = credentials(&inner, &profile, password)?;
        let c = &profile.connection;
        tracing::info!(
            "signing in to {}:{} as {}",
            c.host,
            c.client_port,
            profile.username
        );
        self.spawn(async move {
            let signed_in = with_backend!(&inner.backend, |b| sign_in(&b, &profile, &creds).await);
            let (capabilities, channels) = match signed_in {
                Ok((caps, channels)) => (demo_capabilities(&inner).unwrap_or(caps), channels),
                Err(e) => {
                    tracing::warn!("sign-in failed: {e}");
                    if e.is_terminal_auth() {
                        inner.vault().clear_session();
                    }
                    return Err(e.into());
                }
            };
            let password = entered.then(|| inner.remember(&profile, creds.expose_password()));
            let recorder = RecorderInfo::new(&capabilities, &channels, &profile);
            let opener = inner.backend.replay_opener(&profile, &creds);
            *lock(&inner.session) = Some(Session {
                profile,
                creds,
                capabilities,
                channels,
                opener,
            });
            Ok(Connected { recorder, password })
        })
        .await
    }

    /// Forget the recorder session. Open live, search, playback and download
    /// handles keep working until closed.
    pub fn disconnect(&self) {
        *lock(&self.inner().session) = None;
    }

    /// The connected recorder, if any.
    pub fn recorder(&self) -> Option<RecorderInfo> {
        lock(&self.inner().session)
            .as_ref()
            .map(|s| RecorderInfo::new(&s.capabilities, &s.channels, &s.profile))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::future::Future;

    use test_support::{Faults, MockBackend};

    use super::*;
    use crate::core::tests::{FakeStore, TempDir};
    use crate::{PasswordStatus, SecretStore};

    const PW: &str = "connection-test-password";

    /// Await `f` from outside the core's runtime, as Kotlin does.
    pub(crate) fn wait<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(f)
    }

    /// A core over a mock recorder set up by `faults`.
    pub(crate) fn mock_core(
        dir: &TempDir,
        faults: impl Fn() -> Faults + Send + Sync + 'static,
    ) -> Arc<Core> {
        mock_core_with(dir, faults, Arc::new(viewer_core::demo::live_source))
    }

    /// A core over a mock recorder whose live streams come from `live`.
    pub(crate) fn mock_core_with(
        dir: &TempDir,
        faults: impl Fn() -> Faults + Send + Sync + 'static,
        live: viewer_core::live::StreamOpener,
    ) -> Arc<Core> {
        let store: Arc<dyn SecretStore> = Arc::new(FakeStore::default());
        let make = move || {
            let m = MockBackend::new(MockBackend::default_channels(), Vec::new());
            *m.faults.lock().unwrap_or_else(|p| p.into_inner()) = faults();
            m
        };
        Core::with_backend(
            dir.path("files"),
            dir.path("logs"),
            Some(store),
            Backend::Mock {
                make: Arc::new(make),
                live,
                replay: viewer_core::demo::opener(Arc::new(|| {})),
            },
        )
        .expect("core")
    }

    fn draft(core: &Core) -> ProfileData {
        core.load_profile().expect("profile")
    }

    #[test]
    fn live_only_shows_search_and_replay_unavailable_with_a_reason() {
        let dir = TempDir::new("live-only");
        let core = mock_core(&dir, || Faults {
            capabilities: Some(Capabilities {
                live: true,
                notes: vec!["archive interface not verified on this firmware".into()],
                ..Default::default()
            }),
            ..Default::default()
        });
        let r = wait(core.clone().test_connection(draft(&core), Some(PW.into()))).expect("report");
        assert_eq!(r.live.result, CheckResult::Available);
        for c in [&r.search, &r.replay] {
            assert!(
                matches!(&c.result, CheckResult::Unavailable { reason } if reason.contains("not verified")),
                "{c:?}"
            );
            assert!(c.text.starts_with("unavailable"));
        }
        assert!(r.recorder.is_mock);
    }

    #[test]
    fn invalid_credentials_are_reported_and_not_kept() {
        let dir = TempDir::new("bad-creds");
        let core = mock_core(&dir, || Faults {
            connect_error: Some(BackendError::InvalidCredentials),
            ..Default::default()
        });
        let test = wait(core.clone().test_connection(draft(&core), Some(PW.into())));
        assert_eq!(test, Err(CoreError::InvalidCredentials));
        let connect = wait(core.clone().connect(Some(PW.into())));
        assert_eq!(connect, Err(CoreError::InvalidCredentials));
        assert_eq!(core.recorder(), None);
        assert_eq!(
            core.password_status(),
            Ok(PasswordStatus::Needed { reason: None }),
            "a rejected password is not remembered"
        );
    }

    #[test]
    fn insufficient_permission_names_the_permission_and_is_distinct() {
        let dir = TempDir::new("permission");
        let core = mock_core(&dir, || Faults {
            live_error: Some(BackendError::PermissionDenied("live view".into())),
            ..Default::default()
        });
        let r = wait(core.clone().test_connection(draft(&core), Some(PW.into()))).expect("report");
        assert_eq!(
            r.live.result,
            CheckResult::Failed {
                error: CoreError::PermissionDenied {
                    what: "live view".into()
                }
            }
        );
        assert!(
            r.live.text.contains("not allowed to use live view"),
            "{}",
            r.live.text
        );
        assert!(!r.live.text.contains("rejected the username"));
        assert_eq!(
            r.search.result,
            CheckResult::Available,
            "checked separately"
        );
    }

    #[test]
    fn connect_keeps_the_session_and_the_entered_password() {
        let dir = TempDir::new("connect");
        let core = mock_core(&dir, Faults::default);
        assert!(matches!(
            wait(core.clone().connect(None)),
            Err(CoreError::PasswordNeeded { reason: None })
        ));
        let c = wait(core.clone().connect(Some(PW.into()))).expect("connect");
        assert_eq!(c.password, Some(PasswordSaved::SessionOnly));
        assert_eq!(c.recorder.cameras.len(), 8);
        assert_eq!(
            c.recorder.cameras[4].available,
            Some(false),
            "CH5 has no camera"
        );
        assert_eq!(core.password_status(), Ok(PasswordStatus::Available));
        assert!(core.recorder().is_some());
        // Reconnecting uses the session password without asking.
        let again = wait(core.clone().connect(None)).expect("reconnect");
        assert_eq!(again.password, None);
        core.disconnect();
        assert_eq!(core.recorder(), None);
        assert_eq!(
            c.recorder.cameras[0].name, "Camera 1",
            "the recorder's label"
        );
    }
}
