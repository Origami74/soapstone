//! The server's secret keys on disk.
//!
//! They are never part of the configuration. Each is a file only its owner can
//! access, or a systemd credential.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use nostr::Keys;
use zeroize::Zeroizing;

/// Name of the systemd credential used when no file is configured.
pub const CREDENTIAL: &str = "server.key";

/// Name of the systemd credential used when no master key file is configured.
pub const MASTER_CREDENTIAL: &str = "master.key";

/// Why the server key file could not be used.
#[derive(Debug, thiserror::Error)]
pub enum KeyFileError {
    /// The file could not be read or written.
    #[error("server key file: {0}")]
    Io(#[from] io::Error),
    /// Others than its owner can access the file.
    #[error("server key file must not be accessible by group or others (chmod 600)")]
    Permissions,
    /// The file does not hold a secret key.
    #[error("server key file must hold an nsec or 64 hex characters")]
    Format,
    /// Neither a file nor a credential is named.
    #[error("no server key: set server_key_file or pass the systemd credential {CREDENTIAL}")]
    Unset,
}

/// The configured file, else the credential in `credentials`, which is
/// systemd's `$CREDENTIALS_DIRECTORY`.
pub fn locate(
    configured: Option<&Path>,
    credentials: Option<&Path>,
) -> Result<PathBuf, KeyFileError> {
    configured
        .map(Path::to_path_buf)
        .or_else(|| credentials.map(|dir| dir.join(CREDENTIAL)))
        .ok_or(KeyFileError::Unset)
}

/// Reads the key. A file in `credentials` may be group readable, as systemd
/// makes it so for services that do not run as root.
pub fn load(path: &Path, credentials: Option<&Path>) -> Result<Keys, KeyFileError> {
    let file = File::open(path)?;
    if !is_private(&file, path, credentials)? {
        return Err(KeyFileError::Permissions);
    }
    let mut text = Zeroizing::new(String::new());
    file.take(1024).read_to_string(&mut text)?;
    Keys::parse(text.trim()).map_err(|_| KeyFileError::Format)
}

/// Whether only those who may read the key in `file`, opened from `path`, can.
/// A file in `credentials` may also be group readable.
pub(crate) fn is_private(file: &File, path: &Path, credentials: Option<&Path>) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let credential = credentials.is_some_and(|dir| {
            matches!(
                (path.canonicalize(), dir.canonicalize()),
                (Ok(path), Ok(dir)) if path.starts_with(&dir)
            )
        });
        let forbidden = if credential { 0o037 } else { 0o077 };
        Ok(file.metadata()?.permissions().mode() & forbidden == 0)
    }
    #[cfg(not(unix))]
    {
        let _ = (file, path, credentials);
        Ok(true)
    }
}

/// Writes a new random key to `path`, mode 0600. Never replaces a file.
pub fn create(path: &Path) -> Result<Keys, KeyFileError> {
    let keys = Keys::generate();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let text = Zeroizing::new(keys.secret_key().to_secret_hex());
    writeln!(file, "{}", text.as_str())?;
    file.sync_all()?;
    Ok(keys)
}
