//! The local administration commands and the server key file.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use nostr::nips::nip19::{FromBech32, Nip19Profile, ToBech32};
use nostr::{Keys, RelayUrl};
use soapstone::Service;
use soapstone::config::Config;
use soapstone::keyfile::{self, KeyFileError};

fn soapstone(config: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_soapstone"))
        .arg("admin")
        .arg("--config")
        .arg(config)
        .args(arguments)
        .output()
        .unwrap()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn bootstraps_keys_and_the_first_box() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let config_path = path("config.yaml");
    let yaml = format!(
        "database: {}\nmaster_key_file: {}\nserver_key_file: {}\nblossom_servers: []\n",
        path("db").display(),
        path("master.key").display(),
        path("server.key").display(),
    );
    std::fs::write(&config_path, &yaml).unwrap();

    let first = soapstone(&config_path, &["init"]);
    assert!(first.status.success(), "{first:?}");
    assert_eq!(mode(&path("master.key")), 0o600);
    assert_eq!(mode(&path("server.key")), 0o600);
    let secret = std::fs::read_to_string(path("server.key")).unwrap();
    let printed = String::from_utf8(first.stdout).unwrap();
    assert!(printed.contains("server: npub1"));
    assert!(!printed.contains(secret.trim()));

    // Running it again replaces nothing.
    assert!(soapstone(&config_path, &["init"]).status.success());
    assert_eq!(std::fs::read_to_string(path("server.key")).unwrap(), secret);

    let owner = Keys::generate().public_key();
    let create = ["create-box", "project", "--owner", &owner.to_hex()];
    let created = soapstone(&config_path, &create);
    assert!(created.status.success(), "{created:?}");
    assert!(!soapstone(&config_path, &create).status.success());
    assert!(
        !soapstone(&config_path, &["create-box", "empty"])
            .status
            .success()
    );

    let service = Service::open(&Config::from_yaml(&yaml).unwrap(), None).unwrap();
    assert!(service.is_known(&owner).unwrap());
    let log = service.audit_log("project").unwrap();
    assert!(log.iter().all(|entry| entry.actor.is_none()));
}

#[test]
fn prints_the_address_of_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("server.key");
    let keys = keyfile::create(&key).unwrap();
    let config_path = dir.path().join("config.yaml");
    let yaml = format!(
        "database: db\nserver_key_file: {}\nblossom_servers: []\n",
        key.display()
    );

    // Without a relay there is no address to give out.
    std::fs::write(&config_path, &yaml).unwrap();
    assert!(!soapstone(&config_path, &["address"]).status.success());

    let relay = "wss://relay.example.com";
    std::fs::write(&config_path, format!("{yaml}relays: [\"{relay}\"]\n")).unwrap();
    let output = soapstone(&config_path, &["address"]);
    assert!(output.status.success(), "{output:?}");
    let printed = String::from_utf8(output.stdout).unwrap();
    let value = |name: &str| {
        printed
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap()
    };
    assert_eq!(value("server: "), keys.public_key().to_bech32().unwrap());
    let profile = Nip19Profile::from_bech32(value("nprofile: ")).unwrap();
    assert_eq!(profile.public_key, keys.public_key());
    assert_eq!(profile.relays, [RelayUrl::parse(relay).unwrap()]);
    assert_eq!(value("relay: "), relay);
}

#[test]
fn the_server_key_must_be_private() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(keyfile::CREDENTIAL);
    let keys = keyfile::create(&path).unwrap();
    assert!(keyfile::create(&path).is_err());
    let load = |credentials| keyfile::load(&path, credentials).map(|k| k.public_key());
    assert_eq!(load(None).unwrap(), keys.public_key());

    // systemd gives a service that is not root group read on its credentials.
    chmod(&path, 0o440);
    assert!(matches!(load(None), Err(KeyFileError::Permissions)));
    assert_eq!(load(Some(dir.path())).unwrap(), keys.public_key());
    let elsewhere = tempfile::tempdir().unwrap();
    assert!(load(Some(elsewhere.path())).is_err());
    chmod(&path, 0o444);
    assert!(load(Some(dir.path())).is_err());

    assert_eq!(keyfile::locate(None, Some(dir.path())).unwrap(), path);
    assert!(matches!(
        keyfile::locate(None, None),
        Err(KeyFileError::Unset)
    ));
}

#[test]
fn keys_can_be_systemd_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let config_path = path("config.yaml");
    let yaml = format!("database: {}\nblossom_servers: []\n", path("db").display());
    std::fs::write(&config_path, &yaml).unwrap();

    assert!(!soapstone(&config_path, &["init"]).status.success());
    let keys = path("keys");
    std::fs::create_dir(&keys).unwrap();
    let init = ["init", "--keys-dir", keys.to_str().unwrap()];
    let first = soapstone(&config_path, &init);
    assert!(first.status.success(), "{first:?}");
    assert_eq!(mode(&keys.join("master.key")), 0o600);
    assert_eq!(mode(&keys.join("server.key")), 0o600);

    chmod(&keys.join("master.key"), 0o440);
    let config = Config::from_yaml(&yaml).unwrap();
    assert!(Service::open(&config, None).is_err());
    assert!(Service::open(&config, Some(&keys)).is_ok());

    let owner = Keys::generate().public_key().to_hex();
    let created = Command::new(env!("CARGO_BIN_EXE_soapstone"))
        .env("CREDENTIALS_DIRECTORY", &keys)
        .args([
            "admin",
            "create-box",
            "project",
            "--owner",
            &owner,
            "--config",
        ])
        .arg(&config_path)
        .output()
        .unwrap();
    assert!(created.status.success(), "{created:?}");
}
