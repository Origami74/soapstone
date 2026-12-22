//! Where secret keys are kept: the operating system's keyring, or files only
//! their owner can read.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::config::write_private;
use super::{Error, Result};

/// Service name of the keyring entries.
const SERVICE: &str = "soapstone";

/// Which store holds an account's secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Storage {
    /// The operating system's keyring.
    Keyring,
    /// Files with mode 0600.
    File,
}

/// Holds secrets by name. Names are made by this program, never by others.
pub trait SecretStore {
    /// The secret, if there is one.
    fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>>;
    /// Stores or replaces a secret.
    fn set(&self, name: &str, secret: &str) -> Result<()>;
    /// Removes a secret, if there.
    fn delete(&self, name: &str) -> Result<()>;
}

/// The operating system's keyring. Its calls block: do not make them from an
/// async task.
pub struct Keyring;

fn entry(name: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, name).map_err(|e| Error::new(format!("keyring: {e}")))
}

impl SecretStore for Keyring {
    fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>> {
        match entry(name)?.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Error::new(format!("keyring: {e}"))),
        }
    }

    fn set(&self, name: &str, secret: &str) -> Result<()> {
        entry(name)?
            .set_password(secret)
            .map_err(|e| Error::new(format!("keyring: {e}")))
    }

    fn delete(&self, name: &str) -> Result<()> {
        match entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(Error::new(format!("keyring: {e}"))),
        }
    }
}

/// One file for each secret, in a directory only its owner can access.
pub struct FileStore(pub PathBuf);

impl SecretStore for FileStore {
    fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>> {
        let path = self.0.join(name);
        let failed = |e: std::io::Error| Error::new(format!("cannot read {}: {e}", path.display()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            match fs::metadata(&path) {
                Ok(meta) if meta.permissions().mode() & 0o077 != 0 => {
                    return Err(Error::new(format!(
                        "{} must not be accessible by group or others (chmod 600)",
                        path.display()
                    )));
                }
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(failed(e)),
            }
        }
        match fs::read_to_string(&path) {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }

    fn set(&self, name: &str, secret: &str) -> Result<()> {
        write_private(&self.0.join(name), secret.as_bytes())
    }

    fn delete(&self, name: &str) -> Result<()> {
        match fs::remove_file(self.0.join(name)) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                Err(Error::new(format!("cannot delete a secret file: {e}")))
            }
            _ => Ok(()),
        }
    }
}

/// Secrets in memory, for tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>> {
        let map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(map.get(name).cloned().map(Zeroizing::new))
    }

    fn set(&self, name: &str, secret: &str) -> Result<()> {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        map.insert(name.into(), secret.into());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<()> {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        map.remove(name);
        Ok(())
    }
}

/// The two stores an account can use.
pub struct Stores {
    /// The keyring.
    pub keyring: Box<dyn SecretStore>,
    /// The fallback.
    pub file: Box<dyn SecretStore>,
}

impl Stores {
    /// The real keyring, with `dir` for files.
    pub fn system(dir: PathBuf) -> Self {
        Self {
            keyring: Box::new(Keyring),
            file: Box::new(FileStore(dir)),
        }
    }

    /// The store for `storage`.
    pub fn of(&self, storage: Storage) -> &dyn SecretStore {
        match storage {
            Storage::Keyring => self.keyring.as_ref(),
            Storage::File => self.file.as_ref(),
        }
    }
}
