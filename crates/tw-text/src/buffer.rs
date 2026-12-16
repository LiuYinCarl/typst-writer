//! Rope-backed text buffer.
//!
//! [`TextBuffer`] wraps a [`ropey::Rope`] and exposes a small editing API
//! that is total: every offset is validated before use and invalid input is
//! reported as a [`TextError`] instead of panicking. Byte offsets into a
//! `TextBuffer` always refer to `char` boundaries, which keeps them
//! interchangeable with the coordinate conversions in [`crate::coords`].

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use ropey::Rope;

use crate::coords;

/// Error returned by [`TextBuffer`] editing operations.
///
/// All variants carry the offending offsets so callers can report precise
/// diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TextError {
    /// A byte offset landed inside a multi-byte `char`.
    #[error("byte offset {offset} is not on a char boundary")]
    NotCharBoundary {
        /// The offending byte offset.
        offset: usize,
    },
    /// A byte offset exceeded the end of the buffer.
    #[error("byte offset {offset} is out of bounds (buffer length is {len})")]
    OutOfBounds {
        /// The offending byte offset.
        offset: usize,
        /// The buffer length in bytes at the time of the call.
        len: usize,
    },
    /// A range was inverted (`start > end`).
    #[error("invalid byte range {start}..{end}: end is before start")]
    InvalidRange {
        /// Range start.
        start: usize,
        /// Range end.
        end: usize,
    },
    /// An internal rope operation failed after validation.
    ///
    /// With complete validation performed by `TextBuffer` this variant is
    /// unreachable in practice; it exists so no code path can panic.
    #[error("rope operation failed: {0}")]
    Rope(#[from] ropey::Error),
}

/// A text buffer backed by a rope, the storage layer for all documents.
///
/// Offsets are byte offsets into UTF-8 text and must lie on `char`
/// boundaries. For coordinate conversions see the methods defined in
/// [`crate::coords`].
#[derive(Debug, Default)]
pub struct TextBuffer {
    rope: Rope,
}

impl TextBuffer {
    /// Creates an empty buffer.
    pub fn new() -> Self {
        Self { rope: Rope::new() }
    }

    /// Creates a buffer holding `text`.
    ///
    /// This inherent constructor is infallible, unlike [`std::str::FromStr`]
    /// which cannot express that here; the lint is silenced deliberately.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
        }
    }

    /// Length in bytes (UTF-8 encoded size of the whole text).
    pub fn len_bytes(&self) -> usize {
        self.rope.len()
    }

    /// Length in `char`s (Unicode scalar values).
    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// Length in UTF-16 code units, the LSP position encoding.
    pub fn len_utf16_units(&self) -> usize {
        self.rope.len_utf16()
    }

    /// Returns `true` when the buffer holds no text.
    pub fn is_empty(&self) -> bool {
        self.rope.len() == 0
    }

    /// Number of lines (at least 1), following the LSP convention used by
    /// [`coords::line_count`](crate::coords::line_count): lines split on
    /// `'\n'` only and a trailing `'\n'` starts a final empty line.
    pub fn line_count(&self) -> usize {
        if self.rope.len() == 0 {
            1
        } else {
            1 + self.rope.bytes().filter(|&b| b == b'\n').count()
        }
    }

    /// Content of `line` without its trailing `'\n'`.
    ///
    /// Matching the LSP line model, a `'\r'` before the `'\n'` remains part
    /// of the line content. Line indices beyond the last line return `None`.
    pub fn line_str(&self, line: usize) -> Option<String> {
        let text = self.to_string();
        let starts = coords::line_starts(&text);
        let start = *starts.get(line)?;
        let end = match starts.get(line + 1) {
            Some(&next_start) => next_start - 1, // position of the '\n'
            None => text.len(),
        };
        Some(text[start..end].to_owned())
    }

    /// Inserts `text` at byte offset `byte`.
    ///
    /// The offset must be a `char` boundary within `0..=len_bytes()`.
    /// Inserting the empty string is allowed at any valid offset.
    pub fn insert(&mut self, byte: usize, text: &str) -> Result<(), TextError> {
        let len = self.rope.len();
        if byte > len {
            return Err(TextError::OutOfBounds { offset: byte, len });
        }
        if !self.rope.is_char_boundary(byte) {
            return Err(TextError::NotCharBoundary { offset: byte });
        }
        self.rope.try_insert(byte, text).map_err(TextError::Rope)
    }

    /// Deletes `range` and returns the removed text.
    ///
    /// Both range ends must be `char` boundaries within `0..=len_bytes()`
    /// and `start <= end`. Deleting an empty range removes nothing and
    /// returns the empty string.
    pub fn delete(&mut self, range: Range<usize>) -> Result<String, TextError> {
        self.check_range(&range)?;
        let removed = self.slice_unchecked(range.clone());
        self.rope
            .try_remove(range)
            .map_err(TextError::Rope)
            .map(|()| removed)
    }

    /// Replaces `range` with `text`.
    ///
    /// Equivalent to [`delete`](TextBuffer::delete) followed by
    /// [`insert`](TextBuffer::insert) at `range.start`; on error the buffer
    /// is left untouched.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), TextError> {
        self.delete(range.clone())?;
        self.insert(range.start, text)
    }

    /// Returns the text in `range`, or `None` if the range is not a valid
    /// char-boundary range within the buffer.
    pub fn slice_str(&self, range: Range<usize>) -> Option<String> {
        self.check_range(&range).ok()?;
        Some(self.slice_unchecked(range))
    }

    /// Direct read-only access to the underlying rope.
    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Validates that `range` is within bounds and on char boundaries.
    ///
    /// Bounds are checked before boundaries because the rope's boundary
    /// query panics on out-of-range offsets.
    fn check_range(&self, range: &Range<usize>) -> Result<(), TextError> {
        let len = self.rope.len();
        if range.start > range.end {
            return Err(TextError::InvalidRange {
                start: range.start,
                end: range.end,
            });
        }
        if range.end > len {
            return Err(TextError::OutOfBounds {
                offset: range.end,
                len,
            });
        }
        if !self.rope.is_char_boundary(range.start) {
            return Err(TextError::NotCharBoundary {
                offset: range.start,
            });
        }
        if !self.rope.is_char_boundary(range.end) {
            return Err(TextError::NotCharBoundary { offset: range.end });
        }
        Ok(())
    }

    /// Extracts `range` as an owned string. The range must already be
    /// validated; `try_slice` keeps this path panic-free regardless.
    fn slice_unchecked(&self, range: Range<usize>) -> String {
        match self.rope.try_slice(range) {
            Ok(slice) => Cow::from(slice).into_owned(),
            Err(_) => String::new(),
        }
    }
}

impl fmt::Display for TextBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.rope.chunks() {
            f.write_str(chunk)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn new_buffer_is_empty() {
        let buf = TextBuffer::new();
        assert_eq!(buf.len_bytes(), 0);
        assert_eq!(buf.len_chars(), 0);
        assert_eq!(buf.len_utf16_units(), 0);
        assert!(buf.is_empty());
        assert_eq!(buf.line_count(), 1);
        assert_eq!(buf.to_string(), "");
    }

    #[test]
    fn from_str_lengths() {
        let buf = TextBuffer::from_str("hello");
        assert_eq!(buf.len_bytes(), 5);
        assert_eq!(buf.len_chars(), 5);
        assert_eq!(buf.len_utf16_units(), 5);
        assert_eq!(buf.to_string(), "hello");
    }

    #[test]
    fn cjk_and_emoji_lengths() {
        // 2 CJK chars (3 bytes, 1 UTF-16 unit each) + 2 emoji (4 bytes,
        // 2 UTF-16 units each).
        let buf = TextBuffer::from_str("你好👍🎉");
        assert_eq!(buf.len_bytes(), 14);
        assert_eq!(buf.len_chars(), 4);
        assert_eq!(buf.len_utf16_units(), 6);
    }

    #[test]
    fn insert_at_valid_positions() {
        let mut buf = TextBuffer::from_str("你好");
        buf.insert(3, "x").unwrap();
        assert_eq!(buf.to_string(), "你x好");
        buf.insert(0, "s").unwrap();
        buf.insert(buf.len_bytes(), "e").unwrap();
        assert_eq!(buf.to_string(), "s你x好e");
        // Inserting at a boundary inside nothing: empty insert is a no-op.
        buf.insert(1, "").unwrap();
        assert_eq!(buf.to_string(), "s你x好e");
    }

    #[test]
    fn insert_errors() {
        let mut buf = TextBuffer::from_str("你");
        let err = buf.insert(1, "x").unwrap_err();
        assert_eq!(err, TextError::NotCharBoundary { offset: 1 });
        let err = buf.insert(4, "x").unwrap_err();
        assert_eq!(err, TextError::OutOfBounds { offset: 4, len: 3 });
        // Buffer unchanged after failures.
        assert_eq!(buf.to_string(), "你");
    }

    #[test]
    fn delete_returns_removed_text() {
        let mut buf = TextBuffer::from_str("hello world");
        assert_eq!(buf.delete(5..11).unwrap(), " world");
        assert_eq!(buf.to_string(), "hello");
        assert_eq!(buf.delete(5..5).unwrap(), "");
        assert_eq!(buf.to_string(), "hello");
    }

    #[test]
    fn delete_errors() {
        let mut buf = TextBuffer::from_str("你好");
        assert_eq!(
            buf.delete(1..3).unwrap_err(),
            TextError::NotCharBoundary { offset: 1 }
        );
        assert_eq!(
            buf.delete(0..4).unwrap_err(),
            TextError::NotCharBoundary { offset: 4 } // mid 好
        );
        // Inverted range: bind through variables because a literal `3..0`
        // trips the reversed_empty_ranges lint.
        let (start, end) = (3usize, 0usize);
        assert_eq!(
            buf.delete(start..end).unwrap_err(),
            TextError::InvalidRange { start: 3, end: 0 }
        );
        assert_eq!(buf.to_string(), "你好");
    }

    #[test]
    fn replace_range() {
        let mut buf = TextBuffer::from_str("abc");
        buf.replace(1..2, "XYZ").unwrap();
        assert_eq!(buf.to_string(), "aXYZc");
        // Replace with empty text deletes.
        buf.replace(1..4, "").unwrap();
        assert_eq!(buf.to_string(), "ac");
        assert_eq!(
            buf.replace(1..1, "ok").map(|()| buf.to_string()),
            Ok("aokc".to_string())
        );
    }

    #[test]
    fn slice_str() {
        let buf = TextBuffer::from_str("你好world");
        assert_eq!(buf.slice_str(0..6).unwrap(), "你好");
        assert_eq!(buf.slice_str(6..11).unwrap(), "world");
        assert_eq!(buf.slice_str(3..3).unwrap(), "");
        assert_eq!(buf.slice_str(1..3), None);
        assert_eq!(buf.slice_str(0..100), None);
        let (start, end) = (6usize, 0usize); // inverted range
        assert_eq!(buf.slice_str(start..end), None);
    }

    #[test]
    fn line_count_and_line_str() {
        assert_eq!(TextBuffer::from_str("").line_count(), 1);
        assert_eq!(TextBuffer::from_str("a").line_count(), 1);
        assert_eq!(TextBuffer::from_str("a\nb").line_count(), 2);
        // Trailing newline starts an empty final line (LSP convention).
        assert_eq!(TextBuffer::from_str("a\n").line_count(), 2);

        let buf = TextBuffer::from_str("你\nline2\n");
        assert_eq!(buf.line_str(0).unwrap(), "你");
        assert_eq!(buf.line_str(1).unwrap(), "line2");
        assert_eq!(buf.line_str(2).unwrap(), "");
        assert_eq!(buf.line_str(3), None);
    }

    #[test]
    fn line_str_keeps_cr() {
        // LSP semantics: \r stays part of the line content.
        let buf = TextBuffer::from_str("a\r\nb");
        assert_eq!(buf.line_count(), 2);
        assert_eq!(buf.line_str(0).unwrap(), "a\r");
        assert_eq!(buf.line_str(1).unwrap(), "b");
    }

    proptest! {
        #[test]
        fn random_edits_match_char_model(
            ops in prop::collection::vec(
                prop_oneof![
                    (0usize..40, "[aA中👍🎉\n ]{0,4}").prop_map(|(pos, text)| Op::Insert { pos, text }),
                    (0usize..40, 0usize..6).prop_map(|(pos, len)| Op::Delete { pos, len }),
                ],
                0..80,
            ),
        ) {
            let mut buf = TextBuffer::new();
            let mut model: Vec<char> = Vec::new();

            fn char_to_byte(model: &[char], pos: usize) -> usize {
                model.iter().take(pos.min(model.len())).map(|c| c.len_utf8()).sum()
            }

            for op in ops {
                match op {
                    Op::Insert { pos, text } => {
                        let byte = char_to_byte(&model, pos);
                        buf.insert(byte, &text).unwrap();
                        let at = pos.min(model.len());
                        model.splice(at..at, text.chars());
                    }
                    Op::Delete { pos, len } => {
                        let at = pos.min(model.len());
                        let end = (at + len).min(model.len());
                        let b_start = char_to_byte(&model, at);
                        let b_end = char_to_byte(&model, end);
                        let removed: String = model[at..end].iter().collect();
                        assert_eq!(buf.delete(b_start..b_end).unwrap(), removed);
                        model.drain(at..end);
                    }
                }
                let expected: String = model.iter().collect();
                prop_assert_eq!(buf.to_string(), expected.clone());
                prop_assert_eq!(buf.len_chars(), model.len());
                prop_assert_eq!(buf.len_bytes(), expected.len());
            }
        }

        #[test]
        fn coordinate_roundtrip_with_cjk_and_emoji(
            text in prop::string::string_regex("[你好世界👍🎉abc\n ]{0,30}").unwrap(),
        ) {
            let buf = TextBuffer::from_str(&text);
            for (byte, _) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
                let utf16 = buf.byte_to_utf16_offset(byte).unwrap();
                prop_assert_eq!(buf.utf16_offset_to_byte(utf16), Some(byte));
                let pos = buf.byte_to_utf16_pos(byte).unwrap();
                prop_assert_eq!(buf.utf16_pos_to_byte(pos), Some(byte));
            }
            prop_assert_eq!(buf.byte_to_utf16_offset(text.len() + 1), None);
        }

        #[test]
        fn invalid_operations_never_panic(
            text in prop::string::string_regex("[你好👍a\n]{0,20}").unwrap(),
            byte in 0usize..100,
            start in 0usize..100,
            end in 0usize..100,
        ) {
            let mut buf = TextBuffer::from_str(&text);
            let _ = buf.insert(byte, "x");
            let _ = buf.delete(start..end);
            let _ = buf.replace(start..end, "y");
            let _ = buf.slice_str(start..end);
        }
    }

    #[derive(Debug, Clone)]
    enum Op {
        Insert { pos: usize, text: String },
        Delete { pos: usize, len: usize },
    }
}
