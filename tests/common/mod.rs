#![allow(dead_code)]

use std::sync::Arc;

use nostr::{Keys, PublicKey};
use soapstone::Service;
use soapstone::blob::{BlobFetcher, MemoryBlobs};
use soapstone::config::Limits;
use soapstone::crypto::{NoteKey, encrypt};
use soapstone::model::*;
use soapstone::service::ManualClock;
use soapstone::store::{MasterKey, Store};

pub const START: u64 = 1_700_000_000;
pub const BOX: &str = "project";

pub fn key() -> PublicKey {
    Keys::generate().public_key()
}

pub fn master() -> MasterKey {
    MasterKey::from_bytes([1; 32])
}

pub struct Fixture {
    pub service: Service,
    pub blobs: Arc<MemoryBlobs>,
    pub clock: Arc<ManualClock>,
    pub admin: PublicKey,
    pub owner: PublicKey,
    pub poster: PublicKey,
    pub reader: PublicKey,
    pub stranger: PublicKey,
}

/// Encrypts `text` and uploads it, as a client would.
pub fn upload(blobs: &MemoryBlobs, text: &[u8]) -> BlobRef {
    let key = NoteKey::generate().unwrap();
    let sha256 = blobs.insert(encrypt(&key, text).unwrap());
    BlobRef { sha256, key }
}

pub fn post(box_name: &str, blob: BlobRef) -> NotePost {
    NotePost {
        box_name: box_name.into(),
        blob,
        tags: vec![],
        reply_to: None,
        attachments: vec![],
    }
}

pub fn box_ref(name: &str) -> BoxRef {
    BoxRef {
        box_name: name.into(),
    }
}

pub fn note_ref(box_name: &str, id: &str) -> NoteRef {
    NoteRef {
        box_name: box_name.into(),
        id: id.into(),
    }
}

pub fn query(box_name: &str) -> NoteQuery {
    NoteQuery {
        box_name: box_name.into(),
        ..NoteQuery::default()
    }
}

pub fn describe(tag: &str, description: &str) -> TagDescribe {
    TagDescribe {
        box_name: BOX.into(),
        tag: tag.into(),
        description: description.into(),
    }
}

pub fn grant(box_name: &str, pubkey: PublicKey, role: Role) -> AclSet {
    AclSet {
        box_name: box_name.into(),
        add: vec![AclEntry { pubkey, role }],
        remove: vec![],
    }
}

pub fn revoke(box_name: &str, pubkey: PublicKey, role: Role) -> AclSet {
    AclSet {
        box_name: box_name.into(),
        add: vec![],
        remove: vec![AclEntry { pubkey, role }],
    }
}

impl Fixture {
    pub fn new() -> Self {
        Self::with_limits(Limits::default())
    }

    /// A service with one box, `project`, that has an owner, a poster and a
    /// reader. The admin has no role in it.
    pub fn with_limits(limits: Limits) -> Self {
        let blobs = Arc::new(MemoryBlobs::default());
        Self::with_fetcher(limits, blobs.clone(), blobs)
    }

    pub fn with_fetcher(
        limits: Limits,
        blobs: Arc<MemoryBlobs>,
        fetcher: Arc<dyn BlobFetcher>,
    ) -> Self {
        let clock = Arc::new(ManualClock::new(START));
        let (admin, owner, poster, reader) = (key(), key(), key(), key());
        let store = Store::open_in_memory(master()).unwrap();
        let service = Service::new(store, fetcher, clock.clone(), [admin], limits);
        service
            .box_create(
                &admin,
                BoxCreate {
                    name: BOX.into(),
                    owners: vec![owner],
                },
            )
            .unwrap();
        service
            .acl_set(&owner, grant(BOX, poster, Role::Poster))
            .unwrap();
        service
            .acl_set(&owner, grant(BOX, reader, Role::Reader))
            .unwrap();
        Self {
            service,
            blobs,
            clock,
            admin,
            owner,
            poster,
            reader,
            stranger: key(),
        }
    }

    pub fn upload(&self, text: &str) -> BlobRef {
        upload(&self.blobs, text.as_bytes())
    }

    /// Posts a note and returns its id.
    pub async fn note(&self, who: PublicKey, text: &str, tags: &[&str]) -> String {
        let mut request = post(BOX, self.upload(text));
        request.tags = tags.iter().map(|t| t.to_string()).collect();
        self.service.note_post(&who, request).await.unwrap().id
    }
}
