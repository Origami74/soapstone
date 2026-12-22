//! Posting and reading: what happens to a note's text on this side.

use std::sync::Arc;

use nostr::{Keys, NostrSigner, PublicKey};

use super::account::Identity;
use super::config::UploadSigner;
use super::connection::Connection;
use super::{Error, Result, blossom};
use crate::blob::{BlobFetcher, DEFAULT_TIMEOUT, HttpBlossom};
use crate::crypto::{BLOB_OVERHEAD, NoteKey, decrypt, encrypt};
use crate::model::{BlobRef, Note, Posted};
use crate::validate::{BodyRules, DEFAULT_MAX_NESTING, normalize, validate_body};

/// The rules for a note on this side.
pub fn rules(max_bytes: usize) -> BodyRules {
    BodyRules {
        max_bytes,
        max_nesting: DEFAULT_MAX_NESTING,
    }
}

/// NFC-normalises and validates markdown before it is sent.
pub fn prepare(bytes: &[u8], rules: &BodyRules) -> Result<String> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::new("not valid UTF-8"))?;
    let text = normalize(text);
    if text.trim().is_empty() {
        return Err(Error::new("the note is empty"));
    }
    validate_body(text.as_bytes(), rules).map_err(Error::new)?;
    Ok(text)
}

/// The key that signs uploads.
pub fn upload_signer(choice: UploadSigner, identity: &Identity) -> Arc<dyn NostrSigner> {
    match (choice, identity) {
        (UploadSigner::Throwaway, _) | (UploadSigner::Auto, Identity::Remote { .. }) => {
            Arc::new(Keys::generate())
        }
        (_, Identity::Local(keys)) => Arc::new(keys.clone()),
        (UploadSigner::Account, Identity::Remote { signer, .. }) => signer.clone(),
    }
}

/// A note to send: texts already through [`prepare`].
pub struct Draft<'a> {
    /// The box.
    pub box_name: &'a str,
    /// The body.
    pub body: &'a str,
    /// Attachments.
    pub attachments: &'a [String],
    /// Tags.
    pub tags: &'a [String],
    /// The note this answers.
    pub reply_to: Option<&'a str>,
}

/// Encrypts each text with its own key, uploads the ciphertext and posts.
pub async fn post(
    connection: &Connection,
    servers: &[String],
    signer: &dyn NostrSigner,
    draft: Draft<'_>,
) -> Result<Posted> {
    let mut blobs = Vec::new();
    let mut uploaded = Vec::new();
    for text in std::iter::once(draft.body).chain(draft.attachments.iter().map(String::as_str)) {
        let key = NoteKey::generate().map_err(Error::new)?;
        let data = encrypt(&key, text.as_bytes()).map_err(Error::new)?;
        let sha256 = crate::crypto::BlobHash::of(&data);
        blossom::upload(servers, signer, &data).await?;
        uploaded.push(sha256);
        blobs.push(BlobRef { sha256, key });
    }
    let posted = connection
        .note_post(
            draft.box_name,
            &blobs[0],
            &blobs[1..],
            draft.tags,
            draft.reply_to,
        )
        .await;
    match posted {
        Ok(posted) => Ok(posted),
        Err(error) => {
            // Only when the server refused: after a timeout the note may exist.
            if error.to_string().starts_with("server: ") {
                for hash in &uploaded {
                    // Best effort: without its key the blob is unreadable.
                    let _ = blossom::delete(servers, signer, hash).await;
                }
            }
            Err(error)
        }
    }
}

/// Deletes a note, then asks the Blossom `servers` to drop its blobs if the
/// note is `me`'s own: another author's note may name a blob that `signer`
/// uploaded for something else. Returns how many blobs were removed, of how
/// many.
pub async fn delete(
    connection: &Connection,
    servers: Option<&[String]>,
    signer: &dyn NostrSigner,
    me: PublicKey,
    box_name: &str,
    id: &str,
) -> Result<(usize, usize)> {
    let own = match connection.note_get(box_name, id).await {
        Ok(note) => note.author == me,
        // Without the right to read, only one's own notes can be deleted.
        Err(error) => error.to_string().starts_with("server: not allowed"),
    };
    let deleted = connection.note_delete(box_name, id).await?;
    let mut removed = 0;
    if let Some(servers) = servers.filter(|_| own) {
        for hash in &deleted.blobs {
            // Best effort: without its key the blob is unreadable.
            let done = blossom::delete(servers, signer, hash).await;
            removed += usize::from(done.unwrap_or(false));
        }
    }
    Ok((removed, deleted.blobs.len()))
}

/// A note's text, fetched and checked.
pub struct Contents {
    /// The body.
    pub body: String,
    /// Attachments, in order.
    pub attachments: Vec<String>,
    /// Some text has bidirectional controls.
    pub bidi: bool,
}

/// Fetches each blob by hash, checks it, decrypts it and applies the content
/// rules again: neither the author nor the server is taken at their word.
pub async fn read(note: &Note, servers: &[String], rules: &BodyRules) -> Result<Contents> {
    let fetcher = HttpBlossom::new(servers, DEFAULT_TIMEOUT).map_err(Error::new)?;
    let mut texts = Vec::new();
    let mut bidi = false;
    for blob in std::iter::once(&note.blob).chain(&note.attachments) {
        let (text, has_bidi) = open(&fetcher, blob, rules).await?;
        texts.push(text);
        bidi |= has_bidi;
    }
    let body = texts.remove(0);
    Ok(Contents {
        body,
        attachments: texts,
        bidi,
    })
}

/// One blob's text and whether it has bidirectional controls.
pub async fn open(
    fetcher: &dyn BlobFetcher,
    blob: &BlobRef,
    rules: &BodyRules,
) -> Result<(String, bool)> {
    let max = rules.max_bytes.saturating_add(BLOB_OVERHEAD);
    let data = fetcher.fetch(&blob.sha256, max).await.map_err(Error::new)?;
    if data.len() > max || crate::crypto::BlobHash::of(&data) != blob.sha256 {
        return Err(Error::new("the blob is not the one the note names"));
    }
    let plain = decrypt(&blob.key, &data).map_err(Error::new)?;
    let body = validate_body(&plain, rules)
        .map_err(|e| Error::new(format!("the note breaks the content rules: {e}")))?;
    Ok((body.text.to_string(), body.has_bidi))
}
