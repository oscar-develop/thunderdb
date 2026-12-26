//! Secrets in the system keyring (Credential Manager, Keychain or Secret Service).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};

use zeroize::Zeroizing;

use crate::error::CoreError;
use crate::profile::ProfileId;

/// Secret text: wiped from memory when dropped and never shown in logs.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn expose_mut(&mut self) -> &mut String {
        &mut self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Calls may block (the system may ask the user for permission): never from the UI.
pub trait SecretStore: Send + Sync {
    fn get(&self, profile: ProfileId, key: &str) -> Result<Option<Secret>, CoreError>;
    fn set(&self, profile: ProfileId, key: &str, value: &Secret) -> Result<(), CoreError>;
    fn delete(&self, profile: ProfileId, key: &str) -> Result<(), CoreError>;
}

pub struct KeyringStore {
    service: &'static str,
}

impl KeyringStore {
    pub const fn new(service: &'static str) -> Self {
        Self { service }
    }

    fn entry(&self, profile: ProfileId, key: &str) -> Result<keyring::Entry, CoreError> {
        keyring::Entry::new(self.service, &format!("{profile}:{key}")).map_err(keyring_error)
    }
}

/// Whether the system has where to keep secrets, but no keyring in it yet: a Linux that never
/// started a desktop session, as in WSL. `keyring` fails then instead of creating it.
#[cfg(target_os = "linux")]
fn no_keyring_yet() -> bool {
    use secret_service::{EncryptionType, Error, blocking::SecretService};
    SecretService::connect(EncryptionType::Plain)
        .is_ok_and(|s| matches!(s.get_default_collection(), Err(Error::NoResult)))
}

#[cfg(not(target_os = "linux"))]
fn no_keyring_yet() -> bool {
    false
}

/// Creates the first keyring. The system asks the user for a password for it.
#[cfg(target_os = "linux")]
fn create_keyring() -> Result<(), CoreError> {
    use secret_service::{EncryptionType, blocking::SecretService};
    // No secret goes through this connection.
    SecretService::connect(EncryptionType::Plain)
        .and_then(|s| s.create_collection("Default keyring", "default").map(drop))
        .map_err(|e| CoreError::Keyring(e.to_string()))
}

#[cfg(not(target_os = "linux"))]
fn create_keyring() -> Result<(), CoreError> {
    Ok(())
}

fn keyring_error(error: keyring::Error) -> CoreError {
    CoreError::Keyring(error.to_string())
}

impl SecretStore for KeyringStore {
    fn get(&self, profile: ProfileId, key: &str) -> Result<Option<Secret>, CoreError> {
        match self.entry(profile, key)?.get_password() {
            Ok(value) => Ok(Some(Secret::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) if no_keyring_yet() => Ok(None),
            Err(e) => Err(keyring_error(e)),
        }
    }

    fn set(&self, profile: ProfileId, key: &str, value: &Secret) -> Result<(), CoreError> {
        let entry = self.entry(profile, key)?;
        match entry.set_password(value.expose()) {
            Err(_) if no_keyring_yet() => {
                create_keyring()?;
                entry.set_password(value.expose()).map_err(keyring_error)
            }
            result => result.map_err(keyring_error),
        }
    }

    fn delete(&self, profile: ProfileId, key: &str) -> Result<(), CoreError> {
        match self.entry(profile, key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) if no_keyring_yet() => Ok(()),
            Err(e) => Err(keyring_error(e)),
        }
    }
}

type Values = HashMap<(ProfileId, String), Secret>;

/// In memory only: for tests and demos.
#[derive(Default)]
pub struct MemoryStore {
    values: Mutex<Values>,
}

impl MemoryStore {
    fn lock(&self) -> MutexGuard<'_, Values> {
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, profile: ProfileId, key: &str) -> Result<Option<Secret>, CoreError> {
        Ok(self.lock().get(&(profile, key.to_owned())).cloned())
    }

    fn set(&self, profile: ProfileId, key: &str, value: &Secret) -> Result<(), CoreError> {
        self.lock().insert((profile, key.to_owned()), value.clone());
        Ok(())
    }

    fn delete(&self, profile: ProfileId, key: &str) -> Result<(), CoreError> {
        self.lock().remove(&(profile, key.to_owned()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_value() {
        assert!(!format!("{:?}", Secret::new("password")).contains("password"));
    }

    /// Touches the real system keyring; runs with `cargo test -- --ignored`.
    #[test]
    #[ignore = "uses the real system keyring"]
    fn system_keyring_roundtrip() {
        let store = KeyringStore::new("ThunderDB-test");
        let id = ProfileId::random();
        assert_eq!(store.get(id, "password").unwrap(), None);
        let secret = Secret::new("password ñ·€");
        store.set(id, "password", &secret).unwrap();
        assert_eq!(store.get(id, "password").unwrap(), Some(secret));
        store.delete(id, "password").unwrap();
        store.delete(id, "password").unwrap();
        assert_eq!(store.get(id, "password").unwrap(), None);
    }
}
