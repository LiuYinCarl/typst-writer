//! Error type for the LSP client.

use std::io;

/// Everything that can go wrong while talking to the language server.
#[derive(Debug, thiserror::Error)]
pub enum LspError {
    /// A request exceeded the configured `request_timeout`.
    #[error("request timed out")]
    Timeout,
    /// The transport to the server is gone (process exited, broken pipe).
    #[error("connection to language server closed")]
    ConnectionClosed,
    /// Malformed JSON-RPC framing, unparseable payloads, or other protocol violations.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The server answered a request with a JSON-RPC error object.
    #[error("language server returned error {code}: {message}")]
    Server { code: i64, message: String },
    /// Underlying I/O failure (spawn failure, write failure, ...).
    #[error(transparent)]
    Io(#[from] io::Error),
}
