//! Document statistics for the status bar.

use tw_text::words;

use crate::buffer::DocumentBuffer;

/// Aggregate statistics over the whole document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocStats {
    /// Length in UTF-8 bytes.
    pub bytes: usize,
    /// Number of `char`s (Unicode scalar values).
    pub chars: usize,
    /// Word count per the rules of [`tw_text::words::count_words`]: CJK
    /// (unified ideographs, hiragana, katakana, hangul) counts one word per
    /// character, everything else counts one word per UAX#29 word, with
    /// whitespace and punctuation not counted.
    pub words: usize,
    /// Line count (LSP convention: a trailing newline starts a final empty
    /// line, so the count is always at least 1).
    pub lines: usize,
}

impl DocumentBuffer {
    /// Computes statistics over the current document content.
    pub fn stats(&self) -> DocStats {
        let text = self.text();
        DocStats {
            bytes: text.len(),
            chars: self.len_chars(),
            words: words::count_words(&text),
            lines: self.line_count(),
        }
    }
}
