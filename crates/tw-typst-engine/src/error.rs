//! Error type for the engine.

use std::fmt;

/// All failure modes of the engine. Public API methods never panic; they
/// return these errors instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// `EngineConfig` contains invalid values (e.g. non-positive
    /// `pixel_per_pt`).
    InvalidConfig(String),
    /// A blocking call exceeded its deadline.
    Timeout,
    /// The engine thread is gone (engine shut down or panicked internally).
    ChannelClosed,
    /// A compile produced fatal errors, so there is no document to export.
    NoOutput,
    /// PDF export failed with typst diagnostics.
    Pdf(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid engine config: {msg}"),
            Self::Timeout => write!(f, "operation timed out"),
            Self::ChannelClosed => write!(f, "engine thread is no longer running"),
            Self::NoOutput => {
                write!(f, "no compiled document available (compilation failed)")
            }
            Self::Pdf(msg) => write!(f, "pdf export failed: {msg}"),
        }
    }
}

impl std::error::Error for EngineError {}
