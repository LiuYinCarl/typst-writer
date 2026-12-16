//! Word-boundary navigation and word counting based on Unicode Annex #29
//! (via the `unicode-segmentation` crate).
//!
//! All functions are total: byte offsets are clamped into range and snapped
//! down to the nearest `char` boundary before use, so no input can cause a
//! panic.

use unicode_segmentation::UnicodeSegmentation;

/// Clamps `byte` into `0..=text.len()` and floors it to a char boundary.
fn snap_to_char_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

/// Byte offset of the word boundary strictly before `byte`.
///
/// Boundaries are the UAX#29 word edges: `0`, the end of every word
/// segment, and `text.len()`. If no boundary lies before `byte`, `0` is
/// returned. Non-boundary offsets are snapped to the containing char first.
pub fn prev_word_boundary(text: &str, byte: usize) -> usize {
    let byte = snap_to_char_boundary(text, byte);
    let mut prev = 0;
    for (start, segment) in text.split_word_bound_indices() {
        let end = start + segment.len();
        if end >= byte {
            break;
        }
        prev = end;
    }
    prev
}

/// Byte offset of the word boundary strictly after `byte`.
///
/// If no boundary lies after `byte` (i.e. `byte` is at or beyond the end of
/// the text), `text.len()` is returned.
pub fn next_word_boundary(text: &str, byte: usize) -> usize {
    let byte = snap_to_char_boundary(text, byte);
    for (start, segment) in text.split_word_bound_indices() {
        let end = start + segment.len();
        if end > byte {
            return end;
        }
    }
    text.len()
}

/// Whether `byte` is a UAX#29 word boundary in `text`.
///
/// `0` and `text.len()` are always boundaries. Out-of-range or mid-char
/// offsets are snapped (and therefore usually boundaries of the surrounding
/// char); callers doing exact checks should validate offsets themselves.
pub fn is_word_boundary(text: &str, byte: usize) -> bool {
    let byte = snap_to_char_boundary(text, byte);
    if byte == 0 || byte == text.len() {
        return true;
    }
    let mut acc = 0;
    for segment in text.split_word_bounds() {
        acc += segment.len();
        if acc >= byte {
            return acc == byte;
        }
    }
    false
}

/// Byte offset of the first `char` of the line containing `byte`.
///
/// Lines are split on `'\n'` only (LSP semantics), so a `'\r'` stays part
/// of its line. The offset of the `'\n'` itself belongs to the line it
/// terminates.
pub fn line_start(text: &str, byte: usize) -> usize {
    let byte = snap_to_char_boundary(text, byte);
    text[..byte].rfind('\n').map_or(0, |i| i + 1)
}

/// Byte offset one past the last `char` of the line containing `byte`,
/// excluding the line's `'\n'`.
pub fn line_end(text: &str, byte: usize) -> usize {
    let byte = snap_to_char_boundary(text, byte);
    text[byte..].find('\n').map_or(text.len(), |i| byte + i)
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
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;

    #[test]
    fn prev_and_next_word_boundaries_ascii() {
        let text = "hello world foo";
        // Boundaries: 0, 5, 6, 11, 12, 15.
        assert_eq!(prev_word_boundary(text, 15), 12);
        assert_eq!(prev_word_boundary(text, 12), 11);
        assert_eq!(prev_word_boundary(text, 6), 5);
        assert_eq!(prev_word_boundary(text, 5), 0);
        assert_eq!(prev_word_boundary(text, 0), 0);
        assert_eq!(next_word_boundary(text, 0), 5);
        assert_eq!(next_word_boundary(text, 5), 6);
        assert_eq!(next_word_boundary(text, 11), 12);
        assert_eq!(next_word_boundary(text, 12), 15);
        assert_eq!(next_word_boundary(text, 15), 15);
    }

    #[test]
    fn prev_and_next_word_boundaries_cjk() {
        // UAX#29 splits ideographs from each other and from latin text.
        let text = "你好world";
        assert_eq!(next_word_boundary(text, 0), 3);
        assert_eq!(next_word_boundary(text, 3), 6);
        assert_eq!(next_word_boundary(text, 6), 11);
        assert_eq!(prev_word_boundary(text, 6), 3);
        assert_eq!(prev_word_boundary(text, 3), 0);
    }

    #[test]
    fn boundaries_snap_mid_char_offsets() {
        let text = "你好";
        // Byte 1 and 2 are inside 你; both snap to 0 before navigation.
        assert_eq!(prev_word_boundary(text, 1), 0);
        assert_eq!(next_word_boundary(text, 1), 3);
        assert_eq!(next_word_boundary(text, 2), 3);
        // Out-of-range offsets clamp to the end.
        assert_eq!(prev_word_boundary(text, 100), 3);
        assert_eq!(next_word_boundary(text, 100), 6);
    }

    #[test]
    fn is_word_boundary_cases() {
        let text = "ab cd";
        assert!(is_word_boundary(text, 0));
        assert!(is_word_boundary(text, 2));
        assert!(is_word_boundary(text, 3));
        assert!(is_word_boundary(text, 5));
        assert!(!is_word_boundary(text, 1));
        assert!(!is_word_boundary(text, 4));
        // Single-word text: only the two ends are boundaries.
        let word = "word";
        assert!(is_word_boundary(word, 0));
        assert!(is_word_boundary(word, 4));
        assert!(!is_word_boundary(word, 1));
    }

    #[test]
    fn line_start_and_end() {
        let text = "ab\ncd\r\nef";
        // Lines: "ab" (0..2), "cd\r" (3..6), "ef" (7..9); the \n at byte 2
        // ends line 0, the \n at byte 6 ends line 1.
        assert_eq!(line_start(text, 0), 0);
        assert_eq!(line_start(text, 1), 0);
        assert_eq!(line_start(text, 2), 0); // the \n itself: still line 0
        assert_eq!(line_start(text, 3), 3);
        assert_eq!(line_start(text, 5), 3);
        assert_eq!(line_start(text, 6), 3); // the second \n: still line 1
        assert_eq!(line_start(text, 7), 7);
        assert_eq!(line_start(text, 8), 7);
        assert_eq!(line_end(text, 0), 2);
        assert_eq!(line_end(text, 3), 6); // excludes the \n, includes the \r
        assert_eq!(line_end(text, 6), 6);
        assert_eq!(line_end(text, 7), 9);
        assert_eq!(line_end(text, 100), 9);
        assert_eq!(line_start(text, 100), 7);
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

    proptest! {
        #[test]
        fn boundary_navigation_matches_boundary_set(
            text in prop::string::string_regex("[ab 你👍,\n]{0,30}").unwrap(),
            byte in 0usize..60,
        ) {
            // The boundary set: 0, the end of every UAX#29 segment, and the
            // text length. prev/next must navigate between adjacent members.
            let mut bounds = vec![0usize];
            for (start, segment) in text.split_word_bound_indices() {
                bounds.push(start + segment.len());
            }

            // Navigation from an arbitrary offset lands within the set and
            // never moves backwards.
            let prev = prev_word_boundary(&text, byte);
            let next = next_word_boundary(&text, byte);
            prop_assert!(bounds.contains(&prev));
            prop_assert!(bounds.contains(&next));
            prop_assert!(prev <= next);

            for pair in bounds.windows(2) {
                prop_assert_eq!(next_word_boundary(&text, pair[0]), pair[1]);
                prop_assert_eq!(prev_word_boundary(&text, pair[1]), pair[0]);
            }
        }

        #[test]
        fn line_start_end_bracket_the_line(
            text in prop::string::string_regex("[ab 你\n]{0,30}").unwrap(),
            byte in 0usize..60,
        ) {
            let start = line_start(&text, byte);
            let end = line_end(&text, byte);
            prop_assert!(start <= end);
            // The text between start and end contains no newline.
            prop_assert!(!text[start..end].contains('\n'));
            // Line edges are fixed points of the same-line navigation.
            prop_assert_eq!(line_start(&text, end), start);
            prop_assert_eq!(line_end(&text, start), end);
        }
    }

    #[test]
    fn snapshot_helper() {
        let text = "a b";
        // Boundaries of "a b" are 0, 1, 2, 3.
        assert_eq!(format!("{:?}", next_word_boundary(text, 0)), "1");
    }
}
