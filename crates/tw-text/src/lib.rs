//! Text foundation for typst-writer.
//!
//! Rope-backed text storage ([`TextBuffer`]) plus coordinate conversions
//! between byte offsets, UTF-16 code units (the LSP position encoding) and
//! line/column. All LSP <-> editor position conversion in the codebase must
//! go through this crate. Word-boundary navigation ([`words`]) is based on
//! Unicode Annex #29; [`stats`] builds the status-bar numbers on top of it.

pub mod buffer;
pub mod coords;
pub mod stats;
pub mod words;

pub use buffer::{TextBuffer, TextError};
pub use coords::{
    LineCol, Utf16Pos, byte_to_line_col, byte_to_utf16_offset, byte_to_utf16_pos,
    byte_to_utf16_pos_clamped, clamp_byte, line_count, line_starts, utf16_offset_to_byte,
    utf16_pos_to_byte, utf16_pos_to_byte_clamped,
};
pub use stats::DocStats;
pub use words::{
    count_words, is_word_boundary, line_end, line_start, next_word_boundary, prev_word_boundary,
};
