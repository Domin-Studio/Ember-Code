//! Language Server Protocol client: JSON-RPC over stdio to servers installed
//! on the user's machine (nothing is downloaded), the registry of which
//! server serves which language, and position conversions.

mod client;
mod edits;
mod position;
mod registry;
mod transport;
mod uri;

pub use client::{Client, ClientError, ServerNotification};
pub use edits::{FileEdits, file_edits, incremental_change};
pub use lsp_types;
pub use position::{Encoding, char_to_position, position_to_char};
pub use registry::{ServerConfig, default_servers, find_executable, find_executable_in, server_for};
pub use serde_json;
pub use transport::{read_message, write_message};
pub use uri::{path_to_uri, uri_to_path};

#[cfg(test)]
pub use client::tests::{fake_server, pipe};
