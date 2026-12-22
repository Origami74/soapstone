mod cli;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use nostr::PublicKey;
use nostr::nips::nip19::ToBech32;
use soapstone::Service;
use soapstone::config::Config;
use soapstone::keyfile;
use soapstone::server::{self, chain};
use soapstone::store::MasterKey;
use tracing_subscriber::EnvFilter;

type Failure = Box<dyn std::error::Error>;

/// Markdown notes that people and LLM agents leave for each other.
#[derive(Parser)]
#[command(version)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the ContextVM server.
    Serve {
        /// Server configuration.
        #[arg(long, default_value = DEFAULT_CONFIG)]
        config: PathBuf,
    },
    /// Set up the server, on the machine that runs it.
    Admin {
        /// Server configuration.
        #[arg(long, global = true, default_value = DEFAULT_CONFIG)]
        config: PathBuf,
        #[command(subcommand)]
        action: Admin,
    },
    #[command(flatten)]
    Client(cli::Command),
}

#[derive(Subcommand)]
enum Admin {
    /// Create the master key and the server key, if missing.
    Init {
        /// Where to create `master.key` and `server.key`, for those the
        /// configuration names no file for.
        #[arg(long)]
        keys_dir: Option<PathBuf>,
    },
    /// Print what clients need to reach the server: npub, nprofile, relays.
    Address,
    /// Create a box and name its owners.
    CreateBox {
        /// Box name, matching [a-z0-9-]{1,32}.
        name: String,
        /// Owner, as npub or hex. Repeat for several.
        #[arg(long = "owner", required = true, value_parser = public_key)]
        owners: Vec<PublicKey>,
    },
}

const DEFAULT_CONFIG: &str = "/etc/soapstone/config.yaml";

fn public_key(text: &str) -> Result<PublicKey, String> {
    PublicKey::parse(text).map_err(|e| e.to_string())
}

fn load_config(path: &Path) -> Result<Config, Failure> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(Config::from_yaml(&text)?)
}

/// Resolves on Ctrl-C or SIGTERM.
async fn shutdown() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut signals) => {
                signals.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}

/// systemd's directory of credentials, when run with `LoadCredential=`.
fn credentials() -> Option<PathBuf> {
    std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from)
}

fn admin(config: &Config, action: Admin) -> Result<(), Failure> {
    match action {
        Admin::Init { keys_dir } => {
            let file = |configured: &Option<PathBuf>, name: &str| {
                configured
                    .clone()
                    .or_else(|| keys_dir.as_ref().map(|dir| dir.join(name)))
                    .ok_or_else(|| format!("no place for {name}: pass --keys-dir"))
            };
            let master = file(&config.master_key_file, keyfile::MASTER_CREDENTIAL)?;
            let server = file(&config.server_key_file, keyfile::CREDENTIAL)?;
            if master.exists() {
                MasterKey::load(&master)?;
                println!("master key: kept {}", master.display());
            } else {
                MasterKey::create(&master)?;
                println!("master key: created {}", master.display());
            }
            let keys = if server.exists() {
                println!("server key: kept {}", server.display());
                keyfile::load(&server, None)?
            } else {
                println!("server key: created {}", server.display());
                keyfile::create(&server)?
            };
            println!("server: {}", keys.public_key().to_bech32()?);
        }
        Admin::Address => {
            let credentials = credentials();
            let path = keyfile::locate(config.server_key_file.as_deref(), credentials.as_deref())?;
            let keys = keyfile::load(&path, credentials.as_deref())?;
            let (npub, nprofile) = server::address(keys.public_key(), &config.relays)?;
            println!("server: {npub}");
            println!("nprofile: {nprofile}");
            for relay in &config.relays {
                println!("relay: {relay}");
            }
        }
        Admin::CreateBox { name, owners } => {
            Service::open(config, credentials().as_deref())
                .and_then(|service| service.bootstrap_box(&name, &owners))
                .map_err(|e| chain(&e))?;
            println!("created box {name}");
        }
    }
    Ok(())
}

fn run(command: Command) -> Result<(), Failure> {
    match command {
        Command::Serve { config } => {
            let config = load_config(&config)?;
            let filter = EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,soapstone=info"));
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr)
                .init();
            let credentials = credentials();
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(server::serve(&config, credentials.as_deref(), shutdown()))?;
        }
        Command::Admin { config, action } => admin(&load_config(&config)?, action)?,
        Command::Client(command) => {
            // The SDK's warnings, only for someone who asks.
            if std::env::var_os("RUST_LOG").is_some() {
                tracing_subscriber::fmt()
                    .with_env_filter(EnvFilter::from_default_env())
                    .with_writer(std::io::stderr)
                    .init();
            }
            cli::run(command)?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Args::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("soapstone: {error}");
            ExitCode::FAILURE
        }
    }
}
