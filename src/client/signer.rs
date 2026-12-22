//! Remote signers (NIP-46): a `bunker://` URL, or pairing with a
//! `nostrconnect://` code.

use std::time::Duration;

use nostr::nips::nip44;
use nostr::nips::nip46::NostrConnectURI;
use nostr::{Filter, Keys, Kind, NostrSigner, PublicKey, RelayUrl, Url};
use nostr_connect::client::{AuthUrlHandler, NostrConnect};
use nostr_sdk::{Client, RelayPoolNotification};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::{Error, Result, random_hex};
use crate::sanitize::terminal_line;

/// How long to wait for one answer from a signer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

/// A remote signer and the key this machine talks to it with.
#[derive(Serialize, Deserialize)]
pub struct Remote {
    /// `bunker://` URL.
    pub url: String,
    /// The local key the signer knows.
    pub client_key: String,
}

#[derive(Debug)]
struct PrintAuthUrl;

impl AuthUrlHandler for PrintAuthUrl {
    fn on_auth_url(
        &self,
        url: Url,
    ) -> nostr::util::BoxedFuture<'_, std::result::Result<(), Box<dyn std::error::Error>>> {
        Box::pin(async move {
            eprintln!(
                "The signer asks you to open: {}",
                terminal_line(url.as_str())
            );
            Ok(())
        })
    }
}

impl Remote {
    /// A signer named by a `bunker://` URL, with a new local key.
    pub fn from_bunker_url(url: &str) -> Result<Self> {
        let url = url.trim();
        match NostrConnectURI::parse(url) {
            Ok(uri) if uri.is_bunker() && !uri.relays().is_empty() => Ok(Self {
                url: url.into(),
                client_key: Keys::generate().secret_key().to_secret_hex(),
            }),
            // The parse error could repeat the URL's secret.
            _ => Err(Error::new("not a bunker:// URL with a relay")),
        }
    }

    pub(crate) fn to_secret(&self) -> Result<Zeroizing<String>> {
        Ok(Zeroizing::new(
            serde_json::to_string(self).map_err(Error::new)?,
        ))
    }

    pub(crate) fn from_secret(secret: &str) -> Result<Self> {
        serde_json::from_str(secret).map_err(|_| Error::new("the stored signer is unreadable"))
    }

    /// A signer. It connects when first asked to do something.
    pub fn connect(&self) -> Result<NostrConnect> {
        let uri = NostrConnectURI::parse(&self.url)
            .map_err(|_| Error::new("the stored signer is unreadable"))?;
        let keys = Keys::parse(&self.client_key)
            .map_err(|_| Error::new("the stored signer is unreadable"))?;
        let mut signer = NostrConnect::new(uri, keys, REQUEST_TIMEOUT, None).map_err(Error::new)?;
        signer.auth_url_handler(PrintAuthUrl);
        Ok(signer)
    }

    /// Asks the signer who it signs for, and drops the one-time secret from
    /// the URL.
    pub async fn pair(mut self) -> Result<(Self, PublicKey)> {
        let signer = self.connect()?;
        let failed = |e| Error::new(format!("the signer did not answer: {e}"));
        let user = signer.get_public_key().await.map_err(failed)?;
        self.url = signer.bunker_uri().await.map_err(Error::new)?.to_string();
        signer.shutdown().await;
        Ok((self, user))
    }
}

/// A `nostrconnect://` code waiting to be scanned.
pub struct Pairing {
    keys: Keys,
    relays: Vec<RelayUrl>,
    secret: String,
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Pairing {
    /// A new code for signers reachable on `relays`.
    pub fn new(relays: &[String]) -> Result<Self> {
        let relays = relays
            .iter()
            .map(|r| super::config::check_relay(r))
            .collect::<Result<Vec<_>>>()?;
        if relays.is_empty() {
            return Err(Error::new("no signer relay"));
        }
        Ok(Self {
            keys: Keys::generate(),
            relays,
            secret: random_hex::<16>()?,
        })
    }

    /// The URI for the signer.
    pub fn uri(&self) -> String {
        let mut uri = format!("nostrconnect://{}?", self.keys.public_key().to_hex());
        for relay in &self.relays {
            let relay = relay.to_string();
            uri.push_str(&format!("relay={}&", encode(relay.trim_end_matches('/'))));
        }
        let metadata = json!({ "name": "soapstone" }).to_string();
        uri.push_str(&format!(
            "secret={}&name=soapstone&perms={}&metadata={}",
            self.secret,
            encode("sign_event:27519,sign_event:24242"),
            encode(&metadata)
        ));
        uri
    }

    /// Listens for the signer that scanned the code. Call before showing it.
    pub async fn listen(self, timeout: Duration) -> Result<Listening> {
        let client = Client::default();
        for relay in &self.relays {
            client.add_relay(relay.clone()).await.map_err(Error::new)?;
        }
        client.connect().await;
        let notifications = client.notifications();
        let filter = Filter::new()
            .kind(Kind::NostrConnect)
            .pubkey(self.keys.public_key())
            .limit(0);
        client.subscribe(filter, None).await.map_err(Error::new)?;
        Ok(Listening {
            pairing: self,
            client,
            notifications,
            timeout,
        })
    }
}

/// A code that is being listened for.
pub struct Listening {
    pairing: Pairing,
    client: Client,
    notifications: tokio::sync::broadcast::Receiver<RelayPoolNotification>,
    timeout: Duration,
}

impl Listening {
    /// The URI for the signer.
    pub fn uri(&self) -> String {
        self.pairing.uri()
    }

    /// Waits for a signer that knows the code's secret.
    pub async fn wait(mut self) -> Result<(Remote, PublicKey)> {
        let Pairing {
            keys,
            relays,
            secret,
        } = &self.pairing;
        let found = tokio::time::timeout(self.timeout, async {
            while let Ok(notification) = self.notifications.recv().await {
                let RelayPoolNotification::Event { event, .. } = notification else {
                    continue;
                };
                let answer = nip44::decrypt(keys.secret_key(), &event.pubkey, &event.content)
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok());
                if answer.is_some_and(|a| a["result"].as_str() == Some(secret)) {
                    return Some(event.pubkey);
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(|| Error::new("no signer connected in time"))?;
        let url = NostrConnectURI::Bunker {
            remote_signer_public_key: found,
            relays: relays.clone(),
            secret: None,
        };
        self.client.shutdown().await;
        let remote = Remote {
            url: url.to_string(),
            client_key: keys.secret_key().to_secret_hex(),
        };
        remote.pair().await
    }
}

/// The code as a QR for a terminal with a dark background.
pub fn qr(uri: &str) -> Result<String> {
    use qrcode::render::unicode::Dense1x2;
    let code = qrcode::QrCode::new(uri.as_bytes()).map_err(Error::new)?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build())
}
