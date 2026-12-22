//! The tools, with their permission checks, rate limits and quotas.
//!
//! Every method takes the caller's authenticated public key. Authenticating it
//! is the job of the transport.
//!
//! | method         | admin | owner | poster          | reader |
//! |----------------|-------|-------|-----------------|--------|
//! | `box_list`     | own   | own   | own             | own    |
//! | `box_create`   | yes   |       |                 |        |
//! | `tag_list`     |       | yes   | yes             | yes    |
//! | `tag_describe` |       | yes   | unlocked tags   |        |
//! | `note_post`    |       | yes   | yes             |        |
//! | `note_list`    |       | yes   |                 | yes    |
//! | `note_get`     |       | yes   |                 | yes    |
//! | `note_delete`  |       | any   | their own notes |        |
//! | `acl_get`      |       | yes   |                 | yes    |
//! | `acl_set`      |       | yes   |                 |        |
//!
//! Being a server admin gives no rights inside a box. A caller without a role
//! in a box is told it does not exist.

mod ratelimit;

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use nostr::PublicKey;
use tokio::sync::Semaphore;

use self::ratelimit::{Bucket, RateLimiter};
use crate::blob::{BlobError, BlobFetcher, DEFAULT_TIMEOUT, HttpBlossom};
use crate::config::{Config, Limits};
use crate::crypto::{self, BLOB_OVERHEAD, BlobHash};
use crate::error::{Error, Result};
use crate::model::*;
use crate::store::{AuditEntry, MasterKey, NewNote, Store, Tx};
use crate::validate::{normalize_description, validate_body, validate_box_name, validate_tag_name};

/// How old a request that changes something may be, in seconds.
pub const MAX_CHANGE_AGE: u64 = 600;
/// How far ahead of the server a caller's clock may be, in seconds.
const MAX_CLOCK_AHEAD: u64 = 120;

/// Where the service gets the time.
pub trait Clock: Send + Sync {
    /// Unix time in seconds.
    fn now(&self) -> u64;
}

/// The system's clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }
}

/// A clock that only moves when told, for tests.
#[derive(Default)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    /// Starts at `now`.
    pub fn new(now: u64) -> Self {
        Self(AtomicU64::new(now))
    }

    /// Moves forward.
    pub fn advance(&self, seconds: u64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// What a tool asks of the caller's roles.
#[derive(Clone, Copy)]
enum Need {
    Member,
    Read,
    Write,
    Own,
}

impl Need {
    fn met(self, roles: &Roles) -> bool {
        let has = |role| roles.contains(&role);
        match self {
            Self::Member => !roles.is_empty(),
            Self::Read => has(Role::Owner) || has(Role::Reader),
            Self::Write => has(Role::Owner) || has(Role::Poster),
            Self::Own => has(Role::Owner),
        }
    }
}

/// The box, if the caller may do what is `need`ed in it.
fn access(tx: &Tx<'_>, box_name: &str, caller: &PublicKey, need: Need) -> Result<(i64, Roles)> {
    let missing = Error::NotFound("box");
    let Some(id) = tx.box_id(box_name)? else {
        return Err(missing);
    };
    let roles = tx.roles(id, caller)?;
    if roles.is_empty() {
        return Err(missing);
    }
    if !need.met(&roles) {
        return Err(Error::Forbidden("your role in this box does not allow it"));
    }
    Ok((id, roles))
}

/// A post whose shape has been checked, with its tags sorted and unique.
struct Draft {
    box_name: String,
    blobs: Vec<BlobRef>,
    tags: Vec<String>,
    reply_to: Option<String>,
}

/// The core of the server.
pub struct Service {
    store: Mutex<Store>,
    fetcher: Arc<dyn BlobFetcher>,
    clock: Arc<dyn Clock>,
    admins: HashSet<PublicKey>,
    limits: Limits,
    rates: Mutex<RateLimiter>,
    posting: Semaphore,
    blossom_servers: Vec<String>,
}

impl Service {
    /// Puts the parts together.
    pub fn new(
        store: Store,
        fetcher: Arc<dyn BlobFetcher>,
        clock: Arc<dyn Clock>,
        admins: impl IntoIterator<Item = PublicKey>,
        limits: Limits,
    ) -> Self {
        Self {
            store: Mutex::new(store),
            fetcher,
            clock,
            admins: admins.into_iter().collect(),
            posting: Semaphore::new(limits.max_concurrent_posts.max(1)),
            limits,
            rates: Mutex::default(),
            blossom_servers: Vec::new(),
        }
    }

    /// The Blossom servers to tell clients about: those the fetcher uses.
    #[must_use]
    pub fn with_blossom_servers(mut self, servers: Vec<String>) -> Self {
        self.blossom_servers = servers;
        self
    }

    /// Opens a service as configured, fetching over HTTP.
    /// `credentials` is systemd's `$CREDENTIALS_DIRECTORY`, if there is one.
    pub fn open(config: &Config, credentials: Option<&Path>) -> Result<Self> {
        let path = config.master_key_path(credentials).ok_or_else(|| {
            Error::internal(std::io::Error::other(
                "no master key: set master_key_file or pass the systemd credential master.key",
            ))
        })?;
        let master = MasterKey::load_with(&path, credentials).map_err(Error::internal)?;
        let store = Store::open(&config.database, master)?;
        let fetcher = HttpBlossom::new(&config.blossom_servers, DEFAULT_TIMEOUT)?;
        Ok(Self::new(
            store,
            Arc::new(fetcher),
            Arc::new(SystemClock),
            config.admins.iter().copied(),
            config.limits.clone(),
        )
        .with_blossom_servers(config.blossom_servers.clone()))
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn transaction<T>(&self, f: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        self.store().transaction(f)
    }

    fn acquire(&self, bucket: Bucket, max: usize) -> Result<()> {
        let now = self.clock.now();
        let mut rates = self.rates.lock().unwrap_or_else(PoisonError::into_inner);
        if rates.acquire(bucket, now, max) {
            Ok(())
        } else {
            Err(Error::RateLimited)
        }
    }

    /// Whether the server knows this key: an admin, or someone with a role in
    /// a box. A transport uses this to decide whether a key may act as itself.
    pub fn is_known(&self, who: &PublicKey) -> Result<bool> {
        Ok(self.admins.contains(who) || self.transaction(|tx| tx.has_any_role(who))?)
    }

    /// Lets a request that changes something through only once, and only
    /// while it is fresh: a signed message can be kept and sent again by
    /// anyone who saw it pass. `id` and `created_at` are those of the event
    /// the caller signed. The record is kept in the database, so it outlives
    /// a restart.
    pub fn accept_change(&self, caller: &PublicKey, id: &str, created_at: u64) -> Result<()> {
        // Strangers cannot change anything, so nothing is stored for them.
        if !self.is_known(caller)? {
            return Ok(());
        }
        let now = self.clock.now();
        if created_at.saturating_add(MAX_CHANGE_AGE) < now
            || created_at > now.saturating_add(MAX_CLOCK_AHEAD)
        {
            return Err(Error::Invalid(
                "the request is too old or from the future; check the clock",
            ));
        }
        let expires = created_at.saturating_add(MAX_CHANGE_AGE);
        self.transaction(|tx| {
            if tx.remember_request(id, expires, now)? {
                Ok(())
            } else {
                Err(Error::Conflict("this request was already made"))
            }
        })
    }

    /// Applies the request rate limit. Strangers are not tracked, so they
    /// cannot fill memory; every tool turns them away by itself.
    fn enter(&self, caller: &PublicKey) -> Result<()> {
        if self.is_known(caller)? {
            self.acquire(Bucket::Requests(*caller), self.limits.requests_per_minute)?;
        }
        Ok(())
    }

    /// `server_info`: what a client needs besides the address. For admins and
    /// anyone with a role.
    pub fn server_info(&self, caller: &PublicKey) -> Result<ServerInfo> {
        self.enter(caller)?;
        if !self.is_known(caller)? {
            return Err(Error::Forbidden("you have no role on this server"));
        }
        Ok(ServerInfo {
            blossom_servers: self.blossom_servers.clone(),
        })
    }

    /// `box_list`: the boxes in which the caller has a role.
    pub fn box_list(&self, caller: &PublicKey) -> Result<Vec<BoxInfo>> {
        self.enter(caller)?;
        self.transaction(|tx| tx.boxes_of(caller))
    }

    /// `box_create`: a new box, for server admins.
    pub fn box_create(&self, caller: &PublicKey, request: BoxCreate) -> Result<BoxInfo> {
        self.enter(caller)?;
        if !self.admins.contains(caller) {
            return Err(Error::Forbidden("only server admins create boxes"));
        }
        validate_box_name(&request.name)?;
        let mut owners: HashSet<PublicKey> = request.owners.into_iter().collect();
        if owners.is_empty() {
            owners.insert(*caller);
        }
        if owners.len() > self.limits.max_acl_entries {
            return Err(Error::Quota("too many owners"));
        }
        let now = self.clock.now();
        self.transaction(|tx| {
            if tx.box_id(&request.name)?.is_some() {
                return Err(Error::Conflict("a box with this name exists"));
            }
            let id = tx.insert_box(&request.name, now)?;
            tx.audit(now, caller, "box_create", &request.name, "")?;
            for owner in &owners {
                tx.acl_add(id, owner, Role::Owner)?;
                let detail = format!("owner {}", owner.to_hex());
                tx.audit(now, caller, "acl_add", &request.name, &detail)?;
            }
            let roles = tx.roles(id, caller)?;
            // A new box is empty.
            let reads = roles.contains(&Role::Owner) || roles.contains(&Role::Reader);
            Ok(BoxInfo {
                name: request.name.clone(),
                notes: reads.then_some(0),
                roles,
                created_at: now,
            })
        })
    }

    /// Creates a box from the server's own shell, to bootstrap the first
    /// owner. Not a tool: whoever can call it can already read the database.
    pub fn bootstrap_box(&self, name: &str, owners: &[PublicKey]) -> Result<()> {
        validate_box_name(name)?;
        let owners: HashSet<PublicKey> = owners.iter().copied().collect();
        if owners.is_empty() {
            return Err(Error::Invalid("a box needs at least one owner"));
        }
        if owners.len() > self.limits.max_acl_entries {
            return Err(Error::Quota("too many owners"));
        }
        let now = self.clock.now();
        self.transaction(|tx| {
            if tx.box_id(name)?.is_some() {
                return Err(Error::Conflict("a box with this name exists"));
            }
            let id = tx.insert_box(name, now)?;
            tx.audit_local(now, "box_create", name, "")?;
            for owner in &owners {
                tx.acl_add(id, owner, Role::Owner)?;
                let detail = format!("owner {}", owner.to_hex());
                tx.audit_local(now, "acl_add", name, &detail)?;
            }
            Ok(())
        })
    }

    /// `tag_list`: the box's tags, for anyone with a role in it.
    pub fn tag_list(&self, caller: &PublicKey, request: BoxRef) -> Result<Vec<TagInfo>> {
        self.enter(caller)?;
        self.transaction(|tx| {
            let (id, _) = access(tx, &request.box_name, caller, Need::Member)?;
            tx.tags(id)
        })
    }

    /// `tag_describe`: sets a description, creating the tag if new. An owner's
    /// description locks it.
    pub fn tag_describe(&self, caller: &PublicKey, request: TagDescribe) -> Result<()> {
        self.enter(caller)?;
        let now = self.clock.now();
        self.transaction(|tx| {
            let TagDescribe { box_name, tag, .. } = &request;
            let (id, roles) = access(tx, box_name, caller, Need::Write)?;
            validate_tag_name(tag)?;
            let description =
                normalize_description(&request.description, self.limits.max_description_chars)?;
            let owner = roles.contains(&Role::Owner);
            match tx.tag_locked(id, tag)? {
                Some(true) if !owner => {
                    return Err(Error::Forbidden("an owner locked this description"));
                }
                Some(_) => {}
                None => {
                    if tx.tag_count(id)? >= self.limits.max_tags_per_box {
                        return Err(Error::Quota("the box has too many tags"));
                    }
                    tx.insert_tag(id, tag, owner)?;
                }
            }
            tx.set_description(id, tag, &description, caller, owner)?;
            tx.audit(
                now,
                caller,
                "tag_describe",
                box_name,
                &format!("{tag}: {description}"),
            )
        })
    }

    fn draft(&self, request: NotePost) -> Result<Draft> {
        let tags: BTreeSet<String> = request.tags.into_iter().collect();
        for tag in &tags {
            validate_tag_name(tag)?;
        }
        if tags.len() > self.limits.max_tags_per_note {
            return Err(Error::Invalid("too many tags"));
        }
        if request.attachments.len() > self.limits.max_attachments {
            return Err(Error::Invalid("too many attachments"));
        }
        let mut blobs = vec![request.blob];
        blobs.extend(request.attachments);
        let distinct: HashSet<BlobHash> = blobs.iter().map(|b| b.sha256).collect();
        if distinct.len() != blobs.len() {
            return Err(Error::Invalid("the same blob is listed twice"));
        }
        Ok(Draft {
            box_name: request.box_name,
            blobs,
            tags: tags.into_iter().collect(),
            reply_to: request.reply_to,
        })
    }

    /// Everything about a post that the database decides. `bytes` is the size
    /// it would add, zero before the blobs are known. Returns the box, whether
    /// the caller owns it, and the tags that do not exist yet.
    fn check_post<'d>(
        &self,
        tx: &Tx<'_>,
        caller: &PublicKey,
        draft: &'d Draft,
        bytes: u64,
    ) -> Result<(i64, bool, Vec<&'d String>)> {
        let limits = &self.limits;
        let (id, roles) = access(tx, &draft.box_name, caller, Need::Write)?;
        if let Some(parent) = &draft.reply_to
            && !tx.has_note(id, parent)?
        {
            return Err(Error::Invalid("reply_to is not a note in this box"));
        }
        for blob in &draft.blobs {
            if tx.has_blob(id, &blob.sha256)? {
                return Err(Error::Conflict("this blob is already posted in the box"));
            }
        }
        let (notes, used) = tx.usage(id, None)?;
        if notes >= limits.max_notes_per_box || used + bytes > limits.max_bytes_per_box {
            return Err(Error::Quota("the box is full"));
        }
        let (notes, used) = tx.usage(id, Some(caller))?;
        if notes >= limits.max_notes_per_poster || used + bytes > limits.max_bytes_per_poster {
            return Err(Error::Quota("your share of the box is full"));
        }
        let mut new_tags = Vec::new();
        for tag in &draft.tags {
            if tx.tag_locked(id, tag)?.is_none() {
                new_tags.push(tag);
            }
        }
        if !new_tags.is_empty() && tx.tag_count(id)? + new_tags.len() > limits.max_tags_per_box {
            return Err(Error::Quota("the box has too many tags"));
        }
        Ok((id, roles.contains(&Role::Owner), new_tags))
    }

    /// Fetches, decrypts and validates one blob. Returns its encrypted size and
    /// whether the text has bidirectional controls.
    async fn inspect(&self, blob: &BlobRef) -> Result<(u64, bool)> {
        let max = self.limits.max_note_bytes.saturating_add(BLOB_OVERHEAD);
        let data = self.fetcher.fetch(&blob.sha256, max).await?;
        // The fetcher is not trusted to have checked either.
        if data.len() > max {
            return Err(BlobError::TooLarge.into());
        }
        if BlobHash::of(&data) != blob.sha256 {
            return Err(BlobError::HashMismatch.into());
        }
        let plain = crypto::decrypt(&blob.key, &data).map_err(|_| Error::Undecryptable)?;
        let body = validate_body(&plain, &self.limits.body_rules())?;
        Ok((data.len() as u64, body.has_bidi))
    }

    /// `note_post`: checks the uploaded blobs and indexes the note.
    pub async fn note_post(&self, caller: &PublicKey, request: NotePost) -> Result<Posted> {
        self.enter(caller)?;
        // Membership first, so strangers learn nothing from other errors.
        self.transaction(|tx| access(tx, &request.box_name, caller, Need::Write))?;
        let draft = self.draft(request)?;
        self.transaction(|tx| self.check_post(tx, caller, &draft, 0).map(drop))?;
        self.acquire(
            Bucket::PostAttempts(*caller),
            self.limits.posts_per_hour_per_poster,
        )?;

        let _permit = self.posting.acquire().await.map_err(Error::internal)?;
        let mut blobs = Vec::with_capacity(draft.blobs.len());
        let mut bidi = false;
        for blob in &draft.blobs {
            let (size, has_bidi) = self.inspect(blob).await?;
            bidi |= has_bidi;
            blobs.push((blob.clone(), size));
        }

        let mut random = [0u8; 16];
        crypto::random_bytes(&mut random).map_err(Error::internal)?;
        let note_id = hex::encode(random);
        let now = self.clock.now();
        let bytes = blobs.iter().map(|(_, size)| size).sum();
        self.transaction(|tx| {
            // Checked again: roles and quotas may have changed meanwhile.
            let (id, owner, new_tags) = self.check_post(tx, caller, &draft, bytes)?;
            self.acquire(Bucket::BoxPosts(id), self.limits.posts_per_hour_per_box)?;
            for tag in new_tags {
                tx.insert_tag(id, tag, owner)?;
            }
            tx.insert_note(&NewNote {
                id: &note_id,
                box_id: id,
                author: caller,
                blobs: &blobs,
                tags: &draft.tags,
                reply_to: draft.reply_to.as_deref(),
                created_at: now,
                bidi,
            })?;
            tx.audit(now, caller, "note_post", &draft.box_name, &note_id)
        })?;
        Ok(Posted {
            id: note_id,
            created_at: now,
            bidi_warning: bidi,
        })
    }

    /// `note_list`: a page of notes, oldest first.
    pub fn note_list(&self, caller: &PublicKey, query: NoteQuery) -> Result<NotePage> {
        self.enter(caller)?;
        let max = self.limits.max_page_size.max(1);
        let limit = query.limit.unwrap_or(max).clamp(1, max);
        self.transaction(|tx| {
            let (id, _) = access(tx, &query.box_name, caller, Need::Read)?;
            if let Some(tag) = &query.tag {
                validate_tag_name(tag)?;
            }
            // One extra row tells whether there is a next page.
            let mut rows = tx.list_notes(
                id,
                query.tag.as_deref(),
                query.since,
                query.after,
                limit.saturating_add(1),
            )?;
            let more = rows.len() > limit;
            rows.truncate(limit);
            let next = rows.last().map(|(seq, _)| *seq).filter(|_| more);
            Ok(NotePage {
                notes: rows.into_iter().map(|(_, note)| note).collect(),
                next,
            })
        })
    }

    /// `note_get`: one note with the keys to read it.
    pub fn note_get(&self, caller: &PublicKey, request: NoteRef) -> Result<Note> {
        self.enter(caller)?;
        self.transaction(|tx| {
            let (id, _) = access(tx, &request.box_name, caller, Need::Read)?;
            tx.note(id, &request.box_name, &request.id)?
                .ok_or(Error::NotFound("note"))
        })
    }

    /// `note_delete`: removes a note and its keys. Owners delete any note,
    /// posters their own.
    pub fn note_delete(&self, caller: &PublicKey, request: NoteRef) -> Result<Deleted> {
        self.enter(caller)?;
        let now = self.clock.now();
        self.transaction(|tx| {
            let (id, roles) = access(tx, &request.box_name, caller, Need::Member)?;
            let owner = roles.contains(&Role::Owner);
            if !owner && !roles.contains(&Role::Poster) {
                return Err(Error::Forbidden("your role in this box does not allow it"));
            }
            let author = tx
                .note_author(id, &request.id)?
                .ok_or(Error::NotFound("note"))?;
            if !owner && author != *caller {
                return Err(Error::Forbidden("only the author or an owner can delete"));
            }
            let blobs = tx.delete_note(&request.id)?;
            tx.audit(now, caller, "note_delete", &request.box_name, &request.id)?;
            Ok(Deleted { blobs })
        })
    }

    /// `acl_get`: the box's lists, for owners and readers.
    pub fn acl_get(&self, caller: &PublicKey, request: BoxRef) -> Result<Acl> {
        self.enter(caller)?;
        self.transaction(|tx| {
            let (id, _) = access(tx, &request.box_name, caller, Need::Read)?;
            tx.acl(id)
        })
    }

    /// `acl_set`: changes the lists, for owners. All or nothing, and a box
    /// always keeps an owner.
    pub fn acl_set(&self, caller: &PublicKey, request: AclSet) -> Result<Acl> {
        self.enter(caller)?;
        let now = self.clock.now();
        self.transaction(|tx| {
            let (id, _) = access(tx, &request.box_name, caller, Need::Own)?;
            let max = self.limits.max_acl_entries;
            if request.add.len() > max || request.remove.len() > max {
                return Err(Error::Quota("too many role entries"));
            }
            let log = |action, entry: &AclEntry| {
                let detail = format!("{} {}", entry.role.as_str(), entry.pubkey.to_hex());
                tx.audit(now, caller, action, &request.box_name, &detail)
            };
            for entry in &request.remove {
                if tx.acl_remove(id, &entry.pubkey, entry.role)? {
                    log("acl_remove", entry)?;
                }
            }
            for entry in &request.add {
                if tx.acl_add(id, &entry.pubkey, entry.role)? {
                    log("acl_add", entry)?;
                }
            }
            let acl = tx.acl(id)?;
            if acl.owners.is_empty() {
                return Err(Error::Conflict("a box needs at least one owner"));
            }
            if acl.owners.len() + acl.posters.len() + acl.readers.len() > max {
                return Err(Error::Quota("too many role entries"));
            }
            Ok(acl)
        })
    }

    /// The audit log of a box. Not a tool: for local administration.
    pub fn audit_log(&self, box_name: &str) -> Result<Vec<AuditEntry>> {
        self.transaction(|tx| tx.audit_log(box_name))
    }
}
