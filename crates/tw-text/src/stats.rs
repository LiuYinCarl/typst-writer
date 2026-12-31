//! Aggregate document statistics for the status bar.
//!
//! [`DocStats::of_str`] scans the text in place. Stats are recomputed on
//! every edit, so the entry point deliberately avoids materializing any
//! intermediate structure beyond the text the caller already holds.

use crate::coords;
use unicode_segmentation::UnicodeSegmentation;

/// Aggregate statistics over the whole document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocStats {
    /// Length in UTF-8 bytes.
    pub bytes: usize,
    /// Number of `char`s (Unicode scalar values).
    pub chars: usize,
    /// Word count per the rules of [`count_words`]: CJK (unified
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
            words: count_words(text),
            lines: coords::line_count(text),
        }
    }
}

/// Counts words in `text` for the document statistics view.
///
/// Counting rules:
///
/// - Word candidates come from UAX#29 (`unicode_words`), which already
///   excludes pure whitespace and punctuation segments.
/// - Every `char` of CJK text counts as one word on its own: unified
///   ideographs, hiragana, katakana and hangul. This also splits katakana
///   runs that UAX#29 keeps as a single segment.
/// - Everything else counts as one word per UAX#29 word.
///
/// For example `"你好 world abc"` counts as 4 words and `"hello, world!"`
/// as 2.
pub fn count_words(text: &str) -> usize {
    text.unicode_words()
        .map(|word| {
            if word.chars().all(is_cjk_single_char_word) {
                word.chars().count()
            } else {
                1
            }
        })
        .sum()
}

/// Whether `ch` is a CJK `char` that is counted as one word per character.
fn is_cjk_single_char_word(ch: char) -> bool {
    matches!(
        ch,
        // CJK unified ideographs (incl. extension A and compatibility forms).
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            // CJK unified ideographs extensions B..F (plane 2).
            | '\u{20000}'..='\u{2FA1F}'
            // Hiragana and katakana (incl. phonetic extensions).
            | '\u{3040}'..='\u{309F}'
            | '\u{30A0}'..='\u{30FF}'
            | '\u{31F0}'..='\u{31FF}'
            // Hangul jamo and syllables.
            | '\u{1100}'..='\u{11FF}'
            | '\u{AC00}'..='\u{D7AF}'
    )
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

    #[test]
    fn count_words_rules() {
        assert_eq!(count_words(""), 0);
        assert_eq!(count_words("   "), 0);
        assert_eq!(count_words("你好 world abc"), 4);
        assert_eq!(count_words("hello, world!"), 2);
        // Katakana: UAX#29 keeps the run as one segment, the rule splits it.
        assert_eq!(count_words("カタカナ"), 4);
        // Hiragana already splits per char under UAX#29.
        assert_eq!(count_words("かな"), 2);
        // Hangul syllables count per char.
        assert_eq!(count_words("한국어"), 3);
        // Mixed script: 中 文 と english.
        assert_eq!(count_words("中文とenglish"), 4);
    }
}
