//! SQLite storage. All SQL is here, and all of it is parameterised.
//!
//! Note keys are stored encrypted with the master key, each bound to its note,
//! position and blob, so rows cannot be swapped.

mod master_key;
mod queries;

use std::fs::OpenOptions;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

pub use master_key::{MasterKey, MasterKeyError};
pub use queries::AuditEntry;
pub(crate) use queries::{NewNote, Tx};

use crate::crypto;
use crate::error::{Error, Result};

const SCHEMA_VERSION: i64 = 1;
const KEY_CHECK: &[u8] = b"soapstone";

/// Changes already made, by the id of the signed event that asked. Created on
/// every open, so databases made before it get it too.
const REQUESTS: &str = "
CREATE TABLE IF NOT EXISTS requests (
    id TEXT PRIMARY KEY,
    expires INTEGER NOT NULL
);
";

const SCHEMA: &str = "
CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value BLOB NOT NULL
);
CREATE TABLE boxes (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    next_seq INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE acl (
    box_id INTEGER NOT NULL REFERENCES boxes(id) ON DELETE CASCADE,
    pubkey TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('owner', 'poster', 'reader')),
    PRIMARY KEY (box_id, pubkey, role)
);
CREATE INDEX acl_pubkey ON acl(pubkey);
CREATE TABLE tags (
    box_id INTEGER NOT NULL REFERENCES boxes(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    description TEXT,
    described_by TEXT,
    owner_tag INTEGER NOT NULL,
    locked INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (box_id, name)
);
CREATE TABLE notes (
    id TEXT PRIMARY KEY,
    box_id INTEGER NOT NULL REFERENCES boxes(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    author TEXT NOT NULL,
    blob_sha256 TEXT NOT NULL,
    size INTEGER NOT NULL,
    wrapped_key BLOB NOT NULL,
    reply_to TEXT REFERENCES notes(id) ON DELETE SET NULL,
    created_at INTEGER NOT NULL,
    bidi INTEGER NOT NULL,
    UNIQUE (box_id, seq),
    UNIQUE (box_id, blob_sha256)
);
CREATE INDEX notes_author ON notes(box_id, author);
CREATE INDEX notes_reply_to ON notes(reply_to);
CREATE TABLE note_tags (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    tag TEXT NOT NULL,
    PRIMARY KEY (note_id, tag)
);
CREATE TABLE attachments (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    blob_sha256 TEXT NOT NULL,
    size INTEGER NOT NULL,
    wrapped_key BLOB NOT NULL,
    PRIMARY KEY (note_id, position)
);
CREATE TABLE audit (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    box_name TEXT NOT NULL,
    detail TEXT NOT NULL
);
CREATE INDEX audit_box ON audit(box_name);
";

/// The database and the master key.
pub struct Store {
    conn: Connection,
    master: MasterKey,
}

impl Store {
    /// Opens the database, creating it with mode 0600 if absent. Fails if it
    /// was made with another master key.
    pub fn open(path: &Path, master: MasterKey) -> Result<Self> {
        let mut options = OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path).map_err(Error::internal)?;
        Self::init(Connection::open(path)?, master)
    }

    /// A database that lives only as long as the value, for tests.
    pub fn open_in_memory(master: MasterKey) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, master)
    }

    fn init(mut conn: Connection, master: MasterKey) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // secure_delete overwrites removed keys instead of leaving them in free
        // pages.
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? {
            0 => {
                tx.execute_batch(SCHEMA)?;
                let (nonce, sealed) = crypto::seal(master.as_bytes(), KEY_CHECK, b"key-check")
                    .map_err(Error::internal)?;
                tx.execute(
                    "INSERT INTO meta (key, value) VALUES ('key_check', ?1)",
                    params![[&nonce[..], &sealed].concat()],
                )?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            SCHEMA_VERSION => {}
            _ => return Err(Error::internal("unknown database version")),
        }
        tx.execute_batch(REQUESTS)?;
        let check: Option<Vec<u8>> = tx
            .query_row("SELECT value FROM meta WHERE key = 'key_check'", [], |r| {
                r.get(0)
            })
            .optional()?;
        let opens = check.is_some_and(|c| {
            c.split_at_checked(crypto::NONCE_LEN)
                .is_some_and(|(nonce, sealed)| {
                    crypto::open(master.as_bytes(), nonce, sealed, b"key-check")
                        .is_ok_and(|plain| plain == KEY_CHECK)
                })
        });
        if !opens {
            return Err(Error::internal(
                "the master key does not match this database",
            ));
        }
        tx.commit()?;
        Ok(Self { conn, master })
    }

    /// Runs `f` in one transaction, committed only if it succeeds.
    pub(crate) fn transaction<T>(&mut self, f: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let view = Tx::new(tx, &self.master);
        let value = f(&view)?;
        view.commit()?;
        Ok(value)
    }
}
