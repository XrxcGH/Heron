//! Keys and sign-ins, kept outside the database.

use std::{collections::HashMap, fmt, sync::Mutex};
use zeroize::Zeroizing;

/// Bytes that must never be shown. They are wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Secret(Zeroizing::new(bytes))
    }

    /// A new random key of 256 bits.
    pub fn random() -> Result<Self, KeyError> {
        let mut bytes = Zeroizing::new(vec![0; 32]);
        getrandom::fill(&mut bytes).map_err(|_| KeyError::Random)?;
        Ok(Secret(bytes))
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("[hidden]")
    }
}

/// These never hold what was stored, because errors end up in logs.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("Windows did not provide random numbers")]
    Random,
    #[error("the secret is too long to store")]
    TooLong,
    #[error("the stored key is damaged")]
    Damaged,
    #[error("Windows Credential Manager could not be used")]
    Unavailable,
}

pub trait KeyStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError>;
    fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError>;
    /// Deleting a secret that is not there is fine.
    fn delete(&self, name: &str) -> Result<(), KeyError>;
}

/// Windows Credential Manager, on this computer only.
#[cfg(windows)]
pub struct WindowsKeys {
    store: std::sync::Arc<windows_native_keyring_store::Store>,
    app: String,
    /// The library may answer out of order when threads ask at the same time.
    one_at_a_time: Mutex<()>,
}

#[cfg(windows)]
impl WindowsKeys {
    /// `app` starts the name of each entry, as Windows shows it.
    pub fn new(app: &str) -> Result<Self, KeyError> {
        let store = windows_native_keyring_store::Store::new().map_err(hide)?;
        Ok(WindowsKeys {
            store,
            app: app.to_string(),
            one_at_a_time: Mutex::new(()),
        })
    }

    fn entry(&self, name: &str) -> Result<keyring_core::Entry, KeyError> {
        use keyring_core::api::CredentialStoreApi;
        let target = format!("{}: {name}", self.app);
        // "local" keeps the secret from following the person to other computers.
        let options = HashMap::from([("target", target.as_str()), ("persistence", "local")]);
        self.store.build(&self.app, name, Some(&options)).map_err(hide)
    }
}

#[cfg(windows)]
impl KeyStore for WindowsKeys {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
        let _turn = self.one_at_a_time.lock().unwrap_or_else(|e| e.into_inner());
        match self.entry(name)?.get_secret() {
            Ok(bytes) => Ok(Some(Secret::new(bytes))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(hide(error)),
        }
    }

    fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError> {
        let _turn = self.one_at_a_time.lock().unwrap_or_else(|e| e.into_inner());
        self.entry(name)?.set_secret(value.bytes()).map_err(hide)
    }

    fn delete(&self, name: &str) -> Result<(), KeyError> {
        let _turn = self.one_at_a_time.lock().unwrap_or_else(|e| e.into_inner());
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(hide(error)),
        }
    }
}

/// Drops the details, because some of the library's errors hold the secret.
#[cfg(windows)]
fn hide(error: keyring_core::Error) -> KeyError {
    match error {
        keyring_core::Error::TooLong(..) => KeyError::TooLong,
        _ => KeyError::Unavailable,
    }
}

/// Keys that last as long as the program, for tests.
#[derive(Default)]
pub struct MemoryKeys(Mutex<HashMap<String, Secret>>);

impl KeyStore for MemoryKeys {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }

    fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError> {
        self.0.lock().unwrap().insert(name.to_string(), value.clone());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), KeyError> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_random_and_never_shown() {
        let (a, b) = (Secret::random().unwrap(), Secret::random().unwrap());
        assert_eq!(a.bytes().len(), 32);
        assert!(a != b);
        assert_eq!(format!("{a:?}"), "[hidden]");
    }

    #[cfg(windows)]
    #[test]
    fn windows_keeps_replaces_and_deletes_a_secret() {
        let name: String = Secret::random()
            .unwrap()
            .bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let keys = WindowsKeys::new("Heron test").unwrap();
        assert_eq!(keys.get(&name), Ok(None));
        let (first, second) = (Secret::new(vec![0, 255, 13, 10]), Secret::random().unwrap());
        keys.set(&name, &first).unwrap();
        let read = keys.get(&name);
        let about = keys.entry(&name).unwrap().get_attributes();
        keys.set(&name, &second).unwrap();
        let replaced = WindowsKeys::new("Heron test").unwrap().get(&name);
        let other = WindowsKeys::new("Heron other test").unwrap().get(&name);
        let too_long = keys.set(&name, &Secret::new(vec![7; 10_000]));
        // Before the checks, so a failed test leaves nothing in Windows.
        keys.delete(&name).unwrap();
        assert_eq!(read, Ok(Some(first)));
        // Kept on this computer. "Enterprise" would copy it to others the person signs in to.
        assert_eq!(about.unwrap()["persistence"], "Local");
        assert_eq!(replaced, Ok(Some(second)));
        assert_eq!(other, Ok(None));
        assert_eq!(too_long, Err(KeyError::TooLong));
        assert_eq!(keys.get(&name), Ok(None));
        assert_eq!(keys.delete(&name), Ok(()));
    }
}
