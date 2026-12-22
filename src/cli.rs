//! The client commands.

use std::fs::OpenOptions;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{ArgGroup, Args, Subcommand, ValueEnum};
use nostr::{Keys, PublicKey};
use soapstone::client::account::{Accounts, Credential, Identity, Kind};
use soapstone::client::config::{ClientConfig, Remote, UploadSigner, default_path};
use soapstone::client::connection::{Connection, DEFAULT_TIMEOUT, Options};
use soapstone::client::secrets::Storage;
use soapstone::client::signer::{self, Pairing};
use soapstone::client::{Error, Result, blossom, notes, now, random_hex, render};
use soapstone::model::Role;
use soapstone::sanitize::terminal_line;
use soapstone::validate::BodyRules;
use zeroize::Zeroizing;

#[derive(Args, Clone)]
pub struct Opts {
    /// Client configuration [default: ~/.config/soapstone/config.yaml].
    #[arg(long, global = true, env = "SOAPSTONE_CONFIG")]
    config: Option<PathBuf>,
    /// Account to act as, instead of the configured one [env: SOAPSTONE_SIGNER].
    #[arg(long, global = true)]
    signer: Option<String>,
    /// Seconds to wait for the server.
    #[arg(long, global = true)]
    timeout: Option<u64>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Post a markdown note.
    Post {
        remote: String,
        /// The note; standard input if absent or `-`.
        file: Option<PathBuf>,
        /// Tag. Repeat for several.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Id of the note this answers.
        #[arg(long)]
        reply_to: Option<String>,
        /// Markdown file to attach. Repeat for several.
        #[arg(long = "attach")]
        attachments: Vec<PathBuf>,
        #[command(flatten)]
        opts: Opts,
    },
    /// List a box's notes, oldest first.
    List {
        remote: String,
        #[arg(long)]
        tag: Option<String>,
        /// Only newer notes: an age such as 30m, 12h, 2d or 1w, or Unix time.
        #[arg(long)]
        since: Option<String>,
        #[command(flatten)]
        opts: Opts,
    },
    /// Show one note.
    Get {
        remote: String,
        id: String,
        /// Write the note's text to a new file instead.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Write attachments to new files in this directory.
        #[arg(long)]
        attachments_dir: Option<PathBuf>,
        #[command(flatten)]
        opts: Opts,
    },
    /// Delete a note.
    Delete {
        remote: String,
        id: String,
        #[command(flatten)]
        opts: Opts,
    },
    /// List a box's tags, or describe one.
    Tags {
        remote: String,
        /// Set this tag's description.
        #[arg(long, num_args = 2, value_names = ["TAG", "DESCRIPTION"])]
        describe: Option<Vec<String>>,
        #[command(flatten)]
        opts: Opts,
    },
    /// List the boxes you have a role in on a remote's server.
    Boxes {
        remote: String,
        /// Create a box instead (server admins).
        #[arg(long, value_name = "NAME")]
        create: Option<String>,
        /// Owner of the new box; you, if none.
        #[arg(long = "owner", requires = "create", value_parser = public_key)]
        owners: Vec<PublicKey>,
        #[command(flatten)]
        opts: Opts,
    },
    /// Show or change who has which role in a box.
    Acl {
        remote: String,
        #[command(subcommand)]
        action: Option<AclAction>,
        #[command(flatten)]
        opts: Opts,
    },
    /// Manage the aliases of servers and boxes.
    Remote {
        #[command(subcommand)]
        action: RemoteAction,
        #[command(flatten)]
        opts: Opts,
    },
    /// Manage the identities you sign with.
    Account {
        #[command(subcommand)]
        action: AccountAction,
        #[command(flatten)]
        opts: Opts,
    },
}

#[derive(Args)]
pub struct PublicKeys {
    /// npub or hex.
    #[arg(required = true, value_parser = public_key)]
    keys: Vec<PublicKey>,
}

#[derive(Subcommand)]
pub enum AclAction {
    /// Show the lists.
    Show,
    AddOwner(PublicKeys),
    AddPoster(PublicKeys),
    AddReader(PublicKeys),
    RemoveOwner(PublicKeys),
    RemovePoster(PublicKeys),
    RemoveReader(PublicKeys),
}

#[derive(Subcommand)]
pub enum RemoteAction {
    /// Add or replace a remote.
    Add {
        alias: String,
        /// The server: nprofile, npub or hex.
        server: String,
        /// Box name [default: the alias].
        #[arg(long = "box")]
        box_name: Option<String>,
        /// Relay of the server. Repeat for several.
        #[arg(long = "relay")]
        relays: Vec<String>,
        /// Blossom server for this remote. Repeat for several.
        #[arg(long = "blossom")]
        blossom: Vec<String>,
    },
    /// List remotes.
    List,
    /// Remove a remote.
    Remove { alias: String },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum SecretStorage {
    /// The OS keyring, or a file if it does not work.
    Auto,
    Keyring,
    File,
}

#[derive(Args)]
#[command(group(ArgGroup::new("source").args(["nsec", "bunker_url", "nostrconnect"])))]
pub struct Login {
    /// Profile name.
    #[arg(long, default_value = "default")]
    profile: String,
    /// Read a secret key from a hidden prompt or standard input.
    #[arg(long)]
    nsec: bool,
    /// bunker:// URL of a remote signer; `-` reads it from standard input.
    #[arg(long)]
    bunker_url: Option<String>,
    /// Show a nostrconnect:// code for a signer app to scan.
    #[arg(long)]
    nostrconnect: bool,
    /// Relay for nostrconnect. Repeat for several.
    #[arg(long = "signer-relay")]
    signer_relays: Vec<String>,
    /// Where to keep the secret.
    #[arg(long, value_enum, default_value = "auto")]
    secret_storage: SecretStorage,
    /// Do not make this the default account.
    #[arg(long)]
    no_activate: bool,
}

#[derive(Subcommand)]
pub enum AccountAction {
    /// Log in with a secret key or a remote signer, or switch profile.
    Login(Login),
    /// Pair with a signer app by QR code.
    Connect(Login),
    /// Show the accounts.
    Whoami,
    /// Forget an account and its keys.
    Logout {
        #[arg(long)]
        profile: Option<String>,
    },
}

fn public_key(text: &str) -> std::result::Result<PublicKey, String> {
    PublicKey::parse(text).map_err(|e| e.to_string())
}

fn print(text: &str) -> Result<()> {
    match std::io::stdout().write_all(text.as_bytes()) {
        // A pipe that was closed, such as by `head`.
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(Error::new(e)),
        _ => Ok(()),
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(Error::new)
}

struct Context {
    path: PathBuf,
    config: ClientConfig,
    opts: Opts,
}

impl Context {
    fn new(opts: Opts) -> Result<Self> {
        let path = match &opts.config {
            Some(path) => path.clone(),
            None => default_path()?,
        };
        let config = ClientConfig::load(&path)?;
        Ok(Self { path, config, opts })
    }

    fn save(&self) -> Result<()> {
        self.config.save(&self.path)
    }

    fn accounts(&self) -> Result<Accounts> {
        Accounts::open(&self.path)
    }

    /// The account for a remote.
    fn account_name(&self, accounts: &Accounts, remote: Option<&Remote>) -> Result<String> {
        let only = || {
            let mut names = accounts.profiles().keys();
            match (names.next(), names.next()) {
                (Some(name), None) => Some(name.clone()),
                _ => None,
            }
        };
        self.opts
            .signer
            .clone()
            .or_else(|| std::env::var("SOAPSTONE_SIGNER").ok())
            .or_else(|| remote.and_then(|r| r.signer.clone()))
            .or_else(|| self.config.signer.clone())
            .or_else(only)
            .ok_or_else(|| Error::new("no account chosen: run `soapstone account login`"))
    }

    fn target(&self, alias: &str) -> Result<Target> {
        let remote = self.config.remote(alias)?.clone();
        let server = remote.resolve()?;
        let accounts = self.accounts()?;
        let name = self.account_name(&accounts, Some(&remote))?;
        let identity = accounts.identity(&name)?;
        let lifetime = self.config.session_seconds();
        let session = match &identity {
            Identity::Local(_) => Keys::generate(),
            Identity::Remote { .. } => {
                accounts.session_keys(&name, &server.public_key, lifetime)?
            }
        };
        let upload = notes::upload_signer(self.config.upload_signer, &identity);
        // Whether the upload key lasts, so that its blobs can be deleted.
        let may_delete = match self.config.upload_signer {
            UploadSigner::Throwaway => false,
            UploadSigner::Account => true,
            UploadSigner::Auto => matches!(identity, Identity::Local(_)),
        };
        Ok(Target {
            box_name: remote.box_name.clone(),
            remote,
            upload,
            may_delete,
            options: Options {
                server,
                identity,
                session,
                lifetime,
                timeout: self
                    .opts
                    .timeout
                    .map_or(DEFAULT_TIMEOUT, Duration::from_secs),
            },
        })
    }
}

struct Target {
    remote: Remote,
    box_name: String,
    upload: std::sync::Arc<dyn nostr::NostrSigner>,
    may_delete: bool,
    options: Options,
}

/// Runs `work` in a session, and closes it whatever the outcome.
fn connected<T>(options: Options, work: impl AsyncFnOnce(&Connection) -> Result<T>) -> Result<T> {
    runtime()?.block_on(async {
        let connection = Connection::open(options).await?;
        let outcome = work(&connection).await;
        connection.close().await;
        outcome
    })
}

/// Reads at most one byte more than `max`, so that too much is noticed.
fn read_input(path: Option<&Path>, max: usize) -> Result<Vec<u8>> {
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let mut data = Vec::new();
    let outcome = match path.filter(|p| p.as_os_str() != "-") {
        Some(path) => std::fs::File::open(path).and_then(|f| f.take(limit).read_to_end(&mut data)),
        None => std::io::stdin().lock().take(limit).read_to_end(&mut data),
    };
    outcome.map_err(|e| {
        let name = path.map_or("standard input".into(), |p| p.display().to_string());
        Error::new(format!("cannot read {name}: {e}"))
    })?;
    Ok(data)
}

fn write_new(path: &Path, text: &str) -> Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|e| Error::new(format!("cannot write {}: {e}", path.display())))
}

fn since(text: &str) -> Result<u64> {
    let bad = || Error::new("--since takes an age such as 30m, 12h, 2d or 1w, or Unix time");
    let (number, unit) = match text.char_indices().last() {
        Some((at, c)) if c.is_ascii_alphabetic() => (&text[..at], Some(c)),
        _ => (text, None),
    };
    let number: u64 = number.parse().map_err(|_| bad())?;
    let seconds = match unit {
        None => return Ok(number),
        Some('s') => 1,
        Some('m') => 60,
        Some('h') => 3600,
        Some('d') => 86_400,
        Some('w') => 604_800,
        Some(_) => return Err(bad()),
    };
    Ok(now().saturating_sub(number.saturating_mul(seconds)))
}

/// A note id is used in file names, so it must be what a server makes.
fn check_id(id: &str) -> Result<()> {
    if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(Error::new("a note id is 32 hex characters"))
    }
}

pub fn run(command: Command) -> Result<()> {
    match command {
        Command::Post {
            remote,
            file,
            tags,
            reply_to,
            attachments,
            opts,
        } => {
            let context = Context::new(opts)?;
            let rules: BodyRules = notes::rules(context.config.max_note_bytes());
            // Everything is checked before the account or the network is used.
            let body = read_input(file.as_deref(), rules.max_bytes)?;
            let body = notes::prepare(&body, &rules)?;
            let attachments = attachments
                .iter()
                .map(|path| notes::prepare(&read_input(Some(path), rules.max_bytes)?, &rules))
                .collect::<Result<Vec<_>>>()?;
            for tag in &tags {
                soapstone::validate::validate_tag_name(tag).map_err(Error::new)?;
            }
            let target = context.target(&remote)?;
            let servers = context.config.blossom_for(&target.remote)?;
            let posted = connected(target.options, async |connection| {
                let draft = notes::Draft {
                    box_name: &target.box_name,
                    body: &body,
                    attachments: &attachments,
                    tags: &tags,
                    reply_to: reply_to.as_deref(),
                };
                notes::post(connection, servers, target.upload.as_ref(), draft).await
            })?;
            if posted.bidi_warning {
                eprintln!("warning: the note has bidirectional control characters");
            }
            print(&format!("{}\n", terminal_line(&posted.id)))
        }
        Command::List {
            remote,
            tag,
            since: age,
            opts,
        } => {
            let context = Context::new(opts)?;
            let age = age.as_deref().map(since).transpose()?;
            let target = context.target(&remote)?;
            let list = connected(target.options, async |c| {
                c.note_list(&target.box_name, tag.as_deref(), age).await
            })?;
            print(&render::list(&list))
        }
        Command::Get {
            remote,
            id,
            output,
            attachments_dir,
            opts,
        } => {
            check_id(&id)?;
            let context = Context::new(opts)?;
            let target = context.target(&remote)?;
            let servers = context.config.blossom_for(&target.remote)?;
            let rules = notes::rules(context.config.max_note_bytes());
            let (note, contents) = connected(target.options, async |c| {
                let note = c.note_get(&target.box_name, &id).await?;
                let contents = notes::read(&note, servers, &rules).await?;
                Ok((note, contents))
            })?;
            if let Some(dir) = &attachments_dir {
                std::fs::create_dir_all(dir)
                    .map_err(|e| Error::new(format!("cannot create {}: {e}", dir.display())))?;
                for (number, text) in contents.attachments.iter().enumerate() {
                    let path = dir.join(format!("{id}-{}.md", number + 1));
                    write_new(&path, text)?;
                    eprintln!("wrote {}", path.display());
                }
            }
            match &output {
                Some(path) => {
                    write_new(path, &contents.body)?;
                    if contents.bidi {
                        eprintln!("warning: the note has bidirectional control characters");
                    }
                    eprintln!("wrote {} (written by someone else)", path.display());
                    Ok(())
                }
                None => print(&render::note(&note, &contents, &random_hex::<8>()?)),
            }
        }
        Command::Delete { remote, id, opts } => {
            check_id(&id)?;
            let context = Context::new(opts)?;
            let target = context.target(&remote)?;
            let servers = context.config.blossom_for(&target.remote).ok();
            let removed = connected(target.options, async |c| {
                let deleted = c.note_delete(&target.box_name, &id).await?;
                let mut removed = 0;
                if let Some(servers) = servers.filter(|_| target.may_delete) {
                    for hash in &deleted.blobs {
                        // Best effort: without its key the blob is unreadable.
                        let done = blossom::delete(servers, target.upload.as_ref(), hash).await;
                        removed += usize::from(done.unwrap_or(false));
                    }
                }
                Ok((removed, deleted.blobs.len()))
            })?;
            print(&format!(
                "deleted {id}; {} of {} blobs removed from Blossom\n",
                removed.0, removed.1
            ))
        }
        Command::Tags {
            remote,
            describe,
            opts,
        } => {
            let context = Context::new(opts)?;
            let target = context.target(&remote)?;
            match describe.as_deref() {
                Some([tag, description]) => connected(target.options, async |c| {
                    c.tag_describe(&target.box_name, tag, description).await
                }),
                _ => {
                    let tags =
                        connected(target.options, async |c| c.tag_list(&target.box_name).await)?;
                    print(&render::tags(&tags))
                }
            }
        }
        Command::Boxes {
            remote,
            create,
            owners,
            opts,
        } => {
            let target = Context::new(opts)?.target(&remote)?;
            let boxes = connected(target.options, async |c| match &create {
                Some(name) => Ok(vec![c.box_create(name, &owners).await?]),
                None => c.box_list().await,
            })?;
            print(&render::boxes(&boxes))
        }
        Command::Acl {
            remote,
            action,
            opts,
        } => {
            let target = Context::new(opts)?.target(&remote)?;
            let with = |keys: PublicKeys, role| keys.keys.into_iter().map(|k| (k, role)).collect();
            let (add, remove): (Vec<_>, Vec<_>) = match action {
                None | Some(AclAction::Show) => (Vec::new(), Vec::new()),
                Some(AclAction::AddOwner(k)) => (with(k, Role::Owner), Vec::new()),
                Some(AclAction::AddPoster(k)) => (with(k, Role::Poster), Vec::new()),
                Some(AclAction::AddReader(k)) => (with(k, Role::Reader), Vec::new()),
                Some(AclAction::RemoveOwner(k)) => (Vec::new(), with(k, Role::Owner)),
                Some(AclAction::RemovePoster(k)) => (Vec::new(), with(k, Role::Poster)),
                Some(AclAction::RemoveReader(k)) => (Vec::new(), with(k, Role::Reader)),
            };
            let acl = connected(target.options, async |c| {
                if add.is_empty() && remove.is_empty() {
                    c.acl_get(&target.box_name).await
                } else {
                    c.acl_set(&target.box_name, &add, &remove).await
                }
            })?;
            print(&render::acl(&acl))
        }
        Command::Remote { action, opts } => remote(Context::new(opts)?, action),
        Command::Account { action, opts } => account(Context::new(opts)?, action),
    }
}

fn remote(mut context: Context, action: RemoteAction) -> Result<()> {
    match action {
        RemoteAction::Add {
            alias,
            server,
            box_name,
            relays,
            blossom,
        } => {
            let remote = Remote {
                server,
                relays,
                box_name: box_name.unwrap_or_else(|| alias.clone()),
                signer: context.opts.signer.clone(),
                blossom_servers: blossom,
            };
            context.config.add_remote(&alias, remote)?;
            context.save()
        }
        RemoteAction::List => {
            let mut out = String::new();
            for (alias, remote) in &context.config.remotes {
                let signer = remote
                    .signer
                    .as_ref()
                    .map_or_else(String::new, |s| format!("  signer {s}"));
                out.push_str(&terminal_line(&format!(
                    "{alias}  box {}  {}{signer}",
                    remote.box_name, remote.server
                )));
                out.push('\n');
            }
            print(&out)
        }
        RemoteAction::Remove { alias } => {
            if context.config.remotes.remove(&alias).is_none() {
                return Err(Error::new(format!("no remote called {alias}")));
            }
            context.save()
        }
    }
}

/// One line of secret input: hidden at a terminal, else from standard input.
fn secret_input(prompt: &str) -> Result<Zeroizing<String>> {
    let line = if std::io::stdin().is_terminal() {
        Zeroizing::new(rpassword::prompt_password(prompt).map_err(Error::new)?)
    } else {
        let mut line = Zeroizing::new(String::new());
        std::io::stdin().read_line(&mut line).map_err(Error::new)?;
        line
    };
    let line = Zeroizing::new(line.trim().to_string());
    if line.is_empty() {
        return Err(Error::new("nothing was entered"));
    }
    Ok(line)
}

fn parse_nsec(text: &str) -> Result<Credential> {
    Keys::parse(text)
        .map(Credential::Nsec)
        .map_err(|_| Error::new("that is not an nsec or a 64 character hex key"))
}

fn bunker(url: &str) -> Result<Credential> {
    let remote = signer::Remote::from_bunker_url(url)?;
    let (remote, user) = runtime()?.block_on(remote.pair())?;
    Ok(Credential::Bunker { remote, user })
}

fn nostrconnect(relays: &[String]) -> Result<Credential> {
    let pairing = Pairing::new(relays)?;
    let (remote, user) = runtime()?.block_on(async {
        let listening = pairing.listen(Duration::from_secs(300)).await?;
        let uri = listening.uri();
        eprintln!("Scan this with your signer app, or paste the address into it:\n");
        eprintln!("{}", signer::qr(&uri)?);
        eprintln!("{uri}\n");
        eprintln!("Waiting for the signer...");
        listening.wait().await
    })?;
    Ok(Credential::Bunker { remote, user })
}

fn login(mut context: Context, args: Login, connect: bool) -> Result<()> {
    let mut accounts = context.accounts()?;
    let explicit = args.nsec || args.bunker_url.is_some() || args.nostrconnect;
    let name = args.profile;
    // `login --profile x` of a known account only switches to it.
    if !explicit && !connect && accounts.profiles().contains_key(&name) {
        let npub = accounts.profile(&name)?.npub();
        context.config.signer = Some(name.clone());
        context.save()?;
        return print(&format!("now using {name} ({npub})\n"));
    }

    let relays = if args.signer_relays.is_empty() {
        context.config.signer_relays()
    } else {
        args.signer_relays
    };
    let credential = if let Some(url) = &args.bunker_url {
        if url == "-" {
            bunker(&secret_input("bunker URL: ")?)?
        } else {
            if url.contains("secret=") {
                eprintln!(
                    "warning: a secret given as an argument can be seen by other programs \
                     and stays in your shell history; prefer --bunker-url -"
                );
            }
            bunker(url)?
        }
    } else if args.nostrconnect || (connect && !args.nsec) {
        nostrconnect(&relays)?
    } else if args.nsec {
        parse_nsec(&secret_input("nsec: ")?)?
    } else {
        let input = secret_input("nsec or bunker URL: ")?;
        if input.starts_with("bunker://") {
            bunker(&input)?
        } else {
            parse_nsec(&input)?
        }
    };

    let storage = match args.secret_storage {
        SecretStorage::Auto => None,
        SecretStorage::Keyring => Some(Storage::Keyring),
        SecretStorage::File => Some(Storage::File),
    };
    let (profile, warning) = accounts.add(&name, credential, storage)?;
    if let Some(warning) = warning {
        eprintln!("warning: {}", terminal_line(&warning));
    }
    if !args.no_activate {
        context.config.signer = Some(name.clone());
        context.save()?;
    }
    print(&format!("logged in as {name} ({})\n", profile.npub()))
}

fn account(mut context: Context, action: AccountAction) -> Result<()> {
    match action {
        AccountAction::Login(args) => login(context, args, false),
        AccountAction::Connect(args) => login(context, args, true),
        AccountAction::Whoami => {
            let accounts = context.accounts()?;
            if accounts.profiles().is_empty() {
                return Err(Error::new("not logged in: run `soapstone account login`"));
            }
            let current = context.account_name(&accounts, None).ok();
            if let Some(name) = &context.opts.signer {
                accounts.profile(name)?;
            }
            let mut out = String::new();
            for (name, profile) in accounts.profiles() {
                let mark = if current.as_ref() == Some(name) {
                    '*'
                } else {
                    ' '
                };
                let kind = match profile.kind {
                    Kind::Nsec => "nsec",
                    Kind::Bunker => "remote signer",
                };
                let storage = match profile.storage {
                    Storage::Keyring => "keyring",
                    Storage::File => "file",
                };
                out.push_str(&terminal_line(&format!(
                    "{mark} {name}  {}  {kind}, secret in {storage}",
                    profile.npub()
                )));
                out.push('\n');
            }
            print(&out)
        }
        AccountAction::Logout { profile } => {
            let mut accounts = context.accounts()?;
            let name = match profile {
                Some(name) => name,
                None => context.account_name(&accounts, None)?,
            };
            accounts.remove(&name)?;
            if context.config.signer.as_ref() == Some(&name) {
                context.config.signer = None;
                context.save()?;
            }
            print(&format!("logged out of {name}\n"))
        }
    }
}
