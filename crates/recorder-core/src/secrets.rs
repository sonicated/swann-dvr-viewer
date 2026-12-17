//! Password handling policy (spec "Credential protection"): the password is
//! kept in memory for the session and, only if the user opts in, in the OS
//! credential store. There is no plaintext fallback: if the store is
//! unusable the password is kept for this session only and asked for again
//! next time.

use std::fmt;

use crate::{Credentials, Profile};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// No usable credential store (none installed, locked, access denied).
    #[error("credential store unavailable: {0}")]
    Unavailable(String),
    #[error("credential store error: {0}")]
    Failed(String),
}

/// The OS credential store, or a stub in tests. Implementations must not
/// log the secret.
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError>;
    /// Deleting an absent entry is not an error.
    fn delete(&self, account: &str) -> Result<(), SecretError>;
}

/// The credential-store account for a profile: `user@host`.
pub fn account(profile: &Profile) -> String {
    format!("{}@{}", profile.username, profile.connection.host)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Kept in memory only, as the user did not opt in.
    SessionOnly,
    /// Stored in the OS credential store.
    Stored,
    /// The user opted in but the store failed; kept in memory only and the
    /// password will be asked for next session.
    NotStored(SecretError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Found(Credentials),
    /// Ask the user; `reason` explains why a saved password was not used.
    Prompt {
        reason: Option<SecretError>,
    },
}

pub struct PasswordVault {
    store: Option<Box<dyn SecretStore>>,
    /// The password entered or loaded this session, for one account.
    session: Option<(String, Credentials)>,
}

impl fmt::Debug for PasswordVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasswordVault")
            .field("store", &self.store.is_some())
            .field("session", &self.session.as_ref().map(|(a, _)| a))
            .finish()
    }
}

impl PasswordVault {
    /// `store` is `None` where the platform has no credential store at all.
    pub fn new(store: Option<Box<dyn SecretStore>>) -> Self {
        Self {
            store,
            session: None,
        }
    }

    /// Credentials for `profile`: this session's, else the saved ones if the
    /// user opted in, else the caller must prompt.
    pub fn lookup(&mut self, profile: &Profile) -> Lookup {
        let acct = account(profile);
        if let Some((a, c)) = &self.session {
            if *a == acct {
                return Lookup::Found(c.clone());
            }
        }
        if !profile.save_password {
            return Lookup::Prompt { reason: None };
        }
        let Some(store) = &self.store else {
            return Lookup::Prompt {
                reason: Some(no_store()),
            };
        };
        match store.get(&acct) {
            Ok(Some(pw)) => {
                let c = Credentials::new(profile.username.clone(), pw);
                self.session = Some((acct, c.clone()));
                Lookup::Found(c)
            }
            Ok(None) => Lookup::Prompt { reason: None },
            Err(e) => Lookup::Prompt { reason: Some(e) },
        }
    }

    /// Remember a password the user entered (after it authenticated).
    pub fn remember(&mut self, profile: &Profile, password: &str) -> SaveOutcome {
        let acct = account(profile);
        self.session = Some((
            acct.clone(),
            Credentials::new(profile.username.clone(), password),
        ));
        if !profile.save_password {
            return SaveOutcome::SessionOnly;
        }
        let Some(store) = &self.store else {
            return SaveOutcome::NotStored(no_store());
        };
        match store.set(&acct, password) {
            Ok(()) => SaveOutcome::Stored,
            Err(e) => SaveOutcome::NotStored(e),
        }
    }

    /// Forget the session password, e.g. after the DVR rejected it.
    pub fn clear_session(&mut self) {
        self.session = None;
    }

    /// Remove the saved password for `profile` (the user turned saving off,
    /// or changed the username or address) and the session copy.
    pub fn forget(&mut self, profile: &Profile) -> Result<(), SecretError> {
        self.session = None;
        match &self.store {
            Some(s) => s.delete(&account(profile)),
            None => Ok(()),
        }
    }
}

fn no_store() -> SecretError {
    SecretError::Unavailable("no credential store on this system".into())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Default, Clone)]
    struct Memory(Arc<Mutex<HashMap<String, String>>>);
    impl SecretStore for Memory {
        fn get(&self, a: &str) -> Result<Option<String>, SecretError> {
            Ok(self.0.lock().expect("lock").get(a).cloned())
        }
        fn set(&self, a: &str, s: &str) -> Result<(), SecretError> {
            self.0.lock().expect("lock").insert(a.into(), s.into());
            Ok(())
        }
        fn delete(&self, a: &str) -> Result<(), SecretError> {
            self.0.lock().expect("lock").remove(a);
            Ok(())
        }
    }

    /// A store that fails every call, like a locked or missing keyring.
    struct Broken;
    impl SecretStore for Broken {
        fn get(&self, _: &str) -> Result<Option<String>, SecretError> {
            Err(SecretError::Unavailable("locked".into()))
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
            Err(SecretError::Unavailable("locked".into()))
        }
        fn delete(&self, _: &str) -> Result<(), SecretError> {
            Err(SecretError::Unavailable("locked".into()))
        }
    }

    fn profile(save: bool) -> Profile {
        Profile {
            save_password: save,
            ..Profile::default()
        }
    }

    fn found(l: Lookup) -> String {
        match l {
            Lookup::Found(c) => c.expose_password().to_string(),
            other => panic!("expected credentials, got {other:?}"),
        }
    }

    #[test]
    fn not_opted_in_keeps_the_password_in_memory_only() {
        let mem = Memory::default();
        let mut v = PasswordVault::new(Some(Box::new(mem.clone())));
        let p = profile(false);
        assert_eq!(v.lookup(&p), Lookup::Prompt { reason: None });
        assert_eq!(v.remember(&p, "pw1"), SaveOutcome::SessionOnly);
        assert_eq!(found(v.lookup(&p)), "pw1");
        assert!(mem.0.lock().expect("lock").is_empty(), "nothing stored");
        // Next session: asked again.
        let mut next = PasswordVault::new(Some(Box::new(mem)));
        assert_eq!(next.lookup(&p), Lookup::Prompt { reason: None });
    }

    #[test]
    fn opted_in_password_survives_a_restart() {
        let mem = Memory::default();
        let p = profile(true);
        let mut v = PasswordVault::new(Some(Box::new(mem.clone())));
        assert_eq!(v.remember(&p, "pw2"), SaveOutcome::Stored);
        let mut next = PasswordVault::new(Some(Box::new(mem.clone())));
        assert_eq!(found(next.lookup(&p)), "pw2");
        next.forget(&p).expect("forget");
        assert!(mem.0.lock().expect("lock").is_empty());
        assert_eq!(next.lookup(&p), Lookup::Prompt { reason: None });
    }

    #[test]
    fn failing_store_declines_to_save_and_prompts_next_session() {
        let p = profile(true);
        for store in [Some(Box::new(Broken) as Box<dyn SecretStore>), None] {
            let mut v = PasswordVault::new(store);
            assert!(matches!(
                v.lookup(&p),
                Lookup::Prompt {
                    reason: Some(SecretError::Unavailable(_))
                }
            ));
            assert!(matches!(
                v.remember(&p, "pw3"),
                SaveOutcome::NotStored(SecretError::Unavailable(_))
            ));
            assert_eq!(found(v.lookup(&p)), "pw3", "still usable this session");
        }
        let mut next = PasswordVault::new(Some(Box::new(Broken)));
        assert!(matches!(
            next.lookup(&p),
            Lookup::Prompt { reason: Some(_) }
        ));
    }

    #[test]
    fn passwords_are_per_user_and_host() {
        let mem = Memory::default();
        let mut v = PasswordVault::new(Some(Box::new(mem)));
        let a = profile(true);
        v.remember(&a, "pw-a");
        let mut b = a.clone();
        b.connection.host = "10.0.0.9".into();
        assert_eq!(v.lookup(&b), Lookup::Prompt { reason: None });
        assert_eq!(account(&b), "admin@10.0.0.9");
        v.clear_session();
        assert_eq!(found(v.lookup(&a)), "pw-a", "reloaded from the store");
    }

    #[test]
    fn debug_output_never_shows_the_password() {
        let mut v = PasswordVault::new(Some(Box::new(Memory::default())));
        v.remember(&profile(true), "hunter2");
        let s = format!("{v:?} {:?}", v.lookup(&profile(true)));
        assert!(!s.contains("hunter2"), "{s}");
    }
}
