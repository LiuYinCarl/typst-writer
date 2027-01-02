//! Shared edit-plan and string-escaping primitives used by every markup
//! transform.

use std::ops::Range;

use tw_text::{clamp_byte, is_valid_range};

/// The minimal edit a format operation performs on the source text: replace
/// `replaced` with `replacement`, then select `selection` (offsets in the
/// NEW text). Editors use this to keep the swap localized to the markers
/// instead of rewriting the whole document, so undo stays one step and the
/// viewport does not jump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditPlan {
    /// Span of the ORIGINAL text to replace.
    pub replaced: Range<usize>,
    /// Text put in place of `replaced`.
    pub replacement: String,
    /// Selection restored afterwards, in the new text.
    pub selection: Range<usize>,
}

/// Clamp an arbitrary range into a valid, ordered byte range of `text`.
///
/// Invalid input (out of bounds, inside a multi-byte character, reversed)
/// is repaired rather than propagated: plans built from the result are
/// always safe to apply with string slicing.
pub(crate) fn safe_range(text: &str, range: Range<usize>) -> Range<usize> {
    if is_valid_range(text, range.clone()) {
        return range;
    }
    let mut start = clamp_byte(text, range.start);
    let mut end = clamp_byte(text, range.end);
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    start..end
}

/// Derive the [`EditPlan`] of a transform from its whole-document result by
/// trimming the common prefix and suffix. Every transform in this crate edits
/// one localized region, so the trimmed middle is exactly the span that
/// changed.
pub(crate) fn plan_from_result(
    text: &str,
    new_text: &str,
    new_selection: Range<usize>,
) -> EditPlan {
    if text == new_text {
        let selection = safe_range(new_text, new_selection);
        return EditPlan {
            replaced: selection.start..selection.start,
            replacement: String::new(),
            selection,
        };
    }
    let old = text.as_bytes();
    let new = new_text.as_bytes();
    let max = old.len().min(new.len());
    let mut start = 0;
    while start < max && old[start] == new[start] {
        start += 1;
    }
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let (mut old_end, mut new_end) = (old.len(), new.len());
    while old_end > start && new_end > start && old[old_end - 1] == new[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }
    while old_end < old.len() && !text.is_char_boundary(old_end) {
        old_end += 1;
    }
    while new_end < new.len() && !new_text.is_char_boundary(new_end) {
        new_end += 1;
    }
    EditPlan {
        replaced: start..old_end,
        replacement: new_text[start..new_end].to_string(),
        selection: safe_range(new_text, new_selection),
    }
}

/// Escape a value embedded in a Typst string literal (`"..."`): backslash
/// and double quote are the two characters that would terminate or corrupt
/// the literal.
pub fn escape_typst_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch == '\\' || ch == '"' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
