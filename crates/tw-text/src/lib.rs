//! Text foundation for typst-writer.
//!
//! Coordinate conversions between byte offsets, UTF-16 code units (the LSP
//! position encoding) and line/column, plus document statistics. All LSP
//! <-> editor position conversion in the codebase must go through this
//! crate. Word counting ([`stats`]) is based on Unicode Annex #29. The
//! [`atomic_write`] helper is the one crash-safe file-replacement routine
//! shared by the persistence paths of the other crates, and [`paths`] holds
//! the pure path helpers behind the workspace's file operations.

pub mod atomic;
pub mod coords;
pub mod paths;
pub mod stats;

pub use atomic::atomic_write;
pub use coords::{
    Line, LineCol, Lines, Utf16Pos, byte_to_line_col, byte_to_utf16_pos, byte_to_utf16_pos_clamped,
    clamp_byte, is_valid_range, line_count, line_starts, lines, utf16_pos_to_byte,
    utf16_pos_to_byte_clamped,
};
pub use paths::{
    ensure_extension, invalid_name_reason, is_plain_name, replace_prefix, try_unique_child_path,
    unique_child_path,
};
pub use stats::DocStats;
