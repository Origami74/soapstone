//! The ContextVM server: the tools, served over Nostr.
//!
//! Every message is encrypted. A caller proves who it is in one of two ways:
//! by signing requests with its own key, if the server already knows that key,
//! or by authorizing a transport key (CEP-75). There is no transport allowlist:
//! the lists change at runtime, and [`Service`] checks them on every call.

pub mod envelope;
mod tools;

use std::sync::Arc;
use std::time::Duration;

use contextvm_sdk::core::authorization::AuthorizationMode;
use contextvm_sdk::core::types::{EncryptionMode, ServerInfo};
use contextvm_sdk::transport::oversized_transfer::OversizedTransferConfig;
use contextvm_sdk::transport::server::{
    NostrServerTransport, NostrServerTransportConfig, TransportAuthorizationConfig,
};
use rmcp::ServiceExt;

pub use tools::Tools;

use crate::config::Config;
use crate::keyfile;
use crate::service::Service;

/// Largest request accepted in fragments. The tools' arguments are small.
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;

/// How long the transport keeps the route of an unanswered request. A post can
/// wait for several blob downloads.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// Why the server could not run.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// The configuration names no relay.
    #[error("no relays configured")]
    NoRelays,
    /// The server key.
    #[error(transparent)]
    Key(#[from] keyfile::KeyFileError),
    /// The database or master key.
    #[error("cannot open the service: {0}")]
    Service(String),
    /// The transport.
    #[error("transport: {0}")]
    Transport(String),
}

/// The transport settings. Announcements, when on, go to `relays` only.
pub fn transport_config(
    service: Arc<Service>,
    relays: Vec<String>,
    announce: bool,
) -> NostrServerTransportConfig {
    let authorization = TransportAuthorizationConfig::new(AuthorizationMode::Required)
        .with_direct_identity(move |key| {
            let service = service.clone();
            async move {
                // Fails closed: an error makes the key a stranger.
                tokio::task::spawn_blocking(move || service.is_known(&key).unwrap_or(false))
                    .await
                    .unwrap_or(false)
            }
        });
    let mut oversized = OversizedTransferConfig::default();
    oversized.max_transfer_bytes = MAX_REQUEST_BYTES;
    let config = NostrServerTransportConfig::default()
        .with_relay_urls(relays)
        .with_encryption_mode(EncryptionMode::Required)
        .with_authorization(authorization)
        .with_oversized_transfer(oversized)
        .with_request_timeout(REQUEST_TIMEOUT)
        .with_announced_server(announce)
        .with_publish_relay_list(announce)
        // The SDK would otherwise add public relays of its own.
        .with_bootstrap_relay_urls(Vec::new());
    if !announce {
        return config;
    }
    let mut info = ServerInfo::default();
    info.name = Some("Soapstone".into());
    config.with_server_info(info)
}

/// Runs the server until `shutdown` resolves.
pub async fn serve(
    config: &Config,
    credentials: Option<&std::path::Path>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), ServeError> {
    if config.relays.is_empty() {
        return Err(ServeError::NoRelays);
    }
    let path = keyfile::locate(config.server_key_file.as_deref(), credentials)?;
    let keys = keyfile::load(&path, credentials)?;
    let public_key = keys.public_key();
    let service =
        Arc::new(Service::open(config, credentials).map_err(|e| ServeError::Service(chain(&e)))?);
    let transport = NostrServerTransport::new(
        keys,
        transport_config(service.clone(), config.relays.clone(), config.announce),
    )
    .await
    .map_err(|e| ServeError::Transport(e.to_string()))?;
    let running = Tools::new(service)
        .serve(transport)
        .await
        .map_err(|e| ServeError::Transport(e.to_string()))?;
    tracing::info!(pubkey = %public_key, "serving");

    let cancel = running.cancellation_token();
    let mut waiting = std::pin::pin!(running.waiting());
    tokio::select! {
        ended = &mut waiting => Err(ServeError::Transport(match ended {
            Ok(reason) => format!("the server stopped: {reason:?}"),
            Err(e) => e.to_string(),
        })),
        () = shutdown => {
            cancel.cancel();
            waiting.await.map(drop).map_err(|e| ServeError::Transport(e.to_string()))
        }
    }
}

/// An error with its sources, for the operator.
pub fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}
