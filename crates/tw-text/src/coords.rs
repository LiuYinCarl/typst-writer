//! Coordinate conversions between byte offsets, UTF-16 code units and
//! line/column positions.
//!
//! Three coordinate systems meet in this editor:
//!
//! - byte offsets into the source text (used by the buffer, by typst
//!   diagnostics and by gpui-component selections),
//! - LSP positions `(line, character)` where `character` counts UTF-16
//!   code units (tinymist hard-codes UTF-16 position encoding),
//! - display line/column for the status bar and diagnostics lists.
//!
//! Every conversion in the codebase between these systems must go through
//! this module. All functions are total: the strict ones return `None`
//! for input that names no real place in the text, and the `_clamped`
//! ones resolve such input to the nearest place that is real.

/// A position measured the way LSP does: zero-based `line` and zero-based
/// `character` counted in UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Pos {
    /// Zero-based line index.
    pub line: u32,
    /// Zero-based column in UTF-16 code units.
    pub character: u32,
}

/// A position with a zero-based byte column within its line, for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCol {
    /// Zero-based line index.
    pub line: u32,
    /// Zero-based column in UTF-8 bytes within the line.
    pub col: u32,
}

/// Byte offset of the start of every line, in order.
///
/// The text is split on `'\n'` only (LSP semantics: `'\r'` stays part of
/// the line content). An empty text has exactly one line.
pub fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(i + 1);
        }
    }
    starts
}

/// Number of lines in the text (at least 1). A trailing `'\n'` starts a
/// new empty final line, matching LSP.
pub fn line_count(text: &str) -> usize {
    if text.is_empty() {
        1
    } else {
        line_starts(text).len()
    }
}

/// Convert an LSP-style UTF-16 position to a byte offset, clamped into
/// `text` the way an editor resolves a position it did not produce -- a
/// server diagnostic, a range that outlived the edit that invalidated it.
/// A line past the end lands on the last line, a column past the end of
/// its line on the end of that line, and a column inside a multi-code-unit
/// scalar on the scalar's start. The result always names a real place in
/// `text`; [`utf16_pos_to_byte`] is the strict form.
pub fn utf16_pos_to_byte_clamped(text: &str, pos: Utf16Pos) -> usize {
    let starts = line_starts(text);
    let line_idx = (pos.line as usize).min(starts.len() - 1);
    let line_start = starts[line_idx];
    let line_end = starts.get(line_idx + 1).copied().unwrap_or(text.len());
    let target = pos.character as usize;
    let mut units = 0;
    for (offset, ch) in text[line_start..line_end].char_indices() {
        if units == target || ch == '\n' {
            return line_start + offset;
        }
        let width = ch.len_utf16();
        if units + width > target {
            // Inside this scalar.
            return line_start + offset;
        }
        units += width;
    }
    line_end
}

/// Convert an LSP-style UTF-16 position to a byte offset.
///
/// Returns `None` when `pos.line` is beyond the last line, or when
/// `pos.character` lands inside a multi-code-unit scalar (e.g. the middle
/// of an emoji surrogate pair) or beyond the end of the line. Position
/// exactly at end of line is valid. The strict answer is the clamped one
/// ([`utf16_pos_to_byte_clamped`]) whenever it leads back to `pos`.
pub fn utf16_pos_to_byte(text: &str, pos: Utf16Pos) -> Option<usize> {
    let byte = utf16_pos_to_byte_clamped(text, pos);
    (byte_to_utf16_pos(text, byte) == Some(pos)).then_some(byte)
}

/// The byte offset nearest to `byte` that is a character boundary of
/// `text`: one past the end pulls back to the end, one inside a multi-byte
/// character to the character's start.
pub fn clamp_byte(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

/// Convert a byte offset to an LSP-style UTF-16 position.
///
/// Returns `None` when `byte` is not on a char boundary or is out of
/// range (`byte > text.len()`).
pub fn byte_to_utf16_pos(text: &str, byte: usize) -> Option<Utf16Pos> {
    if !text.is_char_boundary(byte) {
        return None;
    }
    let mut line: u32 = 0;
    let mut units: u32 = 0;
    for (i, ch) in text.char_indices() {
        if i == byte {
            return Some(Utf16Pos {
                line,
                character: units,
            });
        }
        if ch == '\n' {
            line += 1;
            units = 0;
        } else {
            units += ch.len_utf16() as u32;
        }
    }
    if byte == text.len() {
        return Some(Utf16Pos {
            line,
            character: units,
        });
    }
    None
}

/// Convert a byte offset to an LSP-style UTF-16 position, clamped into
/// `text` (see [`clamp_byte`]): a byte past the end or inside a multi-byte
/// character resolves to the nearest earlier boundary, the way an editor
/// resolves a range that outlived the edit that invalidated it.
/// [`byte_to_utf16_pos`] is the strict form.
pub fn byte_to_utf16_pos_clamped(text: &str, byte: usize) -> Utf16Pos {
    byte_to_utf16_pos(text, clamp_byte(text, byte)).expect("a character boundary always converts")
}

/// Convert a byte offset to a display line/column (byte column).
///
/// Returns `None` when `byte` is not on a char boundary or out of range.
pub fn byte_to_line_col(text: &str, byte: usize) -> Option<LineCol> {
    if !text.is_char_boundary(byte) {
        return None;
    }
    let mut line: u32 = 0;
    let mut col: u32 = 0;
    for (i, ch) in text.char_indices() {
        if i == byte {
            return Some(LineCol { line, col });
        }
        if ch == '\n' {
            line += 1;
            col = 0;
        } else {
            col += ch.len_utf8() as u32;
        }
    }
    if byte == text.len() {
        return Some(LineCol { line, col });
    }
    None
}

/// Convert a flat UTF-16 code unit offset to a byte offset.
///
/// Returns `None` when the offset lands inside a multi-code-unit scalar
/// or exceeds the text's UTF-16 length.
pub fn utf16_offset_to_byte(text: &str, offset: usize) -> Option<usize> {
    let mut units = 0usize;
    for (i, ch) in text.char_indices() {
        if units == offset {
            return Some(i);
        }
        let width = ch.len_utf16();
        if units + width > offset {
            return None;
        }
        units += width;
    }
    if units == offset {
        return Some(text.len());
    }
    None
}

/// Convert a byte offset to a flat UTF-16 code unit offset.
///
/// Returns `None` when `byte` is not on a char boundary or out of range.
pub fn byte_to_utf16_offset(text: &str, byte: usize) -> Option<usize> {
    if !text.is_char_boundary(byte) {
        return None;
    }
    let mut units = 0usize;
    for (i, ch) in text.char_indices() {
        if i == byte {
            return Some(units);
        }
        units += ch.len_utf16();
    }
    if byte == text.len() {
        return Some(units);
    }
    None
}

/// Coordinate conversions on [`TextBuffer`].
///
/// They reuse the `&str` functions above as the single source of truth:
/// conversions that need line splitting materialize the text once and
/// delegate, while flat UTF-16 offsets go through the rope metrics, which
/// count UTF-16 code units identically.
impl crate::buffer::TextBuffer {
    /// Converts a byte offset to a flat UTF-16 code unit offset.
    ///
    /// Returns `None` when `byte` is not on a char boundary or out of range.
    pub fn byte_to_utf16_offset(&self, byte: usize) -> Option<usize> {
        let rope = self.rope();
        if byte > rope.len() || !rope.is_char_boundary(byte) {
            return None;
        }
        Some(rope.byte_to_utf16_idx(byte))
    }

    /// Converts a flat UTF-16 code unit offset to a byte offset.
    ///
    /// Returns `None` when `offset` exceeds the text's UTF-16 length or
    /// lands inside a multi-code-unit scalar (e.g. mid-surrogate pair).
    pub fn utf16_offset_to_byte(&self, offset: usize) -> Option<usize> {
        let rope = self.rope();
        if offset > rope.len_utf16() {
            return None;
        }
        let byte = rope.utf16_to_byte_idx(offset);
        // The rope clamps mid-scalar offsets to a nearby boundary; require
        // an exact roundtrip so only true boundaries convert back.
        if rope.byte_to_utf16_idx(byte) != offset {
            return None;
        }
        Some(byte)
    }

    /// Converts a byte offset to an LSP-style UTF-16 position.
    ///
    /// Returns `None` when `byte` is not on a char boundary or out of range.
    pub fn byte_to_utf16_pos(&self, byte: usize) -> Option<Utf16Pos> {
        let text = self.to_string();
        byte_to_utf16_pos(&text, byte)
    }

    /// Converts an LSP-style UTF-16 position to a byte offset.
    ///
    /// Returns `None` for positions beyond the last line, inside a
    /// multi-code-unit scalar, or past the end of a line.
    pub fn utf16_pos_to_byte(&self, pos: Utf16Pos) -> Option<usize> {
        let text = self.to_string();
        utf16_pos_to_byte(&text, pos)
    }

    /// Converts a byte offset to a display line/column (byte column).
    ///
    /// Returns `None` when `byte` is not on a char boundary or out of range.
    pub fn byte_to_line_col(&self, byte: usize) -> Option<LineCol> {
        let text = self.to_string();
        byte_to_line_col(&text, byte)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;

    #[test]
    fn line_starts_and_count_basics() {
        assert_eq!(line_starts(""), vec![0]);
        assert_eq!(line_count(""), 1);
        assert_eq!(line_starts("a\nb"), vec![0, 2]);
        assert_eq!(line_count("a\nb"), 2);
        assert_eq!(line_starts("a\n"), vec![0, 2]);
        assert_eq!(line_count("a\n"), 2);
        assert_eq!(line_starts("\n"), vec![0, 1]);
        assert_eq!(line_count("\n"), 2);
    }

    #[test]
    fn ascii_positions() {
        let text = "hello\nworld";
        assert_eq!(
            byte_to_utf16_pos(text, 0),
            Some(Utf16Pos {
                line: 0,
                character: 0
            })
        );
        assert_eq!(
            byte_to_utf16_pos(text, 6),
            Some(Utf16Pos {
                line: 1,
                character: 0
            })
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 1,
                    character: 3
                }
            ),
            Some(9)
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 0,
                    character: 5
                }
            ),
            Some(5)
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 2,
                    character: 0
                }
            ),
            None
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 0,
                    character: 6
                }
            ),
            None
        );
    }

    fn pos(line: u32, character: u32) -> Utf16Pos {
        Utf16Pos { line, character }
    }

    #[test]
    fn clamped_position_resolves_to_the_nearest_real_place() {
        // 你 and 好 take 3 bytes and 1 UTF-16 unit each, the emoji 4 bytes
        // and 2 units; line 1 is "ab".
        let text = "你好👍\nab";
        // Positions that exist convert exactly like the strict form.
        for (position, byte) in [
            (pos(0, 0), 0),
            (pos(0, 2), 6),
            (pos(0, 4), 10),
            (pos(1, 0), 11),
            (pos(1, 2), 13),
        ] {
            assert_eq!(utf16_pos_to_byte_clamped(text, position), byte);
            assert_eq!(utf16_pos_to_byte(text, position), Some(byte));
        }
        // Inside the surrogate pair: the emoji's first unit.
        assert_eq!(utf16_pos_to_byte_clamped(text, pos(0, 3)), 6);
        // Past the end of the line: its end, before the line break.
        assert_eq!(utf16_pos_to_byte_clamped(text, pos(0, 7)), 10);
        // Past the end of the last line: the end of the text.
        assert_eq!(utf16_pos_to_byte_clamped(text, pos(1, 9)), 13);
        // Past the last line: the last line, with its column clamped too.
        assert_eq!(utf16_pos_to_byte_clamped(text, pos(7, 1)), 12);
        assert_eq!(utf16_pos_to_byte_clamped(text, pos(u32::MAX, u32::MAX)), 13);
        // An empty text has one position.
        assert_eq!(utf16_pos_to_byte_clamped("", pos(3, 5)), 0);
        // A trailing line break starts an empty last line, as in LSP.
        assert_eq!(utf16_pos_to_byte_clamped("a\n", pos(0, 9)), 1);
        assert_eq!(utf16_pos_to_byte_clamped("a\n", pos(9, 3)), 2);
    }

    #[test]
    fn clamped_byte_lands_on_a_character_boundary() {
        let text = "你好👍\nab";
        for (byte, boundary) in [
            (0, 0),
            (7, 6),
            (10, 10),
            (11, 11),
            (12, 12),
            (14, 13),
            (usize::MAX, 13),
        ] {
            assert_eq!(clamp_byte(text, byte), boundary);
            assert_eq!(
                byte_to_utf16_pos_clamped(text, byte),
                byte_to_utf16_pos(text, boundary).unwrap()
            );
        }
    }

    proptest! {
        #[test]
        fn clamped_position_always_names_a_real_place(
            text in prop::string::string_regex("[你好👍a\n]{0,20}").unwrap(),
            line in 0u32..8,
            character in 0u32..8,
        ) {
            let byte = utf16_pos_to_byte_clamped(&text, pos(line, character));
            prop_assert!(text.is_char_boundary(byte));
            prop_assert_eq!(utf16_pos_to_byte(&text, byte_to_utf16_pos(&text, byte).unwrap()), Some(byte));
        }

        #[test]
        fn strict_position_is_the_clamped_one_that_leads_back(
            text in prop::string::string_regex("[你好👍a\n]{0,20}").unwrap(),
            line in 0u32..8,
            character in 0u32..8,
        ) {
            let position = pos(line, character);
            let strict = utf16_pos_to_byte(&text, position);
            if let Some(byte) = strict {
                // A strict answer leads back to where it came from.
                prop_assert_eq!(byte_to_utf16_pos(&text, byte), Some(position));
            } else {
                // Clamping repairs a rejected position into a different,
                // real one.
                let clamped = utf16_pos_to_byte_clamped(&text, position);
                let repaired = byte_to_utf16_pos(&text, clamped).unwrap();
                prop_assert_ne!(repaired, position);
                prop_assert_eq!(utf16_pos_to_byte(&text, repaired), Some(clamped));
            }
        }
    }

    #[test]
    fn cjk_one_utf16_unit_per_char() {
        // Each CJK char: 3 UTF-8 bytes, 1 UTF-16 code unit.
        let text = "你好\n世界";
        assert_eq!(
            byte_to_utf16_pos(text, 3),
            Some(Utf16Pos {
                line: 0,
                character: 1
            })
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 0,
                    character: 2
                }
            ),
            Some(6)
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 1,
                    character: 1
                }
            ),
            Some(10)
        );
        // Middle of a char is invalid.
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 0,
                    character: 0
                }
            ),
            Some(0)
        );
    }

    #[test]
    fn emoji_two_utf16_units_per_char() {
        // Emoji: 4 UTF-8 bytes, 2 UTF-16 code units (surrogate pair).
        let text = "a👍b";
        // byte 1..5 is the emoji; its UTF-16 units are 1 and 2.
        assert_eq!(byte_to_utf16_offset(text, 1), Some(1));
        assert_eq!(byte_to_utf16_offset(text, 5), Some(3));
        assert_eq!(utf16_offset_to_byte(text, 3), Some(5));
        // Inside the surrogate pair: invalid.
        assert_eq!(utf16_offset_to_byte(text, 2), None);
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 0,
                    character: 2
                }
            ),
            None
        );
        // End of text with character == 4 is valid (after emoji + b).
        assert_eq!(
            byte_to_utf16_pos(text, 6),
            Some(Utf16Pos {
                line: 0,
                character: 4
            })
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 0,
                    character: 4
                }
            ),
            Some(6)
        );
    }

    #[test]
    fn invalid_bytes_rejected() {
        let text = "a👍b";
        assert_eq!(byte_to_utf16_pos(text, 2), None); // mid-emoji
        assert_eq!(byte_to_utf16_pos(text, 7), None); // out of range
        assert_eq!(byte_to_line_col(text, 2), None);
        assert_eq!(byte_to_utf16_offset(text, 7), None);
    }

    #[test]
    fn line_col_display() {
        let text = "你👍\nx";
        assert_eq!(byte_to_line_col(text, 0), Some(LineCol { line: 0, col: 0 }));
        assert_eq!(byte_to_line_col(text, 3), Some(LineCol { line: 0, col: 3 }));
        assert_eq!(byte_to_line_col(text, 7), Some(LineCol { line: 0, col: 7 }));
        assert_eq!(byte_to_line_col(text, 8), Some(LineCol { line: 1, col: 0 }));
    }

    #[test]
    fn end_of_text_positions() {
        // Trailing newline: the final empty line exists.
        let text = "ab\n";
        assert_eq!(
            byte_to_utf16_pos(text, 3),
            Some(Utf16Pos {
                line: 1,
                character: 0
            })
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 1,
                    character: 0
                }
            ),
            Some(3)
        );
        assert_eq!(
            utf16_pos_to_byte(
                text,
                Utf16Pos {
                    line: 1,
                    character: 1
                }
            ),
            None
        );
        // Empty text: only (0,0).
        assert_eq!(
            byte_to_utf16_pos("", 0),
            Some(Utf16Pos {
                line: 0,
                character: 0
            })
        );
        assert_eq!(
            utf16_pos_to_byte(
                "",
                Utf16Pos {
                    line: 0,
                    character: 0
                }
            ),
            Some(0)
        );
        assert_eq!(
            utf16_pos_to_byte(
                "",
                Utf16Pos {
                    line: 0,
                    character: 1
                }
            ),
            None
        );
    }

    #[test]
    fn cr_stays_in_line_content() {
        // LSP: \r is regular line content; only \n splits lines.
        let text = "a\r\nb";
        assert_eq!(
            byte_to_utf16_pos(text, 2),
            Some(Utf16Pos {
                line: 0,
                character: 2
            })
        );
        assert_eq!(
            byte_to_utf16_pos(text, 3),
            Some(Utf16Pos {
                line: 1,
                character: 0
            })
        );
    }

    proptest! {
        #[test]
        fn utf16_offset_roundtrip(text in prop::string::string_regex(".{0,40}").unwrap()) {
            let boundaries: Vec<usize> = std::iter::once(0)
                .chain(text.char_indices().map(|(i, _)| i))
                .chain(std::iter::once(text.len()))
                .collect();
            for &b in &boundaries {
                let off = byte_to_utf16_offset(&text, b).unwrap();
                prop_assert_eq!(Some(b), utf16_offset_to_byte(&text, off));
                let pos = byte_to_utf16_pos(&text, b).unwrap();
                prop_assert_eq!(Some(b), utf16_pos_to_byte(&text, pos));
            }
        }

        #[test]
        fn invalid_positions_never_panic(
            text in prop::string::string_regex(".{0,40}").unwrap(),
            byte in 0usize..200,
            line in 0u32..200,
            character in 0u32..200,
        ) {
            let _ = utf16_pos_to_byte(&text, Utf16Pos { line, character });
            let _ = byte_to_utf16_pos(&text, byte);
            let _ = byte_to_line_col(&text, byte);
            let _ = utf16_offset_to_byte(&text, byte);
            let _ = byte_to_utf16_offset(&text, byte);
        }

        #[test]
        fn line_count_matches_line_starts(text in prop::string::string_regex("a\nb\n.{0,10}").unwrap()) {
            prop_assert_eq!(line_count(&text), line_starts(&text).len());
        }
    }

    // Keep pretty_assertions referenced so the dev-dependency stays used.
    #[test]
    fn snapshot_helper() {
        let text = "ab";
        assert_eq!(
            format!("{:?}", byte_to_utf16_pos(text, 1)),
            "Some(Utf16Pos { line: 0, character: 1 })"
        );
    }

    #[test]
    fn buffer_utf16_offset_conversions() {
        // a(1 byte, 1 unit) 你(3 bytes, 1 unit) 👍(4 bytes, 2 units) b(1 byte, 1 unit):
        // len 9 bytes, 5 utf16 units.
        let buf = crate::buffer::TextBuffer::from_str("a你👍b");
        assert_eq!(buf.byte_to_utf16_offset(0), Some(0));
        assert_eq!(buf.byte_to_utf16_offset(1), Some(1));
        assert_eq!(buf.byte_to_utf16_offset(4), Some(2));
        assert_eq!(buf.byte_to_utf16_offset(8), Some(4));
        assert_eq!(buf.byte_to_utf16_offset(9), Some(5));
        assert_eq!(buf.byte_to_utf16_offset(10), None);
        assert_eq!(buf.byte_to_utf16_offset(2), None); // mid-char

        assert_eq!(buf.utf16_offset_to_byte(0), Some(0));
        assert_eq!(buf.utf16_offset_to_byte(1), Some(1));
        assert_eq!(buf.utf16_offset_to_byte(2), Some(4));
        assert_eq!(buf.utf16_offset_to_byte(3), None); // mid surrogate pair
        assert_eq!(buf.utf16_offset_to_byte(4), Some(8));
        assert_eq!(buf.utf16_offset_to_byte(5), Some(9));
        assert_eq!(buf.utf16_offset_to_byte(6), None); // beyond utf16 length
    }

    #[test]
    fn buffer_pos_and_line_col_conversions() {
        let buf = crate::buffer::TextBuffer::from_str("你好\nx👍");
        assert_eq!(
            buf.byte_to_utf16_pos(3),
            Some(Utf16Pos {
                line: 0,
                character: 1
            })
        );
        assert_eq!(
            buf.byte_to_utf16_pos(7),
            Some(Utf16Pos {
                line: 1,
                character: 0
            })
        );
        assert_eq!(
            buf.utf16_pos_to_byte(Utf16Pos {
                line: 1,
                character: 0
            }),
            Some(7)
        );
        assert_eq!(
            buf.utf16_pos_to_byte(Utf16Pos {
                line: 2,
                character: 0
            }),
            None
        );
        assert_eq!(buf.byte_to_line_col(3), Some(LineCol { line: 0, col: 3 }));
        assert_eq!(buf.byte_to_line_col(8), Some(LineCol { line: 1, col: 1 }));
        assert_eq!(buf.byte_to_line_col(4), None); // mid-char
        // Line count agrees between buffer and &str helper.
        assert_eq!(buf.line_count(), line_count("你好\nx👍"));
    }

    proptest! {
        #[test]
        fn buffer_coordinate_roundtrip(
            text in prop::string::string_regex("[你好世界👍🎉abc\n]{0,30}").unwrap(),
        ) {
            let buf = crate::buffer::TextBuffer::from_str(&text);
            for (byte, _) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
                let utf16 = buf.byte_to_utf16_offset(byte).unwrap();
                prop_assert_eq!(buf.utf16_offset_to_byte(utf16), Some(byte));
                let pos = buf.byte_to_utf16_pos(byte).unwrap();
                prop_assert_eq!(buf.utf16_pos_to_byte(pos), Some(byte));
                let lc = buf.byte_to_line_col(byte).unwrap();
                prop_assert_eq!(byte_to_line_col(&text, byte), Some(lc));
            }
        }
    }
}
