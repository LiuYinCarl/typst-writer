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
//!
//! Lines follow the LSP text-document model with all three common line
//! terminators recognized: `\n`, `\r\n` and a lone `\r`. A line's content
//! never includes its terminator, and a trailing terminator starts a final
//! empty line. Byte offsets strictly inside a `\r\n` pair do not name an LSP
//! position: the strict conversions reject them and the clamped ones resolve
//! them to the end of the line before the terminator.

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

/// One line of text, split with LSP's EOL-aware line model.
///
/// `content` excludes the terminator and `eol` is exactly the terminator
/// (`"\n"`, `"\r\n"`, `"\r"`, or `""` for the final line without one), so
/// line transforms can re-emit the original bytes unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line<'a> {
    /// Byte offset where the line starts.
    pub start: usize,
    /// Line content without its terminator.
    pub content: &'a str,
    /// The line terminator, or `""` for a final line without one.
    pub eol: &'a str,
}

impl Line<'_> {
    /// Byte offset one past the line content (the start of `eol`).
    pub fn content_end(&self) -> usize {
        self.start + self.content.len()
    }

    /// Byte offset one past the whole line, terminator included.
    pub fn end(&self) -> usize {
        self.content_end() + self.eol.len()
    }

    /// Byte range of the line content, excluding the terminator.
    pub fn content_range(&self) -> std::ops::Range<usize> {
        self.start..self.content_end()
    }
}

/// Iterator over the lines of a text, and the single implementation of the
/// EOL-aware line model shared by every line consumer.
#[derive(Debug, Clone)]
pub struct Lines<'a> {
    text: &'a str,
    offset: usize,
    done: bool,
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        if self.done {
            return None;
        }
        let rest = &self.text[self.offset..];
        let Some(index) = rest.find(['\r', '\n']) else {
            let line = Line {
                start: self.offset,
                content: rest,
                eol: "",
            };
            self.offset = self.text.len();
            self.done = true;
            return Some(line);
        };
        let content = &rest[..index];
        let after = &rest[index..];
        let eol = if after.starts_with("\r\n") {
            "\r\n"
        } else {
            &after[..1]
        };
        let line = Line {
            start: self.offset,
            content,
            eol,
        };
        self.offset += index + eol.len();
        Some(line)
    }
}

/// Iterate over the lines of `text` using the EOL-aware line model above.
///
/// An empty text yields one empty line, and a text ending in a terminator
/// yields a final empty line after it.
pub fn lines(text: &str) -> Lines<'_> {
    Lines {
        text,
        offset: 0,
        done: false,
    }
}

/// Byte offset of the start of every line, in order.
///
/// Lines end at `\n`, `\r\n` or a lone `\r`; the terminator is not part of
/// the next line's start. An empty text has exactly one line.
pub fn line_starts(text: &str) -> Vec<usize> {
    lines(text).map(|line| line.start).collect()
}

/// Number of lines in the text (at least 1), counted directly from the line
/// terminators without materializing the line-start vector. A trailing
/// terminator starts a new empty final line.
pub fn line_count(text: &str) -> usize {
    lines(text).count()
}

/// Convert an LSP-style UTF-16 position to a byte offset, clamped into
/// `text` the way an editor resolves a position it did not produce -- a
/// server diagnostic, a range that outlived the edit that invalidated it.
/// A line past the end lands on the last line, a column past the end of
/// its line on the end of that line, and a column inside a multi-code-unit
/// scalar on the scalar's start. The result always names a real place in
/// `text`; [`utf16_pos_to_byte`] is the strict form.
pub fn utf16_pos_to_byte_clamped(text: &str, pos: Utf16Pos) -> usize {
    let mut chosen = None;
    let mut last = None;
    for (index, line) in lines(text).enumerate() {
        last = Some(line);
        if index == pos.line as usize {
            chosen = Some(line);
            break;
        }
    }
    let line = chosen.or(last).expect("the line iterator is never empty");
    let target = pos.character as usize;
    let mut units = 0;
    for (offset, ch) in line.content.char_indices() {
        if units == target {
            return line.start + offset;
        }
        let width = ch.len_utf16();
        if units + width > target {
            // Inside this scalar.
            return line.start + offset;
        }
        units += width;
    }
    line.content_end()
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
    // An offset between the two bytes of `\r\n` is not a position in the
    // line model; pull it back to the end of the line content.
    for line in lines(text) {
        if byte > line.content_end() && byte < line.end() {
            return line.content_end();
        }
        if byte <= line.end() {
            break;
        }
    }
    byte
}

/// The editor-facing LSP position type ([`Utf16Pos`]) and the protocol
/// type ([`lsp_types::Position`]) carry identical fields; the conversions
/// between them live here so no other crate hand-copies the fields.
impl From<Utf16Pos> for lsp_types::Position {
    fn from(pos: Utf16Pos) -> Self {
        lsp_types::Position::new(pos.line, pos.character)
    }
}

impl From<lsp_types::Position> for Utf16Pos {
    fn from(pos: lsp_types::Position) -> Self {
        Utf16Pos {
            line: pos.line,
            character: pos.character,
        }
    }
}

/// Whether `range` names a valid span of `text`: bounded by the text and
/// with both ends on char boundaries. Transforms accept arbitrary editor
/// state and treat an invalid range as a no-op instead of panicking, so
/// they share this one validation as the contract.
pub fn is_valid_range(text: &str, range: std::ops::Range<usize>) -> bool {
    range.start <= range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end)
}

/// Convert a byte offset to an LSP-style UTF-16 position.
///
/// Returns `None` when `byte` is not on a char boundary or is out of
/// range (`byte > text.len()`).
pub fn byte_to_utf16_pos(text: &str, byte: usize) -> Option<Utf16Pos> {
    if byte > text.len() || !text.is_char_boundary(byte) {
        return None;
    }
    for (index, line) in lines(text).enumerate() {
        let content_end = line.content_end();
        if byte >= line.start && byte <= content_end {
            let units = line.content[..byte - line.start]
                .chars()
                .map(|ch| ch.len_utf16() as u32)
                .sum();
            return Some(Utf16Pos {
                line: index as u32,
                character: units,
            });
        }
        if byte > content_end && byte < line.end() {
            // Strictly inside a `\r\n` terminator: no LSP position names it.
            return None;
        }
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
    if byte > text.len() || !text.is_char_boundary(byte) {
        return None;
    }
    for (index, line) in lines(text).enumerate() {
        let content_end = line.content_end();
        if byte >= line.start && byte <= content_end {
            return Some(LineCol {
                line: index as u32,
                col: (byte - line.start) as u32,
            });
        }
        if byte > content_end && byte < line.end() {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;

    #[test]
    fn utf16_pos_roundtrips_through_the_lsp_type() {
        let pos = Utf16Pos {
            line: 3,
            character: 7,
        };
        let lsp: lsp_types::Position = pos.into();
        assert_eq!((lsp.line, lsp.character), (3, 7));
        let back: Utf16Pos = lsp.into();
        assert_eq!(back, pos);
    }

    #[test]
    fn valid_range_bounded_and_char_aligned() {
        let text = "你a👍b";
        assert!(is_valid_range(text, 0..0));
        assert!(is_valid_range(text, 0..text.len()));
        assert!(is_valid_range(text, 3..4));
        // End-exclusive bound equals len is fine.
        assert!(is_valid_range(text, text.len()..text.len()));
        // Out of bounds.
        assert!(!is_valid_range(text, 0..text.len() + 1));
        // Inverted (built at runtime; a literal `3..1` trips the
        // reversed_empty_ranges lint).
        let forward = 1..3;
        assert!(!is_valid_range(text, forward.end..forward.start));
        // Mid-char boundaries (each CJK char is 3 bytes, the emoji 4).
        assert!(!is_valid_range(text, 1..3));
        assert!(!is_valid_range(text, 0..2));
        // Empty text: only the empty range at 0.
        assert!(is_valid_range("", 0..0));
        assert!(!is_valid_range("", 0..1));
    }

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
        // CRLF and lone CR are terminators too, and never start a line.
        assert_eq!(line_starts("a\r\nb\rc"), vec![0, 3, 5]);
        assert_eq!(line_count("a\r\nb\rc"), 3);
        assert_eq!(line_starts("a\r\n"), vec![0, 3]);
        assert_eq!(line_count("a\r\n"), 2);
        assert_eq!(line_starts("a\r"), vec![0, 2]);
        assert_eq!(line_count("a\r"), 2);
    }

    #[test]
    fn lines_expose_content_and_terminator_bytes() {
        let text = "a\r\nb\rc\nd";
        let parsed: Vec<_> = lines(text).collect();
        assert_eq!(parsed.len(), 4);
        assert_eq!(
            (parsed[0].start, parsed[0].content, parsed[0].eol),
            (0, "a", "\r\n")
        );
        assert_eq!(
            (parsed[1].start, parsed[1].content, parsed[1].eol),
            (3, "b", "\r")
        );
        assert_eq!(
            (parsed[2].start, parsed[2].content, parsed[2].eol),
            (5, "c", "\n")
        );
        assert_eq!(
            (parsed[3].start, parsed[3].content, parsed[3].eol),
            (7, "d", "")
        );
        assert_eq!(parsed[0].content_range(), 0..1);
        assert_eq!(parsed[0].end(), 3);
        let trailing: Vec<_> = lines("a\r\n").collect();
        assert_eq!(trailing.len(), 2);
        assert_eq!(
            (trailing[1].start, trailing[1].content, trailing[1].eol),
            (3, "", "")
        );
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
            text in prop::string::string_regex("[你好👍a\r\n]{0,20}").unwrap(),
            line in 0u32..8,
            character in 0u32..8,
        ) {
            let byte = utf16_pos_to_byte_clamped(&text, pos(line, character));
            prop_assert!(text.is_char_boundary(byte));
            prop_assert_eq!(utf16_pos_to_byte(&text, byte_to_utf16_pos(&text, byte).unwrap()), Some(byte));
        }

        #[test]
        fn strict_position_is_the_clamped_one_that_leads_back(
            text in prop::string::string_regex("[你好👍a\r\n]{0,20}").unwrap(),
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
        // Inside the surrogate pair: invalid.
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
    fn crlf_and_cr_are_line_terminators() {
        let text = "a\r\nb";
        // The line end is before the terminator; the first byte of `\r\n`
        // and the start of the next line convert, the byte between them does
        // not name a position.
        assert_eq!(byte_to_utf16_pos(text, 1), Some(pos(0, 1)));
        assert_eq!(
            byte_to_utf16_pos(text, 2),
            None,
            "the byte between \\r and \\n names no LSP position"
        );
        assert_eq!(byte_to_utf16_pos(text, 3), Some(pos(1, 0)));
        assert_eq!(utf16_pos_to_byte(text, pos(0, 1)), Some(1));
        assert_eq!(utf16_pos_to_byte(text, pos(0, 2)), None);
        assert_eq!(utf16_pos_to_byte(text, pos(1, 0)), Some(3));
        // Clamping an offset inside `\r\n` lands on the line end.
        assert_eq!(clamp_byte(text, 2), 1);
        assert_eq!(byte_to_utf16_pos_clamped(text, 2), pos(0, 1));
        // Clamping a column past the end of a CRLF line lands before `\r`.
        assert_eq!(utf16_pos_to_byte_clamped(text, pos(0, 9)), 1);
        // A lone CR splits lines the same way.
        let cr = "a\rb";
        assert_eq!(line_starts(cr), vec![0, 2]);
        assert_eq!(byte_to_utf16_pos(cr, 1), Some(pos(0, 1)));
        assert_eq!(byte_to_utf16_pos(cr, 2), Some(pos(1, 0)));
        assert_eq!(utf16_pos_to_byte(cr, pos(0, 1)), Some(1));
        assert_eq!(utf16_pos_to_byte(cr, pos(1, 0)), Some(2));
    }

    proptest! {
        #[test]
        fn utf16_pos_roundtrip(text in prop::string::string_regex("(?s).{0,40}").unwrap()) {
            let boundaries: Vec<usize> = std::iter::once(0)
                .chain(text.char_indices().map(|(i, _)| i))
                .chain(std::iter::once(text.len()))
                .collect();
            for &b in &boundaries {
                match byte_to_utf16_pos(&text, b) {
                    Some(pos) => prop_assert_eq!(Some(b), utf16_pos_to_byte(&text, pos)),
                    None => {
                        // Only the byte between `\r` and `\n` may be
                        // unrepresentable, and clamping maps it to the line end.
                        prop_assert_eq!(text.as_bytes().get(b - 1), Some(&b'\r'));
                        prop_assert_eq!(text.as_bytes().get(b), Some(&b'\n'));
                        let clamped = clamp_byte(&text, b);
                        prop_assert_eq!(byte_to_utf16_pos(&text, clamped).is_some(), true);
                        prop_assert!(clamped < b);
                    }
                }
            }
        }

        #[test]
        fn invalid_positions_never_panic(
            text in prop::string::string_regex("(?s).{0,40}").unwrap(),
            byte in 0usize..200,
            line in 0u32..200,
            character in 0u32..200,
        ) {
            let _ = utf16_pos_to_byte(&text, Utf16Pos { line, character });
            let _ = byte_to_utf16_pos(&text, byte);
            let _ = byte_to_line_col(&text, byte);
        }

        #[test]
        fn line_count_matches_line_starts(
            text in prop::string::string_regex("(?s)(a\r\nb\rc\n|\r\n|\n){0,10}").unwrap()
        ) {
            prop_assert_eq!(line_count(&text), line_starts(&text).len());
        }

        #[test]
        fn lsp_positions_never_land_inside_a_line_terminator(
            text in prop::string::string_regex("[a\r\n]{0,30}").unwrap(),
            line in 0u32..8,
            character in 0u32..8,
        ) {
            let byte = utf16_pos_to_byte_clamped(&text, pos(line, character));
            let previous_is_cr = byte > 0 && text.as_bytes()[byte - 1] == b'\r';
            let current_is_lf = text.as_bytes().get(byte) == Some(&b'\n');
            prop_assert!(!(previous_is_cr && current_is_lf));
            let position = byte_to_utf16_pos_clamped(&text, byte);
            let back = utf16_pos_to_byte(&text, position);
            prop_assert_eq!(back, Some(byte));
        }
    }
}
