//! Fetching encrypted blobs.
//!
//! Callers name a blob by its hash only. The servers come from the server's
//! configuration, never from a client.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, Url, redirect};

use crate::crypto::BlobHash;

/// Default time limit of one blob download.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a blob could not be fetched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BlobError {
    /// No configured server has it.
    #[error("blob not found on the configured Blossom servers")]
    Unavailable,
    /// It is larger than allowed.
    #[error("blob is too large")]
    TooLarge,
    /// The data does not have the requested hash.
    #[error("blob does not match its hash")]
    HashMismatch,
    /// A server URL in the configuration is unusable.
    #[error("invalid Blossom server URL")]
    ServerUrl,
    /// The HTTP client could not be set up.
    #[error("cannot set up the HTTP client")]
    Client,
}

/// A source of blobs.
#[async_trait]
pub trait BlobFetcher: Send + Sync {
    /// Returns the blob with this hash, of at most `max_len` bytes.
    async fn fetch(&self, hash: &BlobHash, max_len: usize) -> Result<Vec<u8>, BlobError>;
}

/// Fetches from Blossom servers over HTTP, trying each in turn.
///
/// Redirects are not followed, so a server cannot send the request elsewhere.
pub struct HttpBlossom {
    client: Client,
    servers: Vec<Url>,
}

impl HttpBlossom {
    /// Takes base URLs such as `https://blossom.example.com`. `timeout` bounds
    /// each request from connecting to the last byte.
    pub fn new(servers: &[String], timeout: Duration) -> Result<Self, BlobError> {
        let servers = servers
            .iter()
            .map(|s| parse_server(s))
            .collect::<Result<_, _>>()?;
        let client = Client::builder()
            .timeout(timeout)
            .redirect(redirect::Policy::none())
            .build()
            .map_err(|_| BlobError::Client)?;
        Ok(Self { client, servers })
    }

    async fn get(&self, url: Url, hash: &BlobHash, max_len: usize) -> Result<Vec<u8>, BlobError> {
        let unavailable = |_| BlobError::Unavailable;
        let mut response = self.client.get(url).send().await.map_err(unavailable)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(BlobError::Unavailable);
        }
        if response
            .content_length()
            .is_some_and(|n| n > max_len as u64)
        {
            return Err(BlobError::TooLarge);
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unavailable)? {
            if data.len() + chunk.len() > max_len {
                return Err(BlobError::TooLarge);
            }
            data.extend_from_slice(&chunk);
        }
        if BlobHash::of(&data) != *hash {
            return Err(BlobError::HashMismatch);
        }
        Ok(data)
    }
}

/// Parses a server base URL and makes its path end in `/`.
pub(crate) fn parse_server(server: &str) -> Result<Url, BlobError> {
    let mut url = Url::parse(server).map_err(|_| BlobError::ServerUrl)?;
    let plain_base = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    if !plain_base {
        return Err(BlobError::ServerUrl);
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

#[async_trait]
impl BlobFetcher for HttpBlossom {
    async fn fetch(&self, hash: &BlobHash, max_len: usize) -> Result<Vec<u8>, BlobError> {
        let mut error = BlobError::Unavailable;
        for server in &self.servers {
            let url = server
                .join(&hash.to_hex())
                .map_err(|_| BlobError::ServerUrl)?;
            match self.get(url, hash, max_len).await {
                Ok(data) => return Ok(data),
                // Report the most telling failure.
                Err(BlobError::Unavailable) => {}
                Err(e) => error = e,
            }
        }
        Err(error)
    }
}

/// Blobs held in memory, for tests.
#[derive(Default)]
pub struct MemoryBlobs(Mutex<HashMap<BlobHash, Vec<u8>>>);

impl MemoryBlobs {
    /// Stores a blob and returns its hash.
    pub fn insert(&self, data: Vec<u8>) -> BlobHash {
        let hash = BlobHash::of(&data);
        self.insert_as(hash, data);
        hash
    }

    /// Stores data under any hash, to imitate a lying server.
    pub fn insert_as(&self, hash: BlobHash, data: Vec<u8>) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(hash, data);
    }
}

#[async_trait]
impl BlobFetcher for MemoryBlobs {
    async fn fetch(&self, hash: &BlobHash, max_len: usize) -> Result<Vec<u8>, BlobError> {
        let blobs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let data = blobs.get(hash).ok_or(BlobError::Unavailable)?;
        if data.len() > max_len {
            return Err(BlobError::TooLarge);
        }
        Ok(data.clone())
    }
}
