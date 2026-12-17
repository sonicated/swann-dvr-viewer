//! The app's credential store as a Kotlin callback interface (design
//! decision 6). The policy stays the shared [`PasswordVault`]: saving is
//! opt-in, a store failure keeps the password for this session only, and
//! there is no plaintext fallback.
//!
//! [`PasswordVault`]: recorder_core::secrets::PasswordVault

use std::sync::Arc;

use recorder_core::secrets::{self, SecretError};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum SecretStoreError {
    /// No usable key, e.g. the Keystore key was invalidated.
    #[error("credential store unavailable: {reason}")]
    Unavailable { reason: String },
    #[error("credential store error: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for SecretStoreError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed { reason: e.reason }
    }
}

/// Implemented in Kotlin over the Android Keystore.
#[uniffi::export(with_foreign)]
pub trait SecretStore: Send + Sync {
    fn get(&self, account: String) -> Result<Option<String>, SecretStoreError>;
    fn set(&self, account: String, secret: String) -> Result<(), SecretStoreError>;
    /// Deleting an absent entry is not an error.
    fn delete(&self, account: String) -> Result<(), SecretStoreError>;
}

/// Whether the app must ask for the password; the password itself never
/// leaves Rust.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PasswordStatus {
    /// Known for this session, or saved and readable.
    Available,
    /// Ask the user; `reason` says why a saved password could not be used.
    Needed { reason: Option<String> },
}

/// Where an entered password was kept after it authenticated.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PasswordSaved {
    /// For this session only, as the user did not opt in.
    SessionOnly,
    /// Saved with the device's key.
    Stored,
    /// The user opted in but saving failed: kept for this session only.
    NotStored { reason: String },
}

impl From<SecretStoreError> for SecretError {
    fn from(e: SecretStoreError) -> Self {
        match e {
            SecretStoreError::Unavailable { reason } => Self::Unavailable(reason),
            SecretStoreError::Failed { reason } => Self::Failed(reason),
        }
    }
}

/// The Kotlin store behind the vault's [`secrets::SecretStore`].
pub(crate) struct ForeignStore(pub Arc<dyn SecretStore>);

impl secrets::SecretStore for ForeignStore {
    fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        self.0.get(account.into()).map_err(Into::into)
    }
    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
        self.0
            .set(account.into(), secret.into())
            .map_err(Into::into)
    }
    fn delete(&self, account: &str) -> Result<(), SecretError> {
        self.0.delete(account.into()).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::core::tests::{core, FakeStore, TempDir};
    use crate::{PasswordStatus, SecretStore};

    use super::*;

    const PW: &str = "secret-store-test-password";

    fn opted_in(core: &crate::Core) -> recorder_core::Profile {
        let mut p = core.load_profile().expect("profile");
        p.save_password = true;
        core.save_profile(p).expect("save");
        core.profile().expect("profile")
    }

    #[test]
    fn an_opted_in_password_is_saved_and_found_next_session() {
        let dir = TempDir::new("saved");
        let store = Arc::new(FakeStore::default());
        let first = core(&dir, Some(store.clone() as Arc<dyn SecretStore>));
        let profile = opted_in(&first);
        assert_eq!(first.remember(&profile, PW), PasswordSaved::Stored);
        drop(first);

        let next = core(&dir, Some(store.clone() as Arc<dyn SecretStore>));
        assert_eq!(next.password_status(), Ok(PasswordStatus::Available));
        let on_disk = std::fs::read_to_string(dir.0.join("files/profile.json")).expect("read");
        assert!(
            !on_disk.contains(PW),
            "the profile never holds the password"
        );

        // Turning saving off removes it.
        let mut p = next.load_profile().expect("profile");
        p.save_password = false;
        next.save_profile(p).expect("save");
        assert!(lock_entries(&store).is_empty());
    }

    #[test]
    fn without_opt_in_nothing_is_stored() {
        let dir = TempDir::new("session");
        let store = Arc::new(FakeStore::default());
        let c = core(&dir, Some(store.clone() as Arc<dyn SecretStore>));
        let profile = c.profile().expect("profile");
        assert_eq!(c.remember(&profile, PW), PasswordSaved::SessionOnly);
        assert_eq!(c.password_status(), Ok(PasswordStatus::Available));
        assert!(lock_entries(&store).is_empty());
        drop(c);
        let next = core(&dir, Some(store as Arc<dyn SecretStore>));
        assert_eq!(
            next.password_status(),
            Ok(PasswordStatus::Needed { reason: None })
        );
    }

    #[test]
    fn a_failing_store_keeps_the_password_for_this_session_only() {
        let dir = TempDir::new("broken");
        let broken = || {
            Some(Arc::new(FakeStore {
                broken: true,
                ..Default::default()
            }) as Arc<dyn SecretStore>)
        };
        let c = core(&dir, broken());
        let profile = opted_in(&c);
        let saved = c.remember(&profile, PW);
        assert!(
            matches!(&saved, PasswordSaved::NotStored { reason } if reason.contains("invalidated")),
            "{saved:?}"
        );
        assert_eq!(c.password_status(), Ok(PasswordStatus::Available));
        drop(c);
        // Next session: the saved one cannot be used, and the app says why.
        let next = core(&dir, broken());
        assert!(matches!(
            next.password_status(),
            Ok(PasswordStatus::Needed { reason: Some(r) }) if r.contains("invalidated")
        ));
        // No store at all: never a plaintext fallback.
        let none = core(&TempDir::new("nostore"), None);
        let p = opted_in(&none);
        assert!(matches!(
            none.remember(&p, PW),
            PasswordSaved::NotStored { .. }
        ));
    }

    #[test]
    fn changing_the_account_forgets_the_saved_password() {
        let dir = TempDir::new("account");
        let store = Arc::new(FakeStore::default());
        let c = core(&dir, Some(store.clone() as Arc<dyn SecretStore>));
        let profile = opted_in(&c);
        c.remember(&profile, PW);
        assert_eq!(lock_entries(&store).len(), 1);
        let mut p = c.load_profile().expect("profile");
        p.host = "192.168.1.101".into();
        c.save_profile(p).expect("save");
        assert!(lock_entries(&store).is_empty());
        assert_eq!(
            c.password_status(),
            Ok(PasswordStatus::Needed { reason: None })
        );
    }

    fn lock_entries(s: &FakeStore) -> Vec<String> {
        crate::core::lock(&s.entries).values().cloned().collect()
    }
}
