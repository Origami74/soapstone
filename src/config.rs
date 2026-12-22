//! Server configuration, in YAML.

use std::path::{Path, PathBuf};

use nostr::{PublicKey, RelayUrl};
use serde::Deserialize;

use crate::blob::parse_server;
use crate::keyfile::MASTER_CREDENTIAL;
use crate::model::npub;
use crate::validate::{
    BodyRules, DEFAULT_MAX_BYTES, DEFAULT_MAX_DESCRIPTION_CHARS, DEFAULT_MAX_NESTING,
};

/// Rate limits and quotas. Every field has a default.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Plaintext size of a note or attachment, in bytes.
    pub max_note_bytes: usize,
    /// Nested markdown structures.
    pub max_nesting: usize,
    /// Characters in a tag description.
    pub max_description_chars: usize,
    /// Tags on one note.
    pub max_tags_per_note: usize,
    /// Tags in one box.
    pub max_tags_per_box: usize,
    /// Attachments on one note.
    pub max_attachments: usize,
    /// Role entries in one box.
    pub max_acl_entries: usize,
    /// Notes in one box.
    pub max_notes_per_box: u64,
    /// Notes one poster can have in one box.
    pub max_notes_per_poster: u64,
    /// Encrypted bytes in one box.
    pub max_bytes_per_box: u64,
    /// Encrypted bytes one poster can have in one box.
    pub max_bytes_per_poster: u64,
    /// Tool calls by one caller in any minute.
    pub requests_per_minute: usize,
    /// Post attempts by one poster in any hour.
    pub posts_per_hour_per_poster: usize,
    /// Posts to one box in any hour.
    pub posts_per_hour_per_box: usize,
    /// Notes being fetched and checked at the same time.
    pub max_concurrent_posts: usize,
    /// Most notes in one `note_list` page.
    pub max_page_size: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_note_bytes: DEFAULT_MAX_BYTES,
            max_nesting: DEFAULT_MAX_NESTING,
            max_description_chars: DEFAULT_MAX_DESCRIPTION_CHARS,
            max_tags_per_note: 10,
            max_tags_per_box: 500,
            max_attachments: 4,
            max_acl_entries: 500,
            max_notes_per_box: 10_000,
            max_notes_per_poster: 1_000,
            max_bytes_per_box: 256 * 1024 * 1024,
            max_bytes_per_poster: 64 * 1024 * 1024,
            requests_per_minute: 120,
            posts_per_hour_per_poster: 60,
            posts_per_hour_per_box: 600,
            max_concurrent_posts: 4,
            max_page_size: 100,
        }
    }
}

impl Limits {
    /// The content rules these limits imply.
    pub fn body_rules(&self) -> BodyRules {
        BodyRules {
            max_bytes: self.max_note_bytes,
            max_nesting: self.max_nesting,
        }
    }
}

/// Why a configuration was refused.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Not valid YAML, or an unknown or missing field.
    #[error("invalid configuration: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),
    /// A Blossom server is not a plain http or https URL.
    #[error("invalid Blossom server URL: {0}")]
    ServerUrl(String),
    /// A relay is not a ws or wss URL.
    #[error("invalid relay URL: {0}")]
    RelayUrl(String),
}

/// The server's configuration file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// SQLite database path.
    pub database: PathBuf,
    /// Master key file, mode 0600. Without it, the systemd credential
    /// `master.key` is used.
    #[serde(default)]
    pub master_key_file: Option<PathBuf>,
    /// Server secret key file (nsec or hex), mode 0600. Without it, the
    /// systemd credential `server.key` is used.
    #[serde(default)]
    pub server_key_file: Option<PathBuf>,
    /// Relays to serve on. Needed by `serve`.
    #[serde(default)]
    pub relays: Vec<String>,
    /// Whether to publish ContextVM announcements and a relay list, to the
    /// relays above only.
    #[serde(default)]
    pub announce: bool,
    /// Public keys (npub or hex) allowed to create boxes.
    #[serde(default, with = "npub::list")]
    pub admins: Vec<PublicKey>,
    /// Base URLs of the Blossom servers to fetch notes from.
    pub blossom_servers: Vec<String>,
    /// Rate limits and quotas.
    #[serde(default)]
    pub limits: Limits,
}

impl Config {
    /// The master key file: the configured one, else the credential in
    /// `credentials`, which is systemd's `$CREDENTIALS_DIRECTORY`.
    pub fn master_key_path(&self, credentials: Option<&Path>) -> Option<PathBuf> {
        self.master_key_file
            .clone()
            .or_else(|| credentials.map(|dir| dir.join(MASTER_CREDENTIAL)))
    }

    /// Parses and checks a YAML document.
    pub fn from_yaml(yaml: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_yaml_ng::from_str(yaml)?;
        for server in &config.blossom_servers {
            parse_server(server).map_err(|_| ConfigError::ServerUrl(server.clone()))?;
        }
        for relay in &config.relays {
            RelayUrl::parse(relay).map_err(|_| ConfigError::RelayUrl(relay.clone()))?;
        }
        Ok(config)
    }
}
