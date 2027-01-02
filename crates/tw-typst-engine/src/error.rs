//! Error type for the engine.

use std::fmt;

/// All failure modes of the engine. Public API methods never panic; they
/// return these errors instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// `EngineConfig` contains invalid values (e.g. a `pixel_per_pt`
    /// outside `0.25..=16.0`, or an `entry_path` escaping `root_dir`).
    InvalidConfig(String),
    /// A blocking call exceeded its deadline.
    Timeout,
    /// The engine thread is gone (engine shut down or panicked internally).
    ChannelClosed,
    /// The operating system refused to create the engine thread.
    ThreadSpawn(String),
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
            Self::ThreadSpawn(msg) => write!(f, "failed to start the engine thread: {msg}"),
            Self::NoOutput => {
                write!(f, "no compiled document available (compilation failed)")
            }
            Self::Pdf(msg) => write!(f, "pdf export failed: {msg}"),
        }
    }
}

impl std::error::Error for EngineError {}
