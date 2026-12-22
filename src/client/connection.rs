//! The ContextVM session with a server, and the tools over it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use contextvm_sdk::RelayPoolTrait;
use contextvm_sdk::core::types::EncryptionMode;
use contextvm_sdk::transport::client::{
    ClientAuthorizationConfig, NostrClientTransport, NostrClientTransportConfig,
};
use nostr::nips::nip19::ToBech32;
use nostr::{Keys, PublicKey};
use rmcp::model::{CallToolRequestParams, ClientConfig, RequestMetaObject};
use rmcp::service::RunningService;
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::account::Identity;
use super::config::{Server, advertised_blossom};
use super::{Error, Result, random_hex};
use crate::model::*;

/// How long to wait for the server.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// How much longer while a signer is being asked: the SDK gives it this long.
const SIGNING_TIMEOUT: Duration = Duration::from_secs(660);
/// How long the transport remembers an unanswered request.
const RETENTION: Duration = Duration::from_secs(720);
/// Stop following `next` after this many notes.
const MAX_LISTED: usize = 100_000;

struct Handler {
    /// Makes this session's `initialize` unlike any other. Without it, two
    /// runs with one session key in the same second send the same event, and
    /// the server drops the second as a replay.
    nonce: String,
}

impl ClientHandler for Handler {
    fn get_info(&self) -> ClientConfig {
        let mut info = ClientConfig::default();
        info.client_info.name = "soapstone".into();
        info.client_info.version = format!("{}+{}", env!("CARGO_PKG_VERSION"), self.nonce);
        info
    }
}

/// What to connect with.
pub struct Options {
    /// The server.
    pub server: Server,
    /// Who is calling.
    pub identity: Identity,
    /// The transport key when the identity is remote.
    pub session: Keys,
    /// Lifetime asked for in a CEP-75 authorization, in seconds.
    pub lifetime: u64,
    /// How long to wait for the server.
    pub timeout: Duration,
}

/// An open session.
pub struct Connection {
    service: RunningService<RoleClient, Handler>,
    signing: Arc<AtomicBool>,
    timeout: Duration,
}

fn explain(error: impl std::fmt::Display, signing: &AtomicBool) -> Error {
    let text = error.to_string();
    if text.contains("-32044") || text.contains("Authorization Required") {
        if signing.load(Ordering::SeqCst) {
            return Error::new(
                "not authorized: the signer refused or did not answer, \
                 or the server rejected the authorization",
            );
        }
        return Error::new(
            "the server does not accept this identity: ask a box owner for a role \
             (see `soapstone account whoami` for your npub)",
        );
    }
    Error::new(text)
}

/// Waits for `work`, for longer if the signer has been asked meanwhile.
async fn bounded<T>(
    work: impl Future<Output = T>,
    timeout: Duration,
    signing: &AtomicBool,
) -> Result<T> {
    let mut work = std::pin::pin!(work);
    if let Ok(done) = tokio::time::timeout(timeout, &mut work).await {
        return Ok(done);
    }
    if signing.load(Ordering::SeqCst)
        && let Ok(done) = tokio::time::timeout(SIGNING_TIMEOUT, &mut work).await
    {
        return Ok(done);
    }
    Err(Error::new(
        "the server did not answer in time; check that it is running and which relays it uses",
    ))
}

impl Connection {
    /// Connects over the server's relays.
    pub async fn open(options: Options) -> Result<Self> {
        Self::open_with(options, None).await
    }

    /// Like [`open`](Self::open), over `pool` if given, whose key is then the
    /// transport key.
    pub async fn open_with(
        options: Options,
        pool: Option<Arc<dyn RelayPoolTrait>>,
    ) -> Result<Self> {
        let Options {
            server,
            identity,
            session,
            lifetime,
            timeout,
        } = options;
        let mut config = NostrClientTransportConfig::default()
            .with_server_pubkey(server.public_key.to_hex())
            .with_relay_urls(server.relays)
            .with_encryption_mode(EncryptionMode::Required)
            .with_timeout(RETENTION)
            // The SDK would otherwise look on public relays of its own.
            .with_discovery_relay_urls(Vec::new());

        let signing = Arc::new(AtomicBool::new(false));
        let transport_keys = match identity {
            // Its own key signs the traffic: nothing to authorize.
            Identity::Local(keys) => keys,
            Identity::Remote { user, signer } => {
                let asked = signing.clone();
                let mut authorization = ClientAuthorizationConfig::new(signer)
                    .with_identity_pubkey(user)
                    .with_describe(move |context| {
                        asked.store(true, Ordering::SeqCst);
                        eprintln!("Asking your signer to authorize this client; approve it there.");
                        let server = match context.server_pubkey.to_bech32() {
                            Ok(npub) => npub,
                            Err(never) => match never {},
                        };
                        format!(
                            "Allow the soapstone CLI to use server {server} as you until {}",
                            context.expires_at.to_human_datetime()
                        )
                    });
                if lifetime > 0 {
                    authorization = authorization.with_lifetime_secs(lifetime);
                }
                config = config.with_authorization(authorization);
                session
            }
        };
        let transport = match pool {
            Some(pool) => NostrClientTransport::with_relay_pool(config, pool).await,
            None => NostrClientTransport::new(transport_keys, config).await,
        }
        .map_err(Error::new)?;

        let handler = Handler {
            nonce: random_hex::<8>()?,
        };
        let service = bounded(handler.serve(transport), timeout, &signing)
            .await?
            .map_err(|e| explain(e, &signing))?;
        Ok(Self {
            service,
            signing,
            timeout,
        })
    }

    /// Ends the session.
    pub async fn close(self) {
        // Nothing is waiting, so a failure to close is of no consequence.
        let _ = self.service.cancel().await;
    }

    async fn call(&self, tool: &'static str, arguments: Value) -> Result<Value> {
        let Value::Object(arguments) = arguments else {
            return Err(Error::new("arguments must be an object"));
        };
        let mut request = CallToolRequestParams::new(tool).with_arguments(arguments);
        // For the same reason as the nonce of the handshake.
        let mut meta = Map::new();
        meta.insert("nonce".into(), Value::String(random_hex::<8>()?));
        request.meta = Some(RequestMetaObject::from(meta));
        let result = bounded(self.service.call_tool(request), self.timeout, &self.signing)
            .await?
            .map_err(|e| explain(e, &self.signing))?;
        let text = result
            .content
            .first()
            .and_then(|c| c.as_text())
            .map(|t| t.text.as_str())
            .ok_or_else(|| Error::new("the server sent an empty result"))?;
        if result.is_error == Some(true) {
            return Err(Error::new(format!("server: {text}")));
        }
        serde_json::from_str(text).map_err(|_| Error::new("the server sent an unreadable result"))
    }

    async fn get<T: DeserializeOwned>(&self, tool: &'static str, arguments: Value) -> Result<T> {
        parse(self.call(tool, arguments).await?)
    }

    /// `server_info`.
    pub async fn server_info(&self) -> Result<ServerInfo> {
        self.get("server_info", json!({})).await
    }

    /// The Blossom servers to use: the configured ones, else the server's.
    pub async fn blossom_servers(&self, configured: &[String]) -> Result<Vec<String>> {
        if !configured.is_empty() {
            return Ok(configured.to_vec());
        }
        let advertised = advertised_blossom(self.server_info().await?.blossom_servers);
        if advertised.is_empty() {
            return Err(Error::new(
                "the server names no https Blossom server: set blossom_servers in the configuration",
            ));
        }
        Ok(advertised)
    }

    /// `box_list`.
    pub async fn box_list(&self) -> Result<Vec<BoxInfo>> {
        self.get("box_list", json!({})).await
    }

    /// `box_create`.
    pub async fn box_create(&self, name: &str, owners: &[PublicKey]) -> Result<BoxInfo> {
        let owners: Vec<String> = owners.iter().map(PublicKey::to_hex).collect();
        self.get("box_create", json!({ "name": name, "owners": owners }))
            .await
    }

    /// `tag_list`.
    pub async fn tag_list(&self, box_name: &str) -> Result<Vec<TagInfo>> {
        let mut result = self.call("tag_list", json!({ "box": box_name })).await?;
        parse(result["untrusted_data"]["tags"].take())
    }

    /// `tag_describe`.
    pub async fn tag_describe(&self, box_name: &str, tag: &str, description: &str) -> Result<()> {
        let arguments = json!({ "box": box_name, "tag": tag, "description": description });
        self.call("tag_describe", arguments).await.map(drop)
    }

    /// `note_post`.
    pub async fn note_post(
        &self,
        box_name: &str,
        blob: &BlobRef,
        attachments: &[BlobRef],
        tags: &[String],
        reply_to: Option<&str>,
    ) -> Result<Posted> {
        let arguments = json!({
            "box": box_name,
            "blob": blob,
            "attachments": attachments,
            "tags": tags,
            "reply_to": reply_to,
        });
        self.get("note_post", arguments).await
    }

    /// Every note of a `note_list`, following the pages, oldest first.
    pub async fn note_list(
        &self,
        box_name: &str,
        tag: Option<&str>,
        since: Option<u64>,
    ) -> Result<Vec<NoteSummary>> {
        let mut notes = Vec::new();
        let mut after: Option<u64> = None;
        loop {
            let arguments = json!({
                "box": box_name, "tag": tag, "since": since, "after": after,
            });
            let mut result = self.call("note_list", arguments).await?;
            let items = result["notes"]
                .as_array_mut()
                .ok_or_else(|| Error::new("the server sent an unreadable list"))?;
            for item in items {
                notes.push(parse(unwrap(item["untrusted_data"].take())?)?);
            }
            let next = result["next"].as_u64();
            match next {
                None => return Ok(notes),
                // A cursor that does not move would loop for ever.
                Some(n) if after.is_some_and(|a| n <= a) => {
                    return Err(Error::new("the server sent a page cursor that goes back"));
                }
                Some(_) if notes.len() >= MAX_LISTED => {
                    return Err(Error::new("too many notes; narrow with --since or --tag"));
                }
                Some(n) => after = Some(n),
            }
        }
    }

    /// `note_get`.
    pub async fn note_get(&self, box_name: &str, id: &str) -> Result<Note> {
        let mut result = self
            .call("note_get", json!({ "box": box_name, "id": id }))
            .await?;
        let mut note = unwrap(result["untrusted_data"].take())?;
        note["box"] = result_box(box_name);
        let note: Note = parse(note)?;
        if note.id != id {
            return Err(Error::new("the server answered with another note"));
        }
        Ok(note)
    }

    /// `note_delete`.
    pub async fn note_delete(&self, box_name: &str, id: &str) -> Result<Deleted> {
        self.get("note_delete", json!({ "box": box_name, "id": id }))
            .await
    }

    /// `acl_get`.
    pub async fn acl_get(&self, box_name: &str) -> Result<Acl> {
        self.get("acl_get", json!({ "box": box_name })).await
    }

    /// `acl_set`.
    pub async fn acl_set(
        &self,
        box_name: &str,
        add: &[(PublicKey, Role)],
        remove: &[(PublicKey, Role)],
    ) -> Result<Acl> {
        let entries = |list: &[(PublicKey, Role)]| -> Vec<Value> {
            list.iter()
                .map(|(key, role)| json!({ "pubkey": key.to_hex(), "role": role }))
                .collect()
        };
        let arguments = json!({ "box": box_name, "add": entries(add), "remove": entries(remove) });
        self.get("acl_set", arguments).await
    }
}

fn result_box(name: &str) -> Value {
    Value::String(name.into())
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value).map_err(|_| Error::new("the server sent an unreadable result"))
}

/// Undoes the server's envelope: the author and tags go back into the note.
fn unwrap(mut wrapped: Value) -> Result<Value> {
    let mut note = wrapped["note"].take();
    if !note.is_object() {
        return Err(Error::new("the server sent an unreadable note"));
    }
    note["author"] = wrapped["author"].take();
    note["tags"] = wrapped["tags"].take();
    Ok(note)
}
