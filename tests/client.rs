//! The client library against the real server, over an in-memory relay, with
//! a small Blossom server on localhost.

mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use contextvm_sdk::RelayPoolTrait;
use contextvm_sdk::relay::mock::MockRelayPool;
use contextvm_sdk::transport::server::NostrServerTransport;
use nostr::signer::{SignerBackend, SignerError};
use nostr::util::BoxedFuture;
use nostr::{Event, JsonUtil, Keys, NostrSigner, PublicKey, UnsignedEvent};
use rmcp::ServiceExt;
use soapstone::Service;
use soapstone::blob::HttpBlossom;
use soapstone::client::account::{Accounts, Credential, Identity, Kind};
use soapstone::client::config::{ClientConfig, Remote, Server};
use soapstone::client::connection::{Connection, Options};
use soapstone::client::secrets::{MemoryStore, SecretStore, Storage, Stores};
use soapstone::client::{blossom, notes};
use soapstone::config::Limits;
use soapstone::crypto::{BlobHash, NoteKey, encrypt};
use soapstone::model::{BlobRef, Role};
use soapstone::server::{Tools, transport_config};
use soapstone::service::SystemClock;
use soapstone::store::{MasterKey, Store};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use zeroize::Zeroizing;

const RELAY: &str = "wss://mock.relay";
const BOX: &str = "project";

type Blobs = Arc<Mutex<HashMap<String, (PublicKey, Vec<u8>)>>>;

/// The signer of a valid BUD-02 authorization for `action` on `hash`.
fn authorized(head: &str, action: &str, hash: &str) -> Option<PublicKey> {
    let value = head
        .lines()
        .find_map(|l| l.strip_prefix("authorization: Nostr "))?;
    let event = Event::from_json(STANDARD.decode(value.trim()).ok()?).ok()?;
    let has = |name: &str, value: &str| {
        event
            .tags
            .iter()
            .any(|t| t.as_slice().len() == 2 && t.as_slice() == [name, value])
    };
    (event.verify().is_ok() && event.kind.as_u16() == 24242 && has("t", action) && has("x", hash))
        .then_some(event.pubkey)
}

async fn handle(mut socket: TcpStream, blobs: Blobs) {
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    let (head, body) = loop {
        let n = socket.read(&mut buffer).await.unwrap_or(0);
        data.extend_from_slice(&buffer[..n]);
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..at]).into_owned();
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .map_or(0, |l| l.parse::<usize>().unwrap());
            if data.len() >= at + 4 + length {
                break (head, data[at + 4..].to_vec());
            }
        }
        if n == 0 {
            return;
        }
    };
    let mut line = head.lines().next().unwrap_or_default().split(' ');
    let (method, path) = (line.next().unwrap(), line.next().unwrap());
    let path = path.trim_start_matches('/').to_string();
    let (status, content) = {
        let mut blobs = blobs.lock().unwrap();
        match method {
            "PUT" => {
                let hash = BlobHash::of(&body).to_hex();
                match authorized(&head, "upload", &hash) {
                    Some(who) => {
                        blobs.insert(hash, (who, body));
                        ("200 OK", Vec::new())
                    }
                    None => ("401 Unauthorized", Vec::new()),
                }
            }
            "GET" => match blobs.get(&path) {
                Some((_, blob)) => ("200 OK", blob.clone()),
                None => ("404 Not Found", Vec::new()),
            },
            "DELETE" => {
                let who = authorized(&head, "delete", &path);
                if who.is_some() && blobs.get(&path).map(|(by, _)| *by) == who {
                    blobs.remove(&path);
                    ("200 OK", Vec::new())
                } else {
                    ("403 Forbidden", Vec::new())
                }
            }
            _ => ("405 Method Not Allowed", Vec::new()),
        }
    };
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        content.len()
    );
    let _ = socket
        .write_all(&[head.as_bytes(), &content].concat())
        .await;
    let _ = socket.shutdown().await;
}

struct World {
    relay: MockRelayPool,
    server: PublicKey,
    servers: Vec<String>,
    blobs: Blobs,
    owner: Keys,
}

impl World {
    /// A running server with the box `project` and its Blossom server.
    async fn new(limits: Limits) -> Self {
        let blobs: Blobs = Arc::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = blobs.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(handle(socket, served.clone()));
            }
        });
        let servers = vec![url];

        let owner = Keys::generate();
        let fetcher = HttpBlossom::new(&servers, Duration::from_secs(5)).unwrap();
        let service = Arc::new(Service::new(
            Store::open_in_memory(MasterKey::from_bytes([1; 32])).unwrap(),
            Arc::new(fetcher),
            Arc::new(SystemClock),
            [],
            limits,
        ));
        service.bootstrap_box(BOX, &[owner.public_key()]).unwrap();

        let relay = MockRelayPool::new();
        let pool = relay.linked_with_keys(relay.mock_keys());
        let server = pool.mock_public_key();
        let transport = NostrServerTransport::with_relay_pool(
            transport_config(service.clone(), vec![RELAY.into()], false),
            Arc::new(pool) as Arc<dyn RelayPoolTrait>,
        )
        .await
        .unwrap();
        let tools = Tools::new(service);
        tokio::spawn(async move { tools.serve(transport).await.unwrap().waiting().await });
        tokio::time::sleep(Duration::from_millis(50)).await;

        Self {
            relay,
            server,
            servers,
            blobs,
            owner,
        }
    }

    async fn connect(&self, identity: Identity, session: &Keys) -> Result<Connection, String> {
        let transport = match &identity {
            Identity::Local(keys) => keys.clone(),
            Identity::Remote { .. } => session.clone(),
        };
        let options = Options {
            server: Server {
                public_key: self.server,
                relays: vec![RELAY.into()],
            },
            identity,
            session: session.clone(),
            lifetime: 3600,
            timeout: Duration::from_secs(10),
        };
        let pool = self.relay.linked_with_keys(transport);
        Connection::open_with(options, Some(Arc::new(pool)))
            .await
            .map_err(|e| e.to_string())
    }

    async fn local(&self, keys: &Keys) -> Connection {
        self.connect(Identity::Local(keys.clone()), &Keys::generate())
            .await
            .expect("connect")
    }
}

async fn post(
    world: &World,
    connection: &Connection,
    signer: &Keys,
    body: &str,
    tags: &[&str],
) -> String {
    let tags: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
    let draft = notes::Draft {
        box_name: BOX,
        body,
        attachments: &[],
        tags: &tags,
        reply_to: None,
    };
    notes::post(connection, &world.servers, signer, draft)
        .await
        .expect("post")
        .id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn posts_reads_and_deletes() {
    let world = World::new(Limits::default()).await;
    let owner = world.local(&world.owner).await;
    let rules = notes::rules(1024);
    // Decomposed input is normalised before it is encrypted.
    let body = notes::prepare("# cafe\u{301}\n".as_bytes(), &rules).unwrap();
    let attachments = vec!["extra\n".to_string()];
    let draft = notes::Draft {
        box_name: BOX,
        body: &body,
        attachments: &attachments,
        tags: &["design".into()],
        reply_to: None,
    };
    let posted = notes::post(&owner, &world.servers, &world.owner, draft)
        .await
        .unwrap();
    assert_eq!(world.blobs.lock().unwrap().len(), 2);

    let note = owner.note_get(BOX, &posted.id).await.unwrap();
    assert_eq!(note.author, world.owner.public_key());
    assert_eq!(note.tags, ["design"]);
    let contents = notes::read(&note, &world.servers, &rules).await.unwrap();
    assert_eq!(contents.body, "# caf\u{e9}\n");
    assert_eq!(contents.attachments, attachments);

    // A reader's own limit applies, whatever the server accepted.
    assert!(
        notes::read(&note, &world.servers, &notes::rules(3))
            .await
            .is_err()
    );

    let deleted = owner.note_delete(BOX, &posted.id).await.unwrap();
    for hash in &deleted.blobs {
        assert!(
            blossom::delete(&world.servers, &world.owner, hash)
                .await
                .unwrap()
        );
    }
    assert!(world.blobs.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_post_leaves_no_blob() {
    let world = World::new(Limits {
        max_tags_per_note: 1,
        ..Limits::default()
    })
    .await;
    let owner = world.local(&world.owner).await;
    let draft = notes::Draft {
        box_name: BOX,
        body: "text",
        attachments: &[],
        tags: &["a".into(), "b".into()],
        reply_to: None,
    };
    let error = notes::post(&owner, &world.servers, &world.owner, draft)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("too many tags"), "{error}");
    assert!(world.blobs.lock().unwrap().is_empty());
}

#[test]
fn content_is_checked_before_sending() {
    let rules = notes::rules(16);
    for bad in [
        &b""[..],
        b" \n",
        b"<b>x</b>",
        b"\x1b[2J",
        b"\xff",
        b"seventeen bytes!!",
    ] {
        assert!(notes::prepare(bad, &rules).is_err(), "{bad:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lists_follow_pages_and_large_results() {
    let world = World::new(Limits {
        max_page_size: 3,
        posts_per_hour_per_poster: 1000,
        requests_per_minute: 1000,
        ..Limits::default()
    })
    .await;
    let owner = world.local(&world.owner).await;
    let mut ids = Vec::new();
    for n in 0..10 {
        let tags = if n % 2 == 0 { &["even"][..] } else { &[] };
        ids.push(post(&world, &owner, &world.owner, &format!("note {n}"), tags).await);
    }
    let listed = owner.note_list(BOX, None, None).await.unwrap();
    assert_eq!(listed.iter().map(|n| n.id.clone()).collect::<Vec<_>>(), ids);
    let even = owner.note_list(BOX, Some("even"), None).await.unwrap();
    assert_eq!(even.len(), 5);

    // One page too large for a single event.
    let world = World::new(Limits {
        posts_per_hour_per_poster: 1000,
        requests_per_minute: 1000,
        max_page_size: 200,
        ..Limits::default()
    })
    .await;
    let owner = world.local(&world.owner).await;
    let tags: Vec<String> = (0..10)
        .map(|n| format!("a-rather-long-tag-name-{n}"))
        .collect();
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    for n in 0..120 {
        post(&world, &owner, &world.owner, &format!("note {n}"), &tags).await;
    }
    assert_eq!(owner.note_list(BOX, None, None).await.unwrap().len(), 120);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tags_and_lists() {
    let world = World::new(Limits::default()).await;
    let owner = world.local(&world.owner).await;
    owner
        .tag_describe(BOX, "design", "Architecture")
        .await
        .unwrap();
    let tags = owner.tag_list(BOX).await.unwrap();
    assert_eq!(tags[0].description.as_deref(), Some("Architecture"));
    assert_eq!(tags[0].described_by, Some(world.owner.public_key()));
    assert!(tags[0].locked);

    let friend = Keys::generate().public_key();
    let acl = owner
        .acl_set(BOX, &[(friend, Role::Reader)], &[])
        .await
        .unwrap();
    assert_eq!(acl.readers, [friend]);
    assert_eq!(owner.acl_get(BOX).await.unwrap(), acl);
    assert_eq!(owner.box_list().await.unwrap()[0].name, BOX);

    let stranger = Keys::generate();
    let error = match world
        .connect(Identity::Local(stranger.clone()), &Keys::generate())
        .await
    {
        Ok(c) => c.box_list().await.unwrap_err().to_string(),
        Err(e) => e,
    };
    assert!(error.contains("does not accept this identity"), "{error}");
}

/// Keys that count what they are asked to sign, like a remote signer.
#[derive(Debug)]
struct Counting {
    keys: Keys,
    signed: Arc<AtomicUsize>,
}

impl NostrSigner for Counting {
    fn backend(&self) -> SignerBackend<'_> {
        SignerBackend::Keys
    }

    fn get_public_key(&self) -> BoxedFuture<'_, Result<PublicKey, SignerError>> {
        NostrSigner::get_public_key(&self.keys)
    }

    fn sign_event(&self, unsigned: UnsignedEvent) -> BoxedFuture<'_, Result<Event, SignerError>> {
        self.signed.fetch_add(1, Ordering::SeqCst);
        self.keys.sign_event(unsigned)
    }

    fn nip04_encrypt<'a>(
        &'a self,
        public_key: &'a PublicKey,
        content: &'a str,
    ) -> BoxedFuture<'a, Result<String, SignerError>> {
        self.keys.nip04_encrypt(public_key, content)
    }

    fn nip04_decrypt<'a>(
        &'a self,
        public_key: &'a PublicKey,
        content: &'a str,
    ) -> BoxedFuture<'a, Result<String, SignerError>> {
        self.keys.nip04_decrypt(public_key, content)
    }

    fn nip44_encrypt<'a>(
        &'a self,
        public_key: &'a PublicKey,
        content: &'a str,
    ) -> BoxedFuture<'a, Result<String, SignerError>> {
        self.keys.nip44_encrypt(public_key, content)
    }

    fn nip44_decrypt<'a>(
        &'a self,
        public_key: &'a PublicKey,
        payload: &'a str,
    ) -> BoxedFuture<'a, Result<String, SignerError>> {
        self.keys.nip44_decrypt(public_key, payload)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_signer_is_asked_once_per_session_key() {
    let world = World::new(Limits::default()).await;
    let signed = Arc::new(AtomicUsize::new(0));
    let identity = || Identity::Remote {
        user: world.owner.public_key(),
        signer: Arc::new(Counting {
            keys: world.owner.clone(),
            signed: signed.clone(),
        }),
    };
    let session = Keys::generate();
    // Three runs in quick succession, as a script would make them: identical
    // events would be dropped as replays.
    for _ in 0..3 {
        let connection = world.connect(identity(), &session).await.unwrap();
        assert_eq!(connection.box_list().await.unwrap().len(), 1);
        connection.close().await;
    }
    assert_eq!(signed.load(Ordering::SeqCst), 1);

    let connection = world.connect(identity(), &Keys::generate()).await.unwrap();
    connection.box_list().await.unwrap();
    assert_eq!(signed.load(Ordering::SeqCst), 2);
}

struct Broken;

impl SecretStore for Broken {
    fn get(&self, _: &str) -> soapstone::client::Result<Option<Zeroizing<String>>> {
        Err(soapstone::client::Error::new("no keyring here"))
    }
    fn set(&self, _: &str, _: &str) -> soapstone::client::Result<()> {
        Err(soapstone::client::Error::new("no keyring here"))
    }
    fn delete(&self, _: &str) -> soapstone::client::Result<()> {
        Err(soapstone::client::Error::new("no keyring here"))
    }
}

/// A store that stays visible to the test.
#[derive(Clone, Default)]
struct Shared(Arc<MemoryStore>);

impl SecretStore for Shared {
    fn get(&self, name: &str) -> soapstone::client::Result<Option<Zeroizing<String>>> {
        self.0.get(name)
    }
    fn set(&self, name: &str, secret: &str) -> soapstone::client::Result<()> {
        self.0.set(name, secret)
    }
    fn delete(&self, name: &str) -> soapstone::client::Result<()> {
        self.0.delete(name)
    }
}

fn accounts(dir: &std::path::Path, keyring: Box<dyn SecretStore>, file: Shared) -> Accounts {
    let stores = Stores {
        keyring,
        file: Box::new(file),
    };
    Accounts::with_stores(dir.join("accounts.yaml"), stores).unwrap()
}

#[test]
fn accounts_keep_secrets_out_of_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let ring = Shared::default();
    let keys = Keys::generate();
    let mut list = accounts(dir.path(), Box::new(ring.clone()), Shared::default());
    let (profile, warning) = list
        .add("work", Credential::Nsec(keys.clone()), None)
        .unwrap();
    assert_eq!(
        (profile.kind, profile.storage),
        (Kind::Nsec, Storage::Keyring)
    );
    assert!(warning.is_none());
    let text = std::fs::read_to_string(dir.path().join("accounts.yaml")).unwrap();
    assert!(!text.contains(&keys.secret_key().to_secret_hex()));
    assert!(matches!(list.identity("work").unwrap(), Identity::Local(k) if k == keys));

    let server = Keys::generate().public_key();
    let other = Keys::generate().public_key();
    let first = list.session_keys("work", &server, 3600).unwrap();
    assert_eq!(list.session_keys("work", &server, 3600).unwrap(), first);
    assert_ne!(list.session_keys("work", &other, 3600).unwrap(), first);
    // None is kept, and one that outlives a shorter setting is replaced.
    assert_ne!(list.session_keys("work", &server, 0).unwrap(), first);
    assert_ne!(list.session_keys("work", &server, 60).unwrap(), first);

    let sessions = format!("{}-sessions", profile.secret);
    assert!(ring.get(&sessions).unwrap().is_some());
    list.remove("work").unwrap();
    assert!(ring.get(&sessions).unwrap().is_none());
    assert!(ring.get(&profile.secret).unwrap().is_none());
    assert!(list.identity("work").is_err());
}

#[test]
fn a_broken_keyring_falls_back_to_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = Shared::default();
    let mut list = accounts(dir.path(), Box::new(Broken), file.clone());
    let (profile, warning) = list
        .add("default", Credential::Nsec(Keys::generate()), None)
        .unwrap();
    assert_eq!(profile.storage, Storage::File);
    assert!(warning.unwrap().contains("no keyring here"));
    assert!(file.get(&profile.secret).unwrap().is_some());
    // Asked for by name, it does not fall back.
    let keyring = Some(Storage::Keyring);
    assert!(
        list.add("other", Credential::Nsec(Keys::generate()), keyring)
            .is_err()
    );
}

#[test]
fn remotes_are_checked_and_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.yaml");
    let mut config = ClientConfig::load(&path).unwrap();
    let server = Keys::generate().public_key().to_hex();
    let remote = Remote {
        server,
        relays: vec![],
        box_name: BOX.into(),
        signer: None,
        blossom_servers: vec![],
    };
    assert!(config.add_remote("project", remote.clone()).is_err());
    let remote = Remote {
        relays: vec![RELAY.into()],
        ..remote
    };
    config.add_remote("project", remote.clone()).unwrap();
    let bad = Remote {
        box_name: "No".into(),
        ..remote
    };
    assert!(config.add_remote("other", bad).is_err());
    config.save(&path).unwrap();
    let loaded = ClientConfig::load(&path).unwrap();
    assert_eq!(loaded.remote("project").unwrap().box_name, BOX);
    std::fs::write(&path, "nsec: oops\n").unwrap();
    assert!(ClientConfig::load(&path).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_anothers_note_keeps_their_blobs() {
    let world = World::new(Limits::default()).await;
    let owner = world.local(&world.owner).await;
    let poster_keys = Keys::generate();
    owner
        .acl_set(BOX, &[(poster_keys.public_key(), Role::Poster)], &[])
        .await
        .unwrap();
    let poster = world.local(&poster_keys).await;

    // The poster's note names a blob that the owner uploaded elsewhere.
    let key = NoteKey::generate().unwrap();
    let data = encrypt(&key, b"the owner's text\n").unwrap();
    blossom::upload(&world.servers, &world.owner, &data)
        .await
        .unwrap();
    let blob = BlobRef {
        sha256: BlobHash::of(&data),
        key,
    };
    let posted = poster.note_post(BOX, &blob, &[], &[], None).await.unwrap();

    let (removed, total) = notes::delete(
        &owner,
        Some(&world.servers),
        &world.owner,
        world.owner.public_key(),
        BOX,
        &posted.id,
    )
    .await
    .unwrap();
    assert_eq!((removed, total), (0, 1));
    assert_eq!(world.blobs.lock().unwrap().len(), 1);

    // One's own blobs go, with or without the right to read the box.
    for (connection, keys) in [(&owner, &world.owner), (&poster, &poster_keys)] {
        let id = post(&world, connection, keys, "mine\n", &[]).await;
        let done = notes::delete(
            connection,
            Some(&world.servers),
            keys,
            keys.public_key(),
            BOX,
            &id,
        )
        .await
        .unwrap();
        assert_eq!(done, (1, 1));
    }
}
