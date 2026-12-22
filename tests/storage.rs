//! The database, the master key and the configuration.

mod common;

use std::sync::Arc;

use common::*;
use soapstone::Service;
use soapstone::blob::MemoryBlobs;
use soapstone::config::{Config, Limits};
use soapstone::model::*;
use soapstone::service::ManualClock;
use soapstone::store::{MasterKey, MasterKeyError, Store};

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[tokio::test]
async fn keys_are_encrypted_at_rest_and_removed_on_delete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let blobs = Arc::new(MemoryBlobs::default());
    let owner = key();
    let open = |blobs: Arc<MemoryBlobs>| {
        let store = Store::open(&path, master()).unwrap();
        let clock = Arc::new(ManualClock::new(START));
        Service::new(store, blobs, clock, [owner], Limits::default())
    };
    let service = open(blobs.clone());
    service
        .box_create(
            &owner,
            BoxCreate {
                name: BOX.into(),
                owners: vec![],
            },
        )
        .unwrap();
    let body = upload(&blobs, b"text");
    let id = service
        .note_post(&owner, post(BOX, body.clone()))
        .await
        .unwrap()
        .id;

    let raw = std::fs::read(&path).unwrap();
    assert!(contains(&raw, body.sha256.to_hex().as_bytes()));
    assert!(!contains(&raw, body.key.as_bytes()));
    assert!(!contains(&raw, body.key.to_hex().as_bytes()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Persists across a restart.
    drop(service);
    let service = open(blobs);
    let note = service.note_get(&owner, note_ref(BOX, &id)).unwrap();
    assert_eq!(note.blob, body);

    service.note_delete(&owner, note_ref(BOX, &id)).unwrap();
    let raw = std::fs::read(&path).unwrap();
    assert!(!contains(&raw, body.sha256.to_hex().as_bytes()));

    drop(service);
    assert!(Store::open(&path, MasterKey::from_bytes([2; 32])).is_err());
}

#[test]
fn master_key_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("master.key");
    MasterKey::create(&path).unwrap();
    MasterKey::load(&path).unwrap();
    assert!(MasterKey::create(&path).is_err(), "never replaced");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let set = |mode| {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        set(0o640);
        assert!(matches!(
            MasterKey::load(&path),
            Err(MasterKeyError::Permissions)
        ));
        set(0o400);
        MasterKey::load(&path).unwrap();
        set(0o600);
    }
    std::fs::write(&path, "too short").unwrap();
    assert!(matches!(
        MasterKey::load(&path),
        Err(MasterKeyError::Format)
    ));
}

#[test]
fn configuration() {
    let who = key();
    let yaml = format!(
        "database: /var/lib/soapstone/db\n\
         master_key_file: /etc/soapstone/master.key\n\
         admins: ['{}']\n\
         blossom_servers: ['https://blossom.example.com']\n\
         limits:\n  max_tags_per_note: 3\n",
        who.to_hex()
    );
    let config = Config::from_yaml(&yaml).unwrap();
    assert_eq!(config.admins, [who]);
    assert_eq!(config.limits.max_tags_per_note, 3);
    assert_eq!(config.limits.max_note_bytes, 256 * 1024);
    assert!(!config.announce);
    assert!(config.relays.is_empty());
    let relays = format!("{yaml}relays: ['https://example.com']\n");
    assert!(Config::from_yaml(&relays).is_err());
    let inline = format!("{yaml}server_key: nsec1example\n");
    assert!(Config::from_yaml(&inline).is_err());

    assert!(Config::from_yaml(&format!("{yaml}extra: 1\n")).is_err());
    for server in [
        "ftp://x",
        "not a url",
        "https://user:pw@example.com",
        "https://a?b=1",
    ] {
        let bad = yaml.replace("https://blossom.example.com", server);
        assert!(Config::from_yaml(&bad).is_err(), "{server}");
    }
}
