//! The OS credential store (Windows Credential Manager, Secret Service on
//! Linux) behind [`SecretStore`].

use recorder_core::secrets::{SecretError, SecretStore};

#[cfg(any(windows, target_os = "linux"))]
const SERVICE: &str = "swann-dvr-viewer";

/// The platform's credential store, or `None` where there is none (the
/// password is then asked for each session).
pub fn os_store() -> Option<Box<dyn SecretStore>> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        Some(Box::new(KeyringStore))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(any(windows, target_os = "linux"))]
struct KeyringStore;

#[cfg(any(windows, target_os = "linux"))]
fn entry(account: &str) -> Result<keyring::Entry, SecretError> {
    keyring::Entry::new(SERVICE, account).map_err(map_err)
}

/// Errors never carry the secret; keyring's messages describe the store.
#[cfg(any(windows, target_os = "linux"))]
fn map_err(e: keyring::Error) -> SecretError {
    match e {
        keyring::Error::NoStorageAccess(_) | keyring::Error::PlatformFailure(_) => {
            SecretError::Unavailable(e.to_string())
        }
        other => SecretError::Failed(other.to_string()),
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        match entry(account)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(map_err(e)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
        entry(account)?.set_password(secret).map_err(map_err)
    }

    fn delete(&self, account: &str) -> Result<(), SecretError> {
        match entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(map_err(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Touches the real credential store, so it is opt-in:
    /// `cargo test -p viewer -- --ignored os_store_round_trip`.
    #[test]
    #[ignore = "uses the desktop's credential store"]
    fn os_store_round_trip() {
        let store = os_store().expect("platform has a store");
        let account = format!("test-{}@localhost", std::process::id());
        store.set(&account, "round-trip").expect("set");
        assert_eq!(
            store.get(&account).expect("get").as_deref(),
            Some("round-trip")
        );
        store.delete(&account).expect("delete");
        assert_eq!(store.get(&account).expect("get"), None);
        store.delete(&account).expect("deleting twice is fine");
    }
}
