//! The command line client: an ordinary ContextVM client of a Soapstone
//! server.
//!
//! - [`config`]: remotes and defaults, in YAML
//! - [`secrets`]: where secret keys are kept
//! - [`account`]: signer profiles
//! - [`signer`]: talking to a remote signer (NIP-46)
//! - [`connection`]: the ContextVM session and the tools
//! - [`blossom`]: uploading and deleting blobs
//! - [`notes`]: encrypting, posting and reading notes
//! - [`render`]: printing what came back

pub mod account;
pub mod blossom;
pub mod config;
pub mod connection;
pub mod notes;
pub mod render;
pub mod secrets;
pub mod signer;

use crate::sanitize::terminal_line;

/// Why a client operation failed. The message is safe to print.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);

impl Error {
    /// An error with this message, made safe for a terminal: parts of it may
    /// come from a server or a signer.
    pub fn new(message: impl std::fmt::Display) -> Self {
        Self(terminal_line(&message.to_string()))
    }
}

/// Result of a client operation.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Unix time in seconds.
pub fn now() -> u64 {
    nostr::Timestamp::now().as_secs()
}

/// `N` random bytes as hex.
pub fn random_hex<const N: usize>() -> Result<String> {
    let mut bytes = [0u8; N];
    crate::crypto::random_bytes(&mut bytes).map_err(Error::new)?;
    Ok(hex::encode(bytes))
}
