//! Aggregate document statistics for the status bar.
//!
//! [`DocStats::of_str`] scans the text in place. Stats are recomputed on
//! every edit, so the entry point deliberately avoids materializing any
//! intermediate structure beyond the text the caller already holds.

use crate::{coords, words};

/// Aggregate statistics over the whole document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocStats {
    /// Length in UTF-8 bytes.
    pub bytes: usize,
    /// Number of `char`s (Unicode scalar values).
    pub chars: usize,
    /// Word count per the rules of [`words::count_words`]: CJK (unified
    /// ideographs, hiragana, katakana, hangul) counts one word per
    /// character, everything else counts one word per UAX#29 word, with
    /// whitespace and punctuation not counted.
    pub words: usize,
    /// Line count (LSP convention: a trailing newline starts a final empty
    /// line, so the count is always at least 1).
    pub lines: usize,
}

impl DocStats {
    /// Computes statistics directly from a `&str`.
    pub fn of_str(text: &str) -> Self {
        DocStats {
            bytes: text.len(),
            chars: text.chars().count(),
            words: words::count_words(text),
            lines: coords::line_count(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_str_counts_bytes_chars_words_lines() {
        let stats = DocStats::of_str("你\nline2\n");
        assert_eq!(stats.bytes, 10);
        assert_eq!(stats.chars, 8);
        assert_eq!(stats.lines, 3);
        // One word for the CJK character, one for the ASCII word; the
        // newlines are separators.
        assert_eq!(stats.words, 2);
    }

    #[test]
    fn empty_text_has_one_line() {
        let stats = DocStats::of_str("");
        assert_eq!(stats.lines, 1);
        assert_eq!(stats.bytes, 0);
        assert_eq!(stats.chars, 0);
        assert_eq!(stats.words, 0);
    }

    #[test]
    fn trailing_newline_starts_a_final_line() {
        assert_eq!(DocStats::of_str("word\n").lines, 2);
    }
}
