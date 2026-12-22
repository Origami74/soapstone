//! Soapstone: markdown notes that people and LLM agents leave for each other.
//!
//! - [`crypto`]: how a note is encrypted
//! - [`validate`]: what a note, tag or description may contain
//! - [`sanitize`]: making untrusted text safe for a terminal
//! - [`blob`]: fetching encrypted blobs
//! - [`store`]: the SQLite index, lists and keys
//! - [`service`]: the tools, with permissions and limits
//! - [`model`]: their requests and responses
//! - [`config`]: the server's configuration
//! - [`server`]: the ContextVM server
//! - [`keyfile`]: the server's secret key on disk
//! - [`client`]: the command line client

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod blob;
pub mod client;
pub mod config;
pub mod crypto;
pub mod error;
pub mod keyfile;
pub mod model;
pub mod sanitize;
pub mod server;
pub mod service;
pub mod store;
pub mod validate;

pub use error::{Error, Result};
pub use service::Service;
