//! Signer profiles.
//!
//! `accounts.yaml`, beside the configuration, lists them without their
//! secrets. A secret store holds each account's key and its session keys.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nostr::nips::nip19::ToBech32;
use nostr::{Keys, NostrSigner, PublicKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::config::{load_yaml, save_yaml};
use super::secrets::{SecretStore, Storage, Stores};
use super::{Error, Result, now, random_hex, signer};

/// How an account signs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A secret key held here.
    Nsec,
    /// A remote signer (NIP-46).
    Bunker,
}

/// One profile, as listed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// The user's public key.
    pub public_key: PublicKey,
    /// How it signs.
    pub kind: Kind,
    /// Where its secrets are.
    pub storage: Storage,
    /// Name of its secret in that store.
    pub secret: String,
}

impl Profile {
    /// The key as npub.
    pub fn npub(&self) -> String {
        match self.public_key.to_bech32() {
            Ok(npub) => npub,
            Err(never) => match never {},
        }
    }

    fn sessions_name(&self) -> String {
        format!("{}-sessions", self.secret)
    }
}

/// What a new account signs with.
pub enum Credential {
    /// A secret key.
    Nsec(Keys),
    /// A paired remote signer.
    Bunker {
        /// The signer.
        remote: signer::Remote,
        /// The user it signs for.
        user: PublicKey,
    },
}

/// How to sign as an account.
pub enum Identity {
    /// With its own key.
    Local(Keys),
    /// Through a remote signer.
    Remote {
        /// The user.
        user: PublicKey,
        /// Asks the signer.
        signer: Arc<dyn NostrSigner>,
    },
}

impl Identity {
    /// The user's public key.
    pub fn public_key(&self) -> PublicKey {
        match self {
            Self::Local(keys) => keys.public_key(),
            Self::Remote { user, .. } => *user,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Session {
    key: String,
    expires: u64,
}

/// The accounts on this machine.
pub struct Accounts {
    path: PathBuf,
    profiles: BTreeMap<String, Profile>,
    stores: Stores,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    profiles: BTreeMap<String, Profile>,
}

impl Accounts {
    /// The accounts beside `config`, with the system's keyring.
    pub fn open(config: &Path) -> Result<Self> {
        let dir = config.parent().unwrap_or_else(|| Path::new("."));
        Self::with_stores(
            dir.join("accounts.yaml"),
            Stores::system(dir.join("secrets")),
        )
    }

    /// The accounts listed in `path`, with the given stores.
    pub fn with_stores(path: PathBuf, stores: Stores) -> Result<Self> {
        let file: File = load_yaml(&path)?;
        Ok(Self {
            path,
            profiles: file.profiles,
            stores,
        })
    }

    /// Every profile by name.
    pub fn profiles(&self) -> &BTreeMap<String, Profile> {
        &self.profiles
    }

    /// The profile called `name`.
    pub fn profile(&self, name: &str) -> Result<&Profile> {
        self.profiles.get(name).ok_or_else(|| {
            Error::new(format!(
                "no account called {name}; see `soapstone account whoami`"
            ))
        })
    }

    fn save(&self) -> Result<()> {
        save_yaml(
            &self.path,
            &File {
                profiles: self.profiles.clone(),
            },
        )
    }

    /// Saves a profile, replacing one of the same name. `storage` of `None`
    /// means the keyring, or a file if the keyring does not work; the returned
    /// text then says why.
    pub fn add(
        &mut self,
        name: &str,
        credential: Credential,
        storage: Option<Storage>,
    ) -> Result<(Profile, Option<String>)> {
        if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(Error::new("an account name is one word"));
        }
        let (kind, public_key, secret) = match credential {
            Credential::Nsec(keys) => (
                Kind::Nsec,
                keys.public_key(),
                Zeroizing::new(keys.secret_key().to_secret_hex()),
            ),
            Credential::Bunker { remote, user } => (Kind::Bunker, user, remote.to_secret()?),
        };
        let id = random_hex::<16>()?;
        let mut warning = None;
        let storage = match storage {
            Some(storage) => {
                self.stores.of(storage).set(&id, &secret)?;
                storage
            }
            None => match self.stores.keyring.set(&id, &secret) {
                Ok(()) => Storage::Keyring,
                Err(e) => {
                    warning = Some(format!("{e}; keeping the secret in a file instead"));
                    self.stores.file.set(&id, &secret)?;
                    Storage::File
                }
            },
        };
        let profile = Profile {
            public_key,
            kind,
            storage,
            secret: id,
        };
        let old = self.profiles.insert(name.into(), profile.clone());
        self.save()?;
        if let Some(old) = old {
            self.forget(&old)?;
        }
        Ok((profile, warning))
    }

    fn forget(&self, profile: &Profile) -> Result<()> {
        let store = self.stores.of(profile.storage);
        store.delete(&profile.sessions_name())?;
        store.delete(&profile.secret)
    }

    /// Removes a profile, its key and its session keys.
    pub fn remove(&mut self, name: &str) -> Result<Profile> {
        let profile = self.profile(name)?.clone();
        // Secrets first: if that fails, the profile stays and can be retried.
        self.forget(&profile)?;
        self.profiles.remove(name);
        self.save()?;
        Ok(profile)
    }

    fn secret(&self, name: &str, profile: &Profile) -> Result<Zeroizing<String>> {
        self.stores
            .of(profile.storage)
            .get(&profile.secret)?
            .ok_or_else(|| {
                Error::new(format!(
                    "the secret of account {name} is gone; log in again"
                ))
            })
    }

    /// How to sign as `name`. A remote signer is not contacted yet.
    pub fn identity(&self, name: &str) -> Result<Identity> {
        let profile = self.profile(name)?;
        let secret = self.secret(name, profile)?;
        match profile.kind {
            Kind::Nsec => {
                let keys = Keys::parse(secret.trim())
                    .map_err(|_| Error::new("the stored key is unreadable"))?;
                if keys.public_key() != profile.public_key {
                    return Err(Error::new("the stored key is not the account's"));
                }
                Ok(Identity::Local(keys))
            }
            Kind::Bunker => Ok(Identity::Remote {
                user: profile.public_key,
                signer: Arc::new(signer::Remote::from_secret(&secret)?.connect()?),
            }),
        }
    }

    /// The transport key to use with `server` for a remote signer.
    ///
    /// While the server holds its authorization, this key can act as the user
    /// there, so it is kept with the secrets and replaced after `lifetime`
    /// seconds. A lifetime of 0 keeps nothing.
    pub fn session_keys(&self, name: &str, server: &PublicKey, lifetime: u64) -> Result<Keys> {
        if lifetime == 0 {
            return Ok(Keys::generate());
        }
        let profile = self.profile(name)?;
        let store: &dyn SecretStore = self.stores.of(profile.storage);
        let entry = profile.sessions_name();
        let mut sessions: BTreeMap<String, Session> = store
            .get(&entry)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let time = now();
        // A key that claims to live longer than asked was made under a longer
        // lifetime, or by a wrong clock.
        sessions.retain(|_, s| s.expires > time && s.expires <= time + lifetime);
        let server = server.to_hex();
        if let Some(keys) = sessions.get(&server).and_then(|s| Keys::parse(&s.key).ok()) {
            return Ok(keys);
        }
        let keys = Keys::generate();
        sessions.insert(
            server,
            Session {
                key: keys.secret_key().to_secret_hex(),
                expires: time + lifetime,
            },
        );
        let text = Zeroizing::new(serde_json::to_string(&sessions).map_err(Error::new)?);
        store.set(&entry, &text)?;
        Ok(keys)
    }
}
