//! Uploading blobs to Blossom servers, and deleting them (BUD-02).

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use nostr::{EventBuilder, JsonUtil, Kind, NostrSigner, Tag, Timestamp};
use reqwest::{Client, Url, redirect};

use super::{Error, Result};
use crate::blob::parse_server;
use crate::crypto::BlobHash;

/// Time limit of one upload or deletion.
const TIMEOUT: Duration = Duration::from_secs(30);
/// How long an authorization stays valid.
const AUTH_SECONDS: u64 = 300;

fn client() -> Result<Client> {
    Client::builder()
        .timeout(TIMEOUT)
        .redirect(redirect::Policy::none())
        .build()
        .map_err(|_| Error::new("cannot set up the HTTP client"))
}

fn url(server: &str, path: &str) -> Result<Url> {
    parse_server(server)
        .ok()
        .and_then(|base| base.join(path).ok())
        .ok_or_else(|| Error::new(format!("invalid Blossom server URL: {server}")))
}

/// The `Authorization` header for one action on one blob.
pub async fn authorization(
    signer: &dyn NostrSigner,
    action: &str,
    hash: &BlobHash,
) -> Result<String> {
    let parse = |tag: [String; 2]| Tag::parse(tag).map_err(Error::new);
    let expires = Timestamp::now().as_secs() + AUTH_SECONDS;
    let tags = [
        parse(["t".into(), action.into()])?,
        parse(["x".into(), hash.to_hex()])?,
        parse(["expiration".into(), expires.to_string()])?,
    ];
    let user = signer.get_public_key().await.map_err(Error::new)?;
    let unsigned = EventBuilder::new(Kind::Custom(24242), format!("{action} a blob"))
        .tags(tags)
        .build(user);
    let event = signer
        .sign_event(unsigned)
        .await
        .map_err(|e| Error::new(format!("the upload was not signed: {e}")))?;
    Ok(format!("Nostr {}", STANDARD.encode(event.as_json())))
}

/// Uploads a blob to every server, and succeeds if one took it.
pub async fn upload(servers: &[String], signer: &dyn NostrSigner, data: &[u8]) -> Result<()> {
    let hash = BlobHash::of(data);
    let header = authorization(signer, "upload", &hash).await?;
    let client = client()?;
    let mut stored = false;
    let mut failures = Vec::new();
    for server in servers {
        let sent = client
            .put(url(server, "upload")?)
            .header(reqwest::header::AUTHORIZATION, &header)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(data.to_vec())
            .send()
            .await;
        match sent {
            Ok(response) if response.status().is_success() => stored = true,
            Ok(response) => failures.push(format!("{server}: {}", response.status())),
            Err(e) => failures.push(format!("{server}: {}", e.without_url())),
        }
    }
    if stored {
        Ok(())
    } else {
        Err(Error::new(format!(
            "no Blossom server took the upload: {}",
            failures.join("; ")
        )))
    }
}

/// Asks every server to delete a blob. True if one did. A server refuses
/// anyone but the uploader, so failure is normal.
pub async fn delete(servers: &[String], signer: &dyn NostrSigner, hash: &BlobHash) -> Result<bool> {
    let header = authorization(signer, "delete", hash).await?;
    let client = client()?;
    let mut deleted = false;
    for server in servers {
        let sent = client
            .delete(url(server, &hash.to_hex())?)
            .header(reqwest::header::AUTHORIZATION, &header)
            .send()
            .await;
        deleted |= sent.is_ok_and(|r| r.status().is_success());
    }
    Ok(deleted)
}
