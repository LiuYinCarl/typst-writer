//! Document statistics for the status bar.

use tw_text::{coords, words};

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

impl DocStats {
    /// Computes statistics directly from a `&str`.
    ///
    /// This is the entry point for hot paths: stats are recomputed on every
    /// edit, and scanning the text in place avoids materializing a fresh
    /// rope just to count words and lines.
    pub fn of_str(text: &str) -> Self {
        DocStats {
            bytes: text.len(),
            chars: text.chars().count(),
            words: words::count_words(text),
            lines: coords::line_count(text),
        }
    }
}

impl DocumentBuffer {
    /// Computes statistics over the current document content.
    pub fn stats(&self) -> DocStats {
        DocStats::of_str(&self.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::DocumentBuffer;
    use tw_text::TextBuffer;

    #[test]
    fn of_str_matches_buffer_stats() {
        let samples = [
            "",
            "plain ascii line",
            "你\nline2\n",
            "#set page(width: 1pt)\n标题 正文。\n\n第二段，with words.\n",
            "a\r\nb\r\n",
            "alpha beta gamma\n\n\ndelta",
        ];
        for sample in samples {
            let buffer = TextBuffer::from_str(sample);
            let via_str = DocStats::of_str(sample);
            assert_eq!(via_str.bytes, sample.len());
            assert_eq!(
                via_str,
                DocumentBuffer::from_str(sample).stats(),
                "of_str must agree with the buffer path for {sample:?}"
            );
            assert_eq!(via_str.chars, buffer.len_chars());
            assert_eq!(via_str.lines, buffer.line_count());
        }
    }

    #[test]
    fn empty_text_has_one_line() {
        assert_eq!(DocStats::of_str("").lines, 1);
        assert_eq!(DocStats::of_str("word\n").lines, 2);
    }
}
