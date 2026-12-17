//! [`Core`]: the one object the app creates. It owns the Tokio runtime, the
//! password vault, the profile file and the recorder session.
//!
//! Work spawned on the runtime holds only the [`Inner`] state, never the
//! [`Core`], so the runtime is never dropped from one of its own threads.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use recorder_core::secrets::{Lookup, PasswordVault, SaveOutcome};
use recorder_core::{Capabilities, Channel, Credentials, Profile};

use crate::profile::ProfileData;
use crate::secrets::{ForeignStore, PasswordSaved, PasswordStatus, SecretStore};
use crate::CoreError;

const PROFILE_FILE: &str = "profile.json";

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Which recorder implementation the core talks to.
#[derive(Clone)]
pub(crate) enum Backend {
    #[cfg_attr(feature = "demo", allow(dead_code))]
    Swann,
    /// The demo flavour: synthetic cameras and recordings, no network.
    #[cfg(feature = "demo")]
    Demo,
    /// Synthetic recorders for tests, with their live streams.
    #[cfg(test)]
    Mock {
        make: Arc<dyn Fn() -> test_support::MockBackend + Send + Sync>,
        live: viewer_core::live::StreamOpener,
        replay: viewer_core::playback::Opener,
    },
}

impl Backend {
    /// Opens the session's live streams.
    pub(crate) fn stream_opener(&self, session: &Session) -> viewer_core::live::StreamOpener {
        match self {
            Self::Swann => {
                let env = viewer_core::live::StreamEnv::rtsp(
                    session.profile.connection.clone(),
                    session.creds.clone(),
                    Arc::new(|| {}),
                );
                env.open
            }
            #[cfg(feature = "demo")]
            Self::Demo => Arc::new(viewer_core::demo::live_source),
            #[cfg(test)]
            Self::Mock { live, .. } => live.clone(),
        }
    }

    /// Opens recordings over one kept-alive sign-in, shared by playback and
    /// downloads (the recorder refuses a second sign-in replaying).
    pub(crate) fn replay_opener(
        &self,
        profile: &Profile,
        creds: &Credentials,
    ) -> viewer_core::playback::Opener {
        match self {
            Self::Swann => viewer_core::playback::replay_opener(
                profile.connection.clone(),
                creds.clone(),
                Arc::new(|| {}),
            ),
            #[cfg(feature = "demo")]
            Self::Demo => viewer_core::demo::opener(Arc::new(|| {})),
            #[cfg(test)]
            Self::Mock { replay, .. } => replay.clone(),
        }
    }

    pub(crate) fn is_demo(&self) -> bool {
        #[cfg(feature = "demo")]
        return matches!(self, Self::Demo);
        #[cfg(not(feature = "demo"))]
        false
    }

    /// Starts searches on the session's recorder.
    pub(crate) fn search_starter(&self, session: &Session) -> viewer_core::search::Starter {
        let (config, creds) = (session.profile.connection.clone(), session.creds.clone());
        let wake: viewer_core::Wake = Arc::new(|| {});
        match self {
            Self::Swann => {
                viewer_core::search::starter(swann::backend::SwannBackend::new, config, creds, wake)
            }
            #[cfg(feature = "demo")]
            Self::Demo => viewer_core::demo::starter(wake),
            #[cfg(test)]
            Self::Mock { make, .. } => {
                let make = make.clone();
                viewer_core::search::starter(move || make(), config, creds, wake)
            }
        }
    }
}

/// A signed-in recorder: what the live, search and playback handles use.
#[derive(Clone)]
pub(crate) struct Session {
    pub profile: Profile,
    pub creds: Credentials,
    pub capabilities: Capabilities,
    pub channels: Vec<Channel>,
    pub opener: viewer_core::playback::Opener,
}

pub(crate) struct Inner {
    pub backend: Backend,
    profile_path: PathBuf,
    vault: Mutex<PasswordVault>,
    pub session: Mutex<Option<Session>>,
    pub live: Arc<crate::live::Live>,
    /// The last search's recordings by id, to play or download them.
    pub recordings: Arc<Mutex<std::collections::HashMap<String, recorder_core::Recording>>>,
    /// The open playback, if any: opening another closes it.
    pub playback: Mutex<Option<std::sync::Weak<crate::playback::Shared>>>,
}

#[derive(uniffi::Object)]
pub struct Core {
    runtime: tokio::runtime::Runtime,
    inner: Arc<Inner>,
}

#[uniffi::export]
impl Core {
    /// `config_dir` holds the profile, `log_dir` the log files (both
    /// app-private). `secret_store` is `None` where no key can be made.
    #[uniffi::constructor]
    pub fn new(
        config_dir: String,
        log_dir: String,
        secret_store: Option<Arc<dyn SecretStore>>,
    ) -> Result<Arc<Self>, CoreError> {
        #[cfg(feature = "demo")]
        let backend = Backend::Demo;
        #[cfg(not(feature = "demo"))]
        let backend = Backend::Swann;
        Self::with_backend(config_dir, log_dir, secret_store, backend)
    }

    /// The saved settings, or the defaults before the first save.
    pub fn load_profile(&self) -> Result<ProfileData, CoreError> {
        Ok(ProfileData::from(&self.inner.profile()?))
    }

    /// Validate and save the settings. Turning password saving off, or
    /// changing the account or address, removes the saved password.
    pub fn save_profile(&self, profile: ProfileData) -> Result<(), CoreError> {
        let old = self.inner.profile()?;
        let new = profile.apply(&old)?;
        let account_changed =
            old.username != new.username || old.connection.host != new.connection.host;
        if old.save_password && (!new.save_password || account_changed) {
            if let Err(e) = self.inner.vault().forget(&old) {
                tracing::warn!("could not remove the saved password: {e}");
            }
        }
        new.save(&self.inner.profile_path)
            .map_err(|e| CoreError::Profile {
                message: e.to_string(),
            })
    }

    /// Whether the app has to ask for the password before connecting.
    pub fn password_status(&self) -> Result<PasswordStatus, CoreError> {
        let profile = self.inner.profile()?;
        Ok(match self.inner.vault().lookup(&profile) {
            Lookup::Found(_) => PasswordStatus::Available,
            Lookup::Prompt { reason } => PasswordStatus::Needed {
                reason: reason.map(|r| r.to_string()),
            },
        })
    }

    /// Forget the session and saved password.
    pub fn forget_password(&self) -> Result<(), CoreError> {
        let profile = self.inner.profile()?;
        self.inner
            .vault()
            .forget(&profile)
            .map_err(|e| CoreError::Internal {
                message: e.to_string(),
            })
    }
}

impl Core {
    pub(crate) fn with_backend(
        config_dir: String,
        log_dir: String,
        secret_store: Option<Arc<dyn SecretStore>>,
        backend: Backend,
    ) -> Result<Arc<Self>, CoreError> {
        let internal = |what: &str, e: std::io::Error| CoreError::Internal {
            message: format!("{what}: {e}"),
        };
        let (config_dir, log_dir) = (PathBuf::from(config_dir), PathBuf::from(log_dir));
        std::fs::create_dir_all(&config_dir).map_err(|e| internal("settings folder", e))?;
        std::fs::create_dir_all(&log_dir).map_err(|e| internal("log folder", e))?;
        crate::logging::init(&log_dir);
        tracing::info!("swann-dvr-viewer core {}", env!("CARGO_PKG_VERSION"));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("core")
            .enable_all()
            .build()
            .map_err(|e| internal("runtime", e))?;
        let store = secret_store.map(|s| Box::new(ForeignStore(s)) as _);
        let profile_path = config_dir.join(PROFILE_FILE);
        #[cfg(feature = "demo")]
        if matches!(backend, Backend::Demo) && !profile_path.exists() {
            viewer_core::demo::profile()
                .save(&profile_path)
                .map_err(|e| CoreError::Profile {
                    message: e.to_string(),
                })?;
        }
        Ok(Arc::new(Self {
            runtime,
            inner: Arc::new(Inner {
                backend,
                profile_path,
                vault: Mutex::new(PasswordVault::new(store)),
                session: Mutex::new(None),
                live: Arc::default(),
                recordings: Arc::default(),
                playback: Mutex::new(None),
            }),
        }))
    }

    pub(crate) fn inner(&self) -> &Arc<Inner> {
        &self.inner
    }

    /// Run `work` on the core's runtime and wait for it from any executor.
    pub(crate) async fn spawn<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T, CoreError>> + Send + 'static,
    {
        self.runtime
            .spawn(work)
            .await
            .map_err(|e| CoreError::Internal {
                message: format!("background task: {e}"),
            })?
    }
}

#[cfg(test)]
impl Core {
    pub(crate) fn runtime(&self) -> &tokio::runtime::Runtime {
        &self.runtime
    }

    pub(crate) fn profile(&self) -> Result<Profile, CoreError> {
        self.inner.profile()
    }

    pub(crate) fn remember(&self, profile: &Profile, password: &str) -> PasswordSaved {
        self.inner.remember(profile, password)
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        // Close live streams before the runtime goes.
        self.inner.live.shutdown();
    }
}

impl Inner {
    pub(crate) fn profile(&self) -> Result<Profile, CoreError> {
        Profile::load(&self.profile_path).map_err(|e| CoreError::Profile {
            message: e.to_string(),
        })
    }

    pub(crate) fn vault(&self) -> MutexGuard<'_, PasswordVault> {
        lock(&self.vault)
    }

    /// Keep a password that authenticated, saving it if the user opted in.
    pub(crate) fn remember(&self, profile: &Profile, password: &str) -> PasswordSaved {
        match self.vault().remember(profile, password) {
            SaveOutcome::SessionOnly => PasswordSaved::SessionOnly,
            SaveOutcome::Stored => PasswordSaved::Stored,
            SaveOutcome::NotStored(e) => PasswordSaved::NotStored {
                reason: e.to_string(),
            },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::SecretStoreError;

    /// Held by tests that open replays: the open-session count is global.
    pub(crate) static REPLAYS: Mutex<()> = Mutex::new(());

    pub(crate) struct TempDir(pub PathBuf);
    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("mobile-ffi-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            Self(p)
        }
        pub(crate) fn path(&self, sub: &str) -> String {
            self.0.join(sub).display().to_string()
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The Kotlin store, in memory; `broken` fails every call.
    #[derive(Default)]
    pub(crate) struct FakeStore {
        pub entries: Mutex<HashMap<String, String>>,
        pub broken: bool,
    }
    impl SecretStore for FakeStore {
        fn get(&self, account: String) -> Result<Option<String>, SecretStoreError> {
            if self.broken {
                return Err(SecretStoreError::Unavailable {
                    reason: "key invalidated".into(),
                });
            }
            Ok(lock(&self.entries).get(&account).cloned())
        }
        fn set(&self, account: String, secret: String) -> Result<(), SecretStoreError> {
            if self.broken {
                return Err(SecretStoreError::Unavailable {
                    reason: "key invalidated".into(),
                });
            }
            lock(&self.entries).insert(account, secret);
            Ok(())
        }
        fn delete(&self, account: String) -> Result<(), SecretStoreError> {
            lock(&self.entries).remove(&account);
            Ok(())
        }
    }

    pub(crate) fn core(dir: &TempDir, store: Option<Arc<dyn SecretStore>>) -> Arc<Core> {
        Core::new(dir.path("files"), dir.path("logs"), store).expect("core")
    }

    #[test]
    fn core_starts_with_its_folders_runtime_and_default_profile() {
        let dir = TempDir::new("new");
        let core = core(&dir, None);
        assert!(dir.0.join("files").is_dir() && dir.0.join("logs").is_dir());
        assert_eq!(core.runtime().block_on(async { 1 + 1 }), 2);
        let p = core.load_profile().expect("profile");
        assert_eq!(p.channels.len(), 8);
        assert!(!p.save_password, "saving the password is opt-in");
    }
}
