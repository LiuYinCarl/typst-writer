//! tinymist LSP client for typst-writer.
//!
//! Spawns `tinymist lsp` as an external process and speaks JSON-RPC over
//! stdio with `Content-Length` framing. The public surface is deliberately
//! small: a [`ClientHandle`] whose notification methods queue bytes and
//! return without waiting for the server, and a crossbeam channel of
//! [`LspEvent`]s carrying server pushes (diagnostics, everything
//! unrecognized, and exit).
//!
//! Design notes:
//! - Request methods (`completion`, `hover`, `definition`, `formatting`,
//!   `semantic_tokens_full`, `initialize`) are synchronous: they block the
//!   calling thread until the server replies or `request_timeout` elapses.
//!   A timeout sends `$/cancelRequest` and returns [`LspError::Timeout`];
//!   callers that need UI responsiveness run requests off the UI thread.
//! - Transport teardown is bounded. [`ClientHandle::shutdown_exit`] and the
//!   last-handle drop close the writer, wait a short grace period, and let the
//!   transport kill and reap a server that refuses to exit.
//! - Positions are UTF-16 code units, matching tinymist's hard-coded LSP
//!   position encoding. Conversion to/from editor byte offsets belongs to
//!   tw-text (bridged by tw-app); this crate only transports typed data.
//! - Text synchronization uses full-text `didChange` replacements (a single
//!   change without a range), which servers declaring incremental sync accept.
//! - Server-to-client requests (`workspace/configuration`,
//!   `client/registerCapability`, `window/workDoneProgress/create`) are
//!   answered automatically so the server never blocks on the client;
//!   unknown requests get MethodNotFound.
//! - Diagnostics arrive typed as [`LspEvent::PublishDiagnostics`]; everything
//!   else the server sends is forwarded verbatim as [`LspEvent::ServerMessage`].
//! - A framing or JSON protocol error is fatal for the connection: every
//!   message decoded alongside the error is dispatched first, then pending
//!   requests fail and [`LspEvent::Exited`] reports the error. A malformed JSON
//!   frame body is skipped by the decoder at its declared boundary, so later
//!   valid frames in the same chunk are not lost.
//! - Snippet completions are flattened by [`expand_snippet`], which supports
//!   tabstops, placeholders, choices and escapes; editor variables are not
//!   resolved and expand to nothing.

mod client;
mod error;
mod framing;
#[cfg(test)]
mod mock;
mod snippet;
mod transport;
mod types;

pub use client::{
    ClientConfig, ClientHandle, INITIAL_DOCUMENT_VERSION, LspEvent, LspStderr, ServerCommand,
    bundled_server_binary_name, bundled_server_path, spawn,
};
pub use error::LspError;
pub use snippet::expand_snippet;
pub use types::{SemanticToken, SemanticTokenLegend, file_uri_from_path, semantic_tokens_legend};
