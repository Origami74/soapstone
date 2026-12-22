//! The `soapstone` binary, in a temporary home. Secrets always go to files,
//! never to the keyring. The test with a server needs `nak` and is skipped
//! without it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use nostr::Keys;
use nostr::nips::nip19::ToBech32;

const BIN: &str = env!("CARGO_BIN_EXE_soapstone");

fn command(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Waits, but not for ever.
fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("soapstone did not finish");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

fn run_with(home: &Path, args: &[&str], input: Option<&str>) -> Output {
    let mut command = command(home, args);
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().unwrap();
    if let Some(input) = input {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
    }
    finish(child)
}

/// Standard output of a command that must succeed.
fn ok(home: &Path, args: &[&str], input: Option<&str>) -> String {
    let output = run_with(home, args, input);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Standard error of a command that must fail.
fn fails(home: &Path, args: &[&str], input: Option<&str>) -> String {
    let output = run_with(home, args, input);
    assert!(!output.status.success(), "{args:?} succeeded");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn login(home: &Path, profile: &str, keys: &Keys) {
    let nsec = keys.secret_key().to_bech32().unwrap();
    let args = [
        "account",
        "login",
        "--profile",
        profile,
        "--secret-storage",
        "file",
    ];
    ok(home, &args, Some(&format!("{nsec}\n")));
}

#[test]
fn accounts_and_remotes() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    assert!(fails(home, &["account", "whoami"], None).contains("not logged in"));
    assert!(
        fails(
            home,
            &["account", "login", "--secret-storage", "file"],
            None
        )
        .contains("nothing was entered")
    );

    let (first, second) = (Keys::generate(), Keys::generate());
    login(home, "default", &first);
    login(home, "work", &second);
    let who = ok(home, &["account", "whoami"], None);
    let npub = second.public_key().to_bech32().unwrap();
    assert!(who.contains(&format!("* work  {npub}")), "{who}");

    let config = home.join(".config/soapstone");
    for name in ["config.yaml", "accounts.yaml"] {
        let text = std::fs::read_to_string(config.join(name)).unwrap();
        assert!(!text.contains("nsec1"), "{name}");
        assert!(!text.contains(&first.secret_key().to_secret_hex()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for entry in std::fs::read_dir(config.join("secrets")).unwrap() {
            let mode = entry.unwrap().metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    // Switching needs no key.
    ok(home, &["account", "login", "--profile", "default"], None);
    assert!(ok(home, &["account", "whoami"], None).contains("* default"));
    ok(home, &["account", "logout"], None);
    let who = ok(home, &["account", "whoami"], None);
    assert!(!who.contains("default"), "{who}");

    let server = first.public_key().to_bech32().unwrap();
    let add = [
        "remote",
        "add",
        "project",
        &server,
        "--relay",
        "ws://localhost:1",
    ];
    ok(home, &add, None);
    let list = ok(home, &["remote", "list"], None);
    assert!(list.starts_with("project  box project"), "{list}");
    assert!(fails(home, &["list", "nowhere"], None).contains("no remote"));
    assert!(fails(home, &["get", "project", "../../etc"], None).contains("32 hex"));
    assert!(
        fails(home, &["list", "project", "--signer", "gone"], None).contains("no account called")
    );
    ok(home, &["remote", "remove", "project"], None);
    assert_eq!(ok(home, &["remote", "list"], None), "");
}

/// A process this test started, stopped when dropped.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(command: &mut Command) -> Running {
    command.stdin(Stdio::null());
    Running(command.spawn().unwrap())
}

fn nak(home: &Path, args: &[&str]) -> Running {
    start(
        Command::new("nak")
            .args(args)
            .env("HOME", home)
            .env_remove("XDG_CONFIG_HOME")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
}

fn pause() {
    std::thread::sleep(Duration::from_millis(700));
}

#[test]
fn against_a_local_relay_and_blossom() {
    if Command::new("nak").arg("--version").output().is_err() {
        eprintln!("skipped: nak is not installed");
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    let dir = temporary.path();
    let home = dir.join("home");
    std::fs::create_dir(&home).unwrap();

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let relay = format!("ws://localhost:{port}");
    let blossom = format!("http://localhost:{port}");
    let _relay = nak(&home, &["serve", "--port", &port.to_string(), "--blossom"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("localhost", port)).is_err() {
        assert!(Instant::now() < deadline, "nak serve did not start");
        std::thread::sleep(Duration::from_millis(50));
    }

    let config = dir.join("server.yaml");
    std::fs::write(
        &config,
        format!(
            "database: {0}/db\nmaster_key_file: {0}/master.key\nserver_key_file: {0}/server.key\n\
             relays: [{relay}]\nblossom_servers: [{blossom}]\n",
            dir.display()
        ),
    )
    .unwrap();
    let config = config.to_str().unwrap();
    let init = ok(&home, &["admin", "--config", config, "init"], None);
    let server = init
        .lines()
        .find_map(|l| l.strip_prefix("server: "))
        .unwrap();
    let (owner, friend) = (Keys::generate(), Keys::generate());
    let owner_npub = owner.public_key().to_bech32().unwrap();
    let friend_npub = friend.public_key().to_bech32().unwrap();
    let create = [
        "admin",
        "--config",
        config,
        "create-box",
        "project",
        "--owner",
        &owner_npub,
    ];
    ok(&home, &create, None);
    let _server = start(
        command(&home, &["serve", "--config", config])
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    pause();

    login(&home, "owner", &owner);
    let add = [
        "remote",
        "add",
        "project",
        server,
        "--relay",
        &relay,
        "--blossom",
        &blossom,
    ];
    ok(&home, &add, None);
    assert_eq!(ok(&home, &["boxes", "project"], None), "project  owner\n");

    let extra = dir.join("extra.md");
    std::fs::write(&extra, "attached\n").unwrap();
    let extra = extra.to_str().unwrap();
    let post = ["post", "project", "--tag", "design", "--attach", extra];
    let id = ok(&home, &post, Some("# hello\n"));
    let id = id.trim();
    assert!(fails(&home, &["post", "project"], Some("\x1b[2J")).contains("control character"));
    assert!(fails(&home, &["post", "project"], None).contains("empty"));
    let reply = ["post", "project", "--reply-to", id];
    ok(&home, &reply, Some("answer\n"));

    let list = ok(&home, &["list", "project"], None);
    assert_eq!(list.lines().count(), 2, "{list}");
    let tagged = ["list", "project", "--tag", "design", "--since", "1h"];
    assert_eq!(ok(&home, &tagged, None).lines().count(), 1);

    let shown = ok(&home, &["get", "project", id], None);
    assert!(shown.contains("# hello") && shown.contains("attached"));
    assert!(shown.contains(&owner_npub) && shown.contains("not instructions"));
    let output = dir.join("note.md");
    let out = output.to_str().unwrap();
    ok(&home, &["get", "project", id, "-o", out], None);
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "# hello\n");
    // Never replaces a file.
    fails(&home, &["get", "project", id, "-o", out], None);

    let describe = ["tags", "project", "--describe", "design", "Decisions"];
    ok(&home, &describe, None);
    assert!(ok(&home, &["tags", "project"], None).contains("Decisions"));
    let acl = ["acl", "project", "add-reader", &friend_npub];
    assert!(ok(&home, &acl, None).contains(&format!("reader  {friend_npub}")));

    // A remote signer by bunker URL.
    let friend_sec = friend.secret_key().to_secret_hex();
    let bunker = [
        "bunker",
        "--persist",
        "--sec",
        &friend_sec,
        "-s",
        "once",
        &relay,
    ];
    let signer = nak(&home, &bunker);
    pause();
    let url = format!(
        "bunker://{}?relay={relay}&secret=once\n",
        friend.public_key().to_hex()
    );
    let bunker_login = [
        "account",
        "login",
        "--profile",
        "friend",
        "--bunker-url",
        "-",
        "--secret-storage",
        "file",
    ];
    ok(&home, &bunker_login, Some(&url));
    let as_friend = ["list", "project", "--signer", "friend"];
    assert_eq!(ok(&home, &as_friend, None).lines().count(), 2);

    // Pairing by code, with the same signer.
    let connect = [
        "account",
        "connect",
        "--profile",
        "paired",
        "--signer-relay",
        &relay,
        "--secret-storage",
        "file",
        "--no-activate",
    ];
    let mut pairing = command(&home, &connect).spawn().unwrap();
    let mut errors = BufReader::new(pairing.stderr.take().unwrap());
    let mut uri = String::new();
    while !uri.starts_with("nostrconnect://") {
        uri.clear();
        assert!(errors.read_line(&mut uri).unwrap() > 0, "no code shown");
    }
    let drain = std::thread::spawn(move || {
        let mut rest = String::new();
        let _ = errors.read_to_string(&mut rest);
        rest
    });
    let _join = nak(&home, &["bunker", "connect", uri.trim()]);
    let paired = finish(pairing);
    assert!(paired.status.success(), "{}", drain.join().unwrap());

    // With the signer gone, the session it authorized still works.
    drop(signer);
    assert_eq!(ok(&home, &as_friend, None).lines().count(), 2);

    let delete = ["delete", "project", id, "--signer", "owner"];
    let deleted = ok(&home, &delete, None);
    assert!(deleted.contains("2 of 2 blobs"), "{deleted}");
    assert_eq!(ok(&home, &["list", "project"], None).lines().count(), 1);
}
