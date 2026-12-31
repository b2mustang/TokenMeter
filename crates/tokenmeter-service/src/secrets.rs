//! The secrets TokenMeter owns, kept in the credential store of the operating
//! system and nowhere else. If that store cannot be used, nothing is collected.
use std::fmt;
use std::sync::Arc;

use keyring_core::{CredentialStore, Entry, Error};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecretUnavailable;

impl fmt::Display for SecretUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the credential store of the operating system is unavailable")
    }
}
impl std::error::Error for SecretUnavailable {}

pub trait SecretStore: Send + Sync {
    /// None only when the store works and holds no such secret.
    fn read(&self, name: &str) -> Result<Option<String>, SecretUnavailable>;
    fn write(&self, name: &str, value: &str) -> Result<(), SecretUnavailable>;
    /// Also succeeds if there is no such secret.
    fn remove(&self, name: &str) -> Result<(), SecretUnavailable>;
}

/// Windows Credential Manager, macOS Keychain or the Linux Secret Service.
pub struct OsSecrets;

const SERVICE: &str = "com.b2mustang.tokenmeter";

fn store() -> Result<Arc<CredentialStore>, Error> {
    #[cfg(windows)]
    return Ok(windows_native_keyring_store::Store::new()?);
    #[cfg(target_os = "macos")]
    return Ok(apple_native_keyring_store::keychain::Store::new()?);
    #[cfg(target_os = "linux")]
    return Ok(dbus_secret_service_keyring_store::Store::new()?);
    #[allow(unreachable_code)]
    Err(Error::NoDefaultStore)
}

fn entry(name: &str) -> Result<Entry, Error> {
    // Without this, Windows may copy the secret to the user's other computers.
    #[cfg(windows)]
    let modifiers = std::collections::HashMap::from([("persistence", "Local")]);
    #[cfg(not(windows))]
    let modifiers = std::collections::HashMap::new();
    Entry::new_in_store_with_modifiers(&store()?, SERVICE, name, &modifiers)
}

impl SecretStore for OsSecrets {
    fn read(&self, name: &str) -> Result<Option<String>, SecretUnavailable> {
        match entry(name).and_then(|entry| entry.get_password()) {
            Ok(value) => Ok(Some(value)),
            Err(Error::NoEntry) => Ok(None),
            // Errors can carry the stored bytes, so none is passed on or logged.
            Err(_) => Err(SecretUnavailable),
        }
    }

    fn write(&self, name: &str, value: &str) -> Result<(), SecretUnavailable> {
        entry(name)
            .and_then(|entry| entry.set_password(value))
            .map_err(|_| SecretUnavailable)
    }

    fn remove(&self, name: &str) -> Result<(), SecretUnavailable> {
        match entry(name).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(_) => Err(SecretUnavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes one synthetic entry under a random name and deletes it again. CI
    /// runs this on every platform, on Linux with a new GNOME keyring.
    #[test]
    #[ignore = "uses the real credential store of this computer"]
    fn the_operating_system_store_keeps_and_replaces_a_secret() {
        let name = format!("synthetic-test-{}", uuid::Uuid::new_v4());
        assert_eq!(OsSecrets.read(&name), Ok(None));
        OsSecrets.write(&name, "synthetic-1").unwrap();
        let first = OsSecrets.read(&name);
        let replaced = OsSecrets.write(&name, "synthetic-2");
        let second = OsSecrets.read(&name);
        let removed = [OsSecrets.remove(&name), OsSecrets.remove(&name)];
        assert_eq!(first, Ok(Some("synthetic-1".into())));
        assert_eq!(replaced, Ok(()));
        assert_eq!(second, Ok(Some("synthetic-2".into())));
        assert_eq!(removed, [Ok(()), Ok(())]);
        assert_eq!(OsSecrets.read(&name), Ok(None));
    }
}
