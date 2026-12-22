//! The error type of the core library.

use crate::blob::BlobError;
use crate::validate::ValidationError;

/// Why an operation failed. The messages are safe to send to the caller.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The box or note does not exist, or the caller has no role in the box.
    #[error("{0} not found")]
    NotFound(&'static str),
    /// The caller's role does not allow this.
    #[error("not allowed: {0}")]
    Forbidden(&'static str),
    /// A malformed request.
    #[error("invalid request: {0}")]
    Invalid(&'static str),
    /// Content that breaks the content rules.
    #[error("refused: {0}")]
    Validation(#[from] ValidationError),
    /// The request clashes with what is already there.
    #[error("conflict: {0}")]
    Conflict(&'static str),
    /// Too many requests; try again later.
    #[error("rate limit reached")]
    RateLimited,
    /// A storage quota is full.
    #[error("quota exceeded: {0}")]
    Quota(&'static str),
    /// A blob could not be fetched.
    #[error(transparent)]
    Blob(#[from] BlobError),
    /// A blob did not decrypt with the given key.
    #[error("blob does not decrypt with the given key")]
    Undecryptable,
    /// A fault on the server. The details are in the source, for logs only.
    #[error("internal error")]
    Internal(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl Error {
    pub(crate) fn internal(source: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Internal(source.into())
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::internal(e)
    }
}

/// Result of a core operation.
pub type Result<T, E = Error> = std::result::Result<T, E>;
