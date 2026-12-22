//! Requests and responses of the tools.
//!
//! The requests deserialize from tool arguments; clients deserialize the
//! responses. Public keys are accepted as npub or hex and written as npub.

use std::collections::BTreeSet;

use nostr::PublicKey;
use nostr::nips::nip19::ToBech32;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::crypto::{BlobHash, NoteKey};

pub(crate) mod npub {
    use nostr::PublicKey;
    use serde::ser::SerializeSeq;
    use serde::{Deserialize, Deserializer, Serializer};

    use super::to_npub;

    pub fn serialize<S: Serializer>(key: &PublicKey, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&to_npub(key))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PublicKey, D::Error> {
        let s = String::deserialize(d)?;
        PublicKey::parse(&s).map_err(serde::de::Error::custom)
    }

    pub mod list {
        use super::*;

        pub fn serialize<S: Serializer>(keys: &[PublicKey], s: S) -> Result<S::Ok, S::Error> {
            let mut seq = s.serialize_seq(Some(keys.len()))?;
            for key in keys {
                seq.serialize_element(&to_npub(key))?;
            }
            seq.end()
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PublicKey>, D::Error> {
            Vec::<String>::deserialize(d)?
                .iter()
                .map(|s| PublicKey::parse(s).map_err(serde::de::Error::custom))
                .collect()
        }
    }
}

/// The bech32 form of a public key.
fn to_npub(key: &PublicKey) -> String {
    match key.to_bech32() {
        Ok(s) => s,
        Err(never) => match never {},
    }
}

fn opt_npub<S: Serializer>(key: &Option<PublicKey>, s: S) -> Result<S::Ok, S::Error> {
    match key {
        Some(key) => npub::serialize(key, s),
        None => s.serialize_none(),
    }
}

fn de_opt_npub<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PublicKey>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|s| PublicKey::parse(&s).map_err(serde::de::Error::custom))
        .transpose()
}

/// A role in a box. The roles are independent: a person can hold several.
/// Only `Owner` includes the rights of the others.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Manages the lists and tags, deletes any note, and can read and post.
    Owner,
    /// Posts, tags, describes unlocked tags, deletes their own notes.
    Poster,
    /// Reads.
    Reader,
}

impl Role {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Poster => "poster",
            Self::Reader => "reader",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        [Self::Owner, Self::Poster, Self::Reader]
            .into_iter()
            .find(|r| r.as_str() == s)
    }
}

/// The roles one person holds in one box.
pub type Roles = BTreeSet<Role>;

/// Arguments naming a box, for `tag_list` and `acl_get`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoxRef {
    /// Box name.
    #[serde(rename = "box")]
    pub box_name: String,
}

/// Arguments of `box_create`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoxCreate {
    /// Name of the new box.
    pub name: String,
    /// Its owners, as npub or hex. The caller, if empty.
    #[serde(default, with = "npub::list")]
    #[schemars(with = "Vec<String>")]
    pub owners: Vec<PublicKey>,
}

/// One box as returned by `box_list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoxInfo {
    /// Box name.
    pub name: String,
    /// The caller's roles.
    pub roles: Roles,
    /// Creation time, Unix seconds.
    pub created_at: u64,
    /// Notes in the box, for owners and readers. A poster is not told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<u64>,
}

/// What the server says about itself, from `server_info`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerInfo {
    /// The Blossom servers it fetches notes from.
    pub blossom_servers: Vec<String>,
}

/// Arguments of `tag_describe`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TagDescribe {
    /// Box name.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Tag name; created if new.
    pub tag: String,
    /// What the tag is for.
    pub description: String,
}

/// One tag as returned by `tag_list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagInfo {
    /// Tag name.
    pub name: String,
    /// Untrusted text written by `described_by`.
    pub description: Option<String>,
    /// Who wrote the description.
    #[serde(serialize_with = "opt_npub", deserialize_with = "de_opt_npub")]
    pub described_by: Option<PublicKey>,
    /// The tag was created by a box owner.
    pub owner: bool,
    /// An owner described it, so posters cannot change the description.
    pub locked: bool,
}

/// An encrypted blob and the key that opens it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BlobRef {
    /// SHA-256 of the encrypted blob.
    #[schemars(with = "String")]
    pub sha256: BlobHash,
    /// Its key.
    #[schemars(with = "String")]
    pub key: NoteKey,
}

/// Arguments of `note_post`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotePost {
    /// Box name.
    #[serde(rename = "box")]
    pub box_name: String,
    /// The encrypted note body, already uploaded to Blossom.
    pub blob: BlobRef,
    /// Tags; new ones are created.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Id of a note in the same box that this one answers.
    #[serde(default)]
    pub reply_to: Option<String>,
    /// Further markdown blobs linked from the note.
    #[serde(default)]
    pub attachments: Vec<BlobRef>,
}

/// Result of `note_post`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Posted {
    /// Id of the new note.
    pub id: String,
    /// Time of posting, Unix seconds.
    pub created_at: u64,
    /// The text has bidirectional control characters.
    pub bidi_warning: bool,
}

/// Arguments of `note_list`.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteQuery {
    /// Box name.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Only notes with this tag.
    #[serde(default)]
    pub tag: Option<String>,
    /// Only notes posted at or after this Unix time.
    #[serde(default)]
    pub since: Option<u64>,
    /// The `next` value of the previous page.
    #[serde(default)]
    pub after: Option<u64>,
    /// Page size; the server caps it.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// One note in a list. Carries no key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteSummary {
    /// Note id.
    pub id: String,
    /// The authenticated author.
    #[serde(with = "npub")]
    pub author: PublicKey,
    /// Tags, sorted.
    pub tags: Vec<String>,
    /// The note this one answers, if it still exists.
    pub reply_to: Option<String>,
    /// Time of posting, Unix seconds.
    pub created_at: u64,
    /// SHA-256 of the encrypted body.
    pub sha256: BlobHash,
    /// Size of the encrypted body and attachments in bytes.
    pub size: u64,
    /// The text has bidirectional control characters.
    pub bidi_warning: bool,
}

/// Result of `note_list`, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotePage {
    /// The notes.
    pub notes: Vec<NoteSummary>,
    /// Pass as `after` to get the following page; absent on the last one.
    pub next: Option<u64>,
}

/// Arguments of `note_get` and `note_delete`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoteRef {
    /// Box name.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Note id.
    pub id: String,
}

/// Result of `note_get`: what a client needs to fetch and decrypt a note.
///
/// The content is untrusted. Present it with the author, box and tags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// Box name.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Note id.
    pub id: String,
    /// The authenticated author.
    #[serde(with = "npub")]
    pub author: PublicKey,
    /// Tags, sorted.
    pub tags: Vec<String>,
    /// The note this one answers, if it still exists.
    pub reply_to: Option<String>,
    /// Time of posting, Unix seconds.
    pub created_at: u64,
    /// The text has bidirectional control characters.
    pub bidi_warning: bool,
    /// The body.
    pub blob: BlobRef,
    /// Attachments, in the order posted.
    pub attachments: Vec<BlobRef>,
}

/// Result of `note_delete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Deleted {
    /// Blobs of the note. The server has dropped their keys; whoever uploaded
    /// them may also delete them from Blossom.
    pub blobs: Vec<BlobHash>,
}

/// Result of `acl_get` and `acl_set`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Acl {
    /// Owners.
    #[serde(with = "npub::list")]
    pub owners: Vec<PublicKey>,
    /// Posters.
    #[serde(with = "npub::list")]
    pub posters: Vec<PublicKey>,
    /// Readers.
    #[serde(with = "npub::list")]
    pub readers: Vec<PublicKey>,
}

/// One entry of a box's lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AclEntry {
    /// Whose role, as npub or hex.
    #[serde(with = "npub")]
    #[schemars(with = "String")]
    pub pubkey: PublicKey,
    /// Which role.
    pub role: Role,
}

/// Arguments of `acl_set`. Removals are applied first.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AclSet {
    /// Box name.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Entries to add.
    #[serde(default)]
    pub add: Vec<AclEntry>,
    /// Entries to remove.
    #[serde(default)]
    pub remove: Vec<AclEntry>,
}
