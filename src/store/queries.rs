use nostr::PublicKey;
use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::MasterKey;
use crate::crypto::{self, BlobHash, KEY_LEN, NONCE_LEN, NoteKey};
use crate::error::{Error, Result};
use crate::model::{Acl, BlobRef, BoxInfo, Note, NoteSummary, Role, Roles, TagInfo};

/// How the audit log names the local administrator.
const LOCAL_ACTOR: &str = "local";

/// One line of the audit log.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditEntry {
    /// When, Unix seconds.
    pub at: u64,
    /// Who. `None` is the local administrator, on the server itself.
    pub actor: Option<PublicKey>,
    /// What, such as `acl_add` or `note_delete`.
    pub action: String,
    /// What it was done to. Never holds keys or content.
    pub detail: String,
}

/// A note ready to be stored. `blobs` holds the body first, then the
/// attachments, each with the size of the encrypted blob.
pub(crate) struct NewNote<'a> {
    pub id: &'a str,
    pub box_id: i64,
    pub author: &'a PublicKey,
    pub blobs: &'a [(BlobRef, u64)],
    pub tags: &'a [String],
    pub reply_to: Option<&'a str>,
    pub created_at: u64,
    pub bidi: bool,
}

pub(crate) struct Tx<'a> {
    tx: Transaction<'a>,
    master: &'a MasterKey,
}

fn int(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn uint(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    Ok(u64::try_from(row.get::<_, i64>(column)?).unwrap_or(0))
}

fn pubkey(hex: &str) -> Result<PublicKey> {
    PublicKey::from_hex(hex).map_err(Error::internal)
}

fn blob_hash(hex: &str) -> Result<BlobHash> {
    BlobHash::from_hex(hex).map_err(Error::internal)
}

fn wrap_context(note: &str, position: usize, hash: &str) -> String {
    format!("note-key:{note}:{position}:{hash}")
}

impl<'a> Tx<'a> {
    pub(super) fn new(tx: Transaction<'a>, master: &'a MasterKey) -> Self {
        Self { tx, master }
    }

    pub(super) fn commit(self) -> Result<()> {
        Ok(self.tx.commit()?)
    }

    pub fn box_id(&self, name: &str) -> Result<Option<i64>> {
        Ok(self
            .tx
            .query_row("SELECT id FROM boxes WHERE name = ?1", params![name], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn insert_box(&self, name: &str, now: u64) -> Result<i64> {
        self.tx.execute(
            "INSERT INTO boxes (name, created_at) VALUES (?1, ?2)",
            params![name, int(now)],
        )?;
        Ok(self.tx.last_insert_rowid())
    }

    /// The boxes in which `who` has a role, by name.
    pub fn boxes_of(&self, who: &PublicKey) -> Result<Vec<BoxInfo>> {
        let mut statement = self.tx.prepare(
            "SELECT b.name, b.created_at, a.role,
                    (SELECT COUNT(*) FROM notes n WHERE n.box_id = b.id)
             FROM acl a JOIN boxes b ON b.id = a.box_id
             WHERE a.pubkey = ?1 ORDER BY b.name",
        )?;
        let mut rows = statement.query(params![who.to_hex()])?;
        let mut boxes: Vec<BoxInfo> = Vec::new();
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let role = Role::parse(&row.get::<_, String>(2)?);
            if boxes.last().is_none_or(|b| b.name != name) {
                boxes.push(BoxInfo {
                    name,
                    created_at: uint(row, 1)?,
                    roles: Roles::new(),
                    notes: None,
                });
            }
            if let (Some(last), Some(role)) = (boxes.last_mut(), role) {
                last.roles.insert(role);
                if matches!(role, Role::Owner | Role::Reader) {
                    last.notes = Some(uint(row, 3)?);
                }
            }
        }
        Ok(boxes)
    }

    pub fn has_any_role(&self, who: &PublicKey) -> Result<bool> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM acl WHERE pubkey = ?1)",
            params![who.to_hex()],
            |r| r.get(0),
        )?)
    }

    pub fn roles(&self, box_id: i64, who: &PublicKey) -> Result<Roles> {
        let mut statement = self
            .tx
            .prepare("SELECT role FROM acl WHERE box_id = ?1 AND pubkey = ?2")?;
        let roles = statement
            .query_map(params![box_id, who.to_hex()], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(roles.iter().filter_map(|r| Role::parse(r)).collect())
    }

    pub fn acl(&self, box_id: i64) -> Result<Acl> {
        let mut statement = self
            .tx
            .prepare("SELECT role, pubkey FROM acl WHERE box_id = ?1 ORDER BY pubkey")?;
        let mut rows = statement.query(params![box_id])?;
        let mut acl = Acl::default();
        while let Some(row) = rows.next()? {
            let key = pubkey(&row.get::<_, String>(1)?)?;
            match Role::parse(&row.get::<_, String>(0)?) {
                Some(Role::Owner) => acl.owners.push(key),
                Some(Role::Poster) => acl.posters.push(key),
                Some(Role::Reader) => acl.readers.push(key),
                None => return Err(Error::internal("unknown role")),
            }
        }
        Ok(acl)
    }

    /// True if the entry was not there yet.
    pub fn acl_add(&self, box_id: i64, who: &PublicKey, role: Role) -> Result<bool> {
        Ok(self.tx.execute(
            "INSERT OR IGNORE INTO acl (box_id, pubkey, role) VALUES (?1, ?2, ?3)",
            params![box_id, who.to_hex(), role.as_str()],
        )? > 0)
    }

    /// True if the entry was there.
    pub fn acl_remove(&self, box_id: i64, who: &PublicKey, role: Role) -> Result<bool> {
        Ok(self.tx.execute(
            "DELETE FROM acl WHERE box_id = ?1 AND pubkey = ?2 AND role = ?3",
            params![box_id, who.to_hex(), role.as_str()],
        )? > 0)
    }

    pub fn tags(&self, box_id: i64) -> Result<Vec<TagInfo>> {
        let mut statement = self.tx.prepare(
            "SELECT name, description, described_by, owner_tag, locked FROM tags
             WHERE box_id = ?1 ORDER BY name",
        )?;
        let mut rows = statement.query(params![box_id])?;
        let mut tags = Vec::new();
        while let Some(row) = rows.next()? {
            let described_by: Option<String> = row.get(2)?;
            tags.push(TagInfo {
                name: row.get(0)?,
                description: row.get(1)?,
                described_by: described_by.as_deref().map(pubkey).transpose()?,
                owner: row.get(3)?,
                locked: row.get(4)?,
            });
        }
        Ok(tags)
    }

    /// Whether the tag is locked, or `None` if there is no such tag.
    pub fn tag_locked(&self, box_id: i64, name: &str) -> Result<Option<bool>> {
        Ok(self
            .tx
            .query_row(
                "SELECT locked FROM tags WHERE box_id = ?1 AND name = ?2",
                params![box_id, name],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn tag_count(&self, box_id: i64) -> Result<usize> {
        let count: i64 = self.tx.query_row(
            "SELECT COUNT(*) FROM tags WHERE box_id = ?1",
            params![box_id],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    pub fn insert_tag(&self, box_id: i64, name: &str, owner_tag: bool) -> Result<()> {
        self.tx.execute(
            "INSERT INTO tags (box_id, name, owner_tag) VALUES (?1, ?2, ?3)",
            params![box_id, name, owner_tag],
        )?;
        Ok(())
    }

    pub fn set_description(
        &self,
        box_id: i64,
        name: &str,
        description: &str,
        by: &PublicKey,
        lock: bool,
    ) -> Result<()> {
        self.tx.execute(
            "UPDATE tags SET description = ?3, described_by = ?4, locked = ?5
             WHERE box_id = ?1 AND name = ?2",
            params![box_id, name, description, by.to_hex(), lock],
        )?;
        Ok(())
    }

    /// Number of notes and their encrypted bytes, in the whole box or for one
    /// author.
    pub fn usage(&self, box_id: i64, author: Option<&PublicKey>) -> Result<(u64, u64)> {
        Ok(self.tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size + (SELECT COALESCE(SUM(size), 0)
                 FROM attachments WHERE note_id = notes.id)), 0)
             FROM notes WHERE box_id = ?1 AND (?2 IS NULL OR author = ?2)",
            params![box_id, author.map(PublicKey::to_hex)],
            |r| Ok((uint(r, 0)?, uint(r, 1)?)),
        )?)
    }

    pub fn has_blob(&self, box_id: i64, hash: &BlobHash) -> Result<bool> {
        Ok(self.tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM notes WHERE box_id = ?1 AND blob_sha256 = ?2)
                 OR EXISTS (SELECT 1 FROM attachments a JOIN notes n ON n.id = a.note_id
                     WHERE n.box_id = ?1 AND a.blob_sha256 = ?2)",
            params![box_id, hash.to_hex()],
            |r| r.get(0),
        )?)
    }

    pub fn has_note(&self, box_id: i64, id: &str) -> Result<bool> {
        Ok(self.note_author(box_id, id)?.is_some())
    }

    pub fn note_author(&self, box_id: i64, id: &str) -> Result<Option<PublicKey>> {
        let author: Option<String> = self
            .tx
            .query_row(
                "SELECT author FROM notes WHERE box_id = ?1 AND id = ?2",
                params![box_id, id],
                |r| r.get(0),
            )
            .optional()?;
        author.as_deref().map(pubkey).transpose()
    }

    fn wrap_key(&self, key: &NoteKey, context: &str) -> Result<Vec<u8>> {
        let (nonce, sealed) =
            crypto::seal(self.master.as_bytes(), key.as_bytes(), context.as_bytes())
                .map_err(Error::internal)?;
        Ok([&nonce[..], &sealed].concat())
    }

    fn unwrap_key(&self, wrapped: &[u8], context: &str) -> Result<NoteKey> {
        let (nonce, sealed) = wrapped
            .split_at_checked(NONCE_LEN)
            .ok_or_else(|| Error::internal("damaged note key"))?;
        let plain = zeroize::Zeroizing::new(
            crypto::open(self.master.as_bytes(), nonce, sealed, context.as_bytes())
                .map_err(Error::internal)?,
        );
        let bytes: [u8; KEY_LEN] = plain[..]
            .try_into()
            .map_err(|_| Error::internal("damaged note key"))?;
        Ok(NoteKey::from_bytes(bytes))
    }

    pub fn insert_note(&self, note: &NewNote<'_>) -> Result<()> {
        let seq: i64 = self.tx.query_row(
            "UPDATE boxes SET next_seq = next_seq + 1 WHERE id = ?1 RETURNING next_seq - 1",
            params![note.box_id],
            |r| r.get(0),
        )?;
        for (position, (blob, size)) in note.blobs.iter().enumerate() {
            let hash = blob.sha256.to_hex();
            let wrapped = self.wrap_key(&blob.key, &wrap_context(note.id, position, &hash))?;
            if position == 0 {
                self.tx.execute(
                    "INSERT INTO notes (id, box_id, seq, author, blob_sha256, size, wrapped_key,
                         reply_to, created_at, bidi)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        note.id,
                        note.box_id,
                        seq,
                        note.author.to_hex(),
                        hash,
                        int(*size),
                        wrapped,
                        note.reply_to,
                        int(note.created_at),
                        note.bidi
                    ],
                )?;
            } else {
                self.tx.execute(
                    "INSERT INTO attachments (note_id, position, blob_sha256, size, wrapped_key)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![note.id, position as i64, hash, int(*size), wrapped],
                )?;
            }
        }
        for tag in note.tags {
            self.tx.execute(
                "INSERT INTO note_tags (note_id, tag) VALUES (?1, ?2)",
                params![note.id, tag],
            )?;
        }
        Ok(())
    }

    fn note_tags(&self, note: &str) -> Result<Vec<String>> {
        let mut statement = self
            .tx
            .prepare_cached("SELECT tag FROM note_tags WHERE note_id = ?1 ORDER BY tag")?;
        let tags = statement
            .query_map(params![note], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tags)
    }

    /// Hashes and wrapped keys of a note's attachments, in order.
    fn attachments(&self, note: &str) -> Result<Vec<(usize, String, Vec<u8>)>> {
        let mut statement = self.tx.prepare(
            "SELECT position, blob_sha256, wrapped_key FROM attachments
             WHERE note_id = ?1 ORDER BY position",
        )?;
        let rows = statement
            .query_map(params![note], |r| {
                Ok((uint(r, 0)? as usize, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// The note with its keys unwrapped.
    pub fn note(&self, box_id: i64, box_name: &str, id: &str) -> Result<Option<Note>> {
        let row = self
            .tx
            .query_row(
                "SELECT author, blob_sha256, wrapped_key, reply_to, created_at, bidi
                 FROM notes WHERE box_id = ?1 AND id = ?2",
                params![box_id, id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        uint(r, 4)?,
                        r.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((author, hash, wrapped, reply_to, created_at, bidi_warning)) = row else {
            return Ok(None);
        };
        let blob = |position, hash: &str, wrapped: &[u8]| -> Result<BlobRef> {
            Ok(BlobRef {
                sha256: blob_hash(hash)?,
                key: self.unwrap_key(wrapped, &wrap_context(id, position, hash))?,
            })
        };
        Ok(Some(Note {
            box_name: box_name.to_owned(),
            id: id.to_owned(),
            author: pubkey(&author)?,
            tags: self.note_tags(id)?,
            reply_to,
            created_at,
            bidi_warning,
            blob: blob(0, &hash, &wrapped)?,
            attachments: self
                .attachments(id)?
                .iter()
                .map(|(position, hash, wrapped)| blob(*position, hash, wrapped))
                .collect::<Result<_>>()?,
        }))
    }

    /// Up to `limit` notes after sequence number `after`, with their numbers.
    pub fn list_notes(
        &self,
        box_id: i64,
        tag: Option<&str>,
        since: Option<u64>,
        after: Option<u64>,
        limit: usize,
    ) -> Result<Vec<(u64, NoteSummary)>> {
        let mut statement = self.tx.prepare(
            "SELECT seq, id, author, blob_sha256, reply_to, created_at, bidi,
                 size + (SELECT COALESCE(SUM(size), 0) FROM attachments WHERE note_id = notes.id)
             FROM notes
             WHERE box_id = ?1 AND seq > ?2 AND created_at >= ?3
                 AND (?4 IS NULL OR EXISTS
                     (SELECT 1 FROM note_tags WHERE note_id = notes.id AND tag = ?4))
             ORDER BY seq LIMIT ?5",
        )?;
        let mut rows = statement.query(params![
            box_id,
            int(after.unwrap_or(0)),
            int(since.unwrap_or(0)),
            tag,
            int(limit as u64)
        ])?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(1)?;
            let summary = NoteSummary {
                author: pubkey(&row.get::<_, String>(2)?)?,
                sha256: blob_hash(&row.get::<_, String>(3)?)?,
                reply_to: row.get(4)?,
                created_at: uint(row, 5)?,
                bidi_warning: row.get(6)?,
                size: uint(row, 7)?,
                tags: self.note_tags(&id)?,
                id,
            };
            notes.push((uint(row, 0)?, summary));
        }
        Ok(notes)
    }

    /// Removes a note and its keys, returning the hashes of its blobs.
    pub fn delete_note(&self, id: &str) -> Result<Vec<BlobHash>> {
        let body: String = self.tx.query_row(
            "SELECT blob_sha256 FROM notes WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?;
        let mut blobs = vec![blob_hash(&body)?];
        for (_, hash, _) in self.attachments(id)? {
            blobs.push(blob_hash(&hash)?);
        }
        self.tx
            .execute("DELETE FROM notes WHERE id = ?1", params![id])?;
        Ok(blobs)
    }

    /// Records a request until `expires`. False if it is already recorded.
    pub fn remember_request(&self, id: &str, expires: u64, now: u64) -> Result<bool> {
        self.tx
            .execute("DELETE FROM requests WHERE expires < ?1", params![int(now)])?;
        Ok(self.tx.execute(
            "INSERT OR IGNORE INTO requests (id, expires) VALUES (?1, ?2)",
            params![id, int(expires)],
        )? > 0)
    }

    pub fn audit(
        &self,
        at: u64,
        actor: &PublicKey,
        action: &str,
        box_name: &str,
        detail: &str,
    ) -> Result<()> {
        self.audit_as(at, &actor.to_hex(), action, box_name, detail)
    }

    /// Like [`Self::audit`], for a change made on the server itself.
    pub fn audit_local(&self, at: u64, action: &str, box_name: &str, detail: &str) -> Result<()> {
        self.audit_as(at, LOCAL_ACTOR, action, box_name, detail)
    }

    fn audit_as(
        &self,
        at: u64,
        actor: &str,
        action: &str,
        box_name: &str,
        detail: &str,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO audit (at, actor, action, box_name, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![int(at), actor, action, box_name, detail],
        )?;
        Ok(())
    }

    pub fn audit_log(&self, box_name: &str) -> Result<Vec<AuditEntry>> {
        let mut statement = self.tx.prepare(
            "SELECT at, actor, action, detail FROM audit WHERE box_name = ?1 ORDER BY id",
        )?;
        let mut rows = statement.query(params![box_name])?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            entries.push(AuditEntry {
                at: uint(row, 0)?,
                actor: match row.get::<_, String>(1)?.as_str() {
                    LOCAL_ACTOR => None,
                    hex => Some(pubkey(hex)?),
                },
                action: row.get(2)?,
                detail: row.get(3)?,
            });
        }
        Ok(entries)
    }
}
