//! The client's configuration, `~/.config/soapstone/config.yaml`.
//!
//! It holds no secrets: signer keys are in the secret store.

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use nostr::nips::nip19::{FromBech32, Nip19Profile};
use nostr::{PublicKey, RelayUrl};
use serde::{Deserialize, Serialize};

use super::{Error, Result, random_hex};
use crate::blob::parse_server;
use crate::validate::{DEFAULT_MAX_BYTES, validate_box_name};

/// Relay used to reach a remote signer when none is configured.
pub const DEFAULT_SIGNER_RELAY: &str = "wss://relay.nsec.app";
/// How long a session key is reused when not configured.
pub const DEFAULT_SESSION_SECONDS: u64 = 3600;

/// Which key signs Blossom upload authorizations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UploadSigner {
    /// The account for a local key; a throwaway key for a remote signer, which
    /// would otherwise be asked for every blob.
    #[default]
    Auto,
    /// Always the account.
    Account,
    /// Always a key made for the upload.
    Throwaway,
}

/// A server and a box under a short name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remote {
    /// The server: npub, nprofile or hex.
    pub server: String,
    /// Relays, in addition to those in an nprofile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<String>,
    /// The box.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Account to use here instead of the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    /// Blossom servers to use here instead of the general ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blossom_servers: Vec<String>,
}

/// Where a remote's server is.
#[derive(Debug, Clone)]
pub struct Server {
    /// Its key.
    pub public_key: PublicKey,
    /// The relays it is reached on.
    pub relays: Vec<String>,
}

impl Remote {
    /// The server's key and every relay named for it.
    pub fn resolve(&self) -> Result<Server> {
        let text = self.server.trim();
        let text = text.strip_prefix("nostr:").unwrap_or(text);
        let (public_key, hints) = if text.starts_with("nprofile1") {
            let profile = Nip19Profile::from_bech32(text)
                .map_err(|_| Error::new("the server is not a valid nprofile"))?;
            (profile.public_key, profile.relays)
        } else {
            let key = PublicKey::parse(text)
                .map_err(|_| Error::new("the server must be an npub, nprofile or hex key"))?;
            (key, Vec::new())
        };
        let mut relays = self.relays.clone();
        for relay in &relays {
            check_relay(relay)?;
        }
        for hint in hints {
            let hint = hint.to_string();
            if !relays.contains(&hint) {
                relays.push(hint);
            }
        }
        if relays.is_empty() {
            return Err(Error::new(
                "no relay for this server: use an nprofile with relays, or add one with --relay",
            ));
        }
        Ok(Server { public_key, relays })
    }
}

/// Refuses anything but a ws or wss URL.
pub fn check_relay(relay: &str) -> Result<RelayUrl> {
    RelayUrl::parse(relay).map_err(|_| Error::new(format!("invalid relay URL: {relay}")))
}

/// The configuration file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClientConfig {
    /// The default account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    /// Servers and boxes by alias.
    pub remotes: BTreeMap<String, Remote>,
    /// Blossom servers to upload to and read from. The Soapstone server must
    /// fetch from at least one of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blossom_servers: Vec<String>,
    /// Relays for pairing with a remote signer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub signer_relays: Vec<String>,
    /// How long a session key is reused with a remote signer, in seconds. 0
    /// keeps none, so the signer is asked for every command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_seconds: Option<u64>,
    /// Which key signs uploads.
    pub upload_signer: UploadSigner,
    /// Largest note or attachment to send or accept, in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_note_bytes: Option<usize>,
}

impl ClientConfig {
    /// Reads `path`. A missing file is an empty configuration.
    pub fn load(path: &Path) -> Result<Self> {
        load_yaml(path)
    }

    /// Writes `path`, replacing it.
    pub fn save(&self, path: &Path) -> Result<()> {
        save_yaml(path, self)
    }

    /// The remote called `alias`.
    pub fn remote(&self, alias: &str) -> Result<&Remote> {
        self.remotes.get(alias).ok_or_else(|| {
            Error::new(format!(
                "no remote called {alias}; add it with `soapstone remote add`"
            ))
        })
    }

    /// Adds or replaces a remote after checking it.
    pub fn add_remote(&mut self, alias: &str, remote: Remote) -> Result<()> {
        if alias.is_empty() || alias.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(Error::new("a remote alias is one word"));
        }
        validate_box_name(&remote.box_name).map_err(Error::new)?;
        remote.resolve()?;
        check_blossom(&remote.blossom_servers)?;
        self.remotes.insert(alias.to_string(), remote);
        Ok(())
    }

    /// The configured Blossom servers for a remote; empty to ask the server.
    pub fn blossom_for<'a>(&'a self, remote: &'a Remote) -> Result<&'a [String]> {
        let servers = if remote.blossom_servers.is_empty() {
            &self.blossom_servers
        } else {
            &remote.blossom_servers
        };
        check_blossom(servers)?;
        Ok(servers)
    }

    /// Relays for pairing with a remote signer.
    pub fn signer_relays(&self) -> Vec<String> {
        if self.signer_relays.is_empty() {
            vec![DEFAULT_SIGNER_RELAY.into()]
        } else {
            self.signer_relays.clone()
        }
    }

    /// Session lifetime, within what CEP-75 servers accept by default.
    pub fn session_seconds(&self) -> u64 {
        self.session_seconds
            .unwrap_or(DEFAULT_SESSION_SECONDS)
            .min(86_400)
    }

    /// The size limit for notes.
    pub fn max_note_bytes(&self) -> usize {
        self.max_note_bytes.unwrap_or(DEFAULT_MAX_BYTES)
    }
}

fn check_blossom(servers: &[String]) -> Result<()> {
    for server in servers {
        parse_server(server)
            .map_err(|_| Error::new(format!("invalid Blossom server URL: {server}")))?;
    }
    Ok(())
}

/// What is used of the Blossom servers a server names: it chooses where the
/// client connects, so https only, and a few.
pub fn advertised_blossom(servers: Vec<String>) -> Vec<String> {
    servers
        .into_iter()
        .filter(|s| parse_server(s).is_ok_and(|url| url.scheme() == "https"))
        .take(4)
        .collect()
}

/// The configuration path: `$XDG_CONFIG_HOME` or `~/.config`, then
/// `soapstone/config.yaml`.
pub fn default_path() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .ok_or_else(|| Error::new("HOME is not set; pass --config"))?;
    Ok(base.join("soapstone").join("config.yaml"))
}

/// Reads YAML; a missing file is the default value.
pub(crate) fn load_yaml<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    match fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(T::default()),
        Ok(text) => serde_yaml_ng::from_str(&text)
            .map_err(|e| Error::new(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(Error::new(format!("cannot read {}: {e}", path.display()))),
    }
}

pub(crate) fn save_yaml(path: &Path, value: &impl Serialize) -> Result<()> {
    let text = serde_yaml_ng::to_string(value).map_err(Error::new)?;
    write_private(path, text.as_bytes())
}

/// Replaces `path` with a file only its owner can access.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let failed = |e: std::io::Error| Error::new(format!("cannot write {}: {e}", path.display()));
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir).map_err(failed)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", random_hex::<6>()?));
    let temporary = PathBuf::from(temporary);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(data)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        // Only the file created just above.
        let _ = fs::remove_file(&temporary);
    }
    written.map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::advertised_blossom;

    #[test]
    fn only_https_blossom_servers_are_taken_from_a_server() {
        let named = [
            "http://127.0.0.1:1",
            "https://a.example",
            "file:///etc",
            "https://u:p@b.example",
            "https://c.example",
        ];
        assert_eq!(
            advertised_blossom(named.map(String::from).to_vec()),
            ["https://a.example", "https://c.example"]
        );
    }
}
