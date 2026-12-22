//! The key that encrypts note keys at rest.

use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::path::Path;

use zeroize::Zeroizing;

use crate::crypto::{KEY_LEN, random_bytes};
use crate::keyfile::is_private;

/// Why the master key file could not be used.
#[derive(Debug, thiserror::Error)]
pub enum MasterKeyError {
    /// The file could not be read or written.
    #[error("master key file: {0}")]
    Io(#[from] io::Error),
    /// Others than its owner can access the file.
    #[error("master key file must not be accessible by group or others (chmod 600)")]
    Permissions,
    /// The file does not hold 64 hex characters.
    #[error("master key file must hold 64 hex characters")]
    Format,
}

/// A 256-bit key, kept in a file of 64 hex characters.
pub struct MasterKey(Zeroizing<[u8; KEY_LEN]>);

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey(..)")
    }
}

impl MasterKey {
    /// Wraps raw key bytes.
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub(crate) fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// Reads the key, refusing a file that group or others can access.
    pub fn load(path: &Path) -> Result<Self, MasterKeyError> {
        Self::load_with(path, None)
    }

    /// Like [`MasterKey::load`], but a file in `credentials`, systemd's
    /// `$CREDENTIALS_DIRECTORY`, may be group readable.
    pub fn load_with(path: &Path, credentials: Option<&Path>) -> Result<Self, MasterKeyError> {
        let file = std::fs::File::open(path)?;
        if !is_private(&file, path, credentials)? {
            return Err(MasterKeyError::Permissions);
        }
        let mut text = Zeroizing::new(String::new());
        file.take(1024).read_to_string(&mut text)?;
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        hex::decode_to_slice(text.trim(), key.as_mut()).map_err(|_| MasterKeyError::Format)?;
        Ok(Self(key))
    }

    /// Writes a new random key to `path`, mode 0600. Never replaces a file.
    pub fn create(path: &Path) -> Result<Self, MasterKeyError> {
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        random_bytes(key.as_mut()).map_err(io::Error::other)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        let text = Zeroizing::new(hex::encode(key.as_ref()));
        writeln!(file, "{}", text.as_str())?;
        file.sync_all()?;
        Ok(Self(key))
    }
}
