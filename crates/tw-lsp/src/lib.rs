//! tinymist LSP client for typst-writer.
//!
//! Spawns `tinymist lsp` as an external process and speaks JSON-RPC over
//! stdio with `Content-Length` framing. The public surface is deliberately
//! small: a non-blocking [`ClientHandle`] for notifications and requests, and
//! a crossbeam channel of [`LspEvent`]s carrying server pushes (diagnostics,
//! everything unrecognized, and exit).
//!
//! Design notes:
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

mod client;
mod error;
mod framing;
#[cfg(test)]
mod mock;
mod snippet;
mod transport;
mod types;

pub use client::{
    ClientConfig, ClientHandle, LspEvent, LspStderr, ServerCommand, bundled_server_binary_name,
    bundled_server_path, spawn,
};
pub use error::LspError;
pub use framing::{FrameDecoder, MAX_FRAME_SIZE, frame_message};
pub use snippet::expand_snippet;
pub use types::{
    LspDiagnostic, LspPosition, LspRange, LspTextEdit, SemanticToken, SemanticTokenLegend,
    decode_semantic_tokens, file_uri_from_path, semantic_token_legend, semantic_tokens_from_result,
    semantic_tokens_legend,
};
