//! Search and replace on [`DocumentBuffer`].

use std::ops::Range;

use tw_text::words;

use crate::buffer::{DocumentBuffer, Edit};

/// Options controlling [`DocumentBuffer::find`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    /// Match case exactly. When `false`, matching compares `char`s with
    /// simple per-character case folding (e.g. `A` matches `a`; multi-char
    /// folds like `SS`/`ß` do not match).
    pub case_sensitive: bool,
    /// Only accept matches whose start and end are UAX#29 word boundaries.
    pub whole_word: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: true,
            whole_word: false,
        }
    }
}

impl DocumentBuffer {
    /// Finds all non-overlapping matches of `query`, left to right.
    ///
    /// Matching operates on bytes of the UTF-8 text, so queries containing
    /// CJK characters, emoji or other multi-byte text work unchanged.
    /// An empty query yields no matches.
    ///
    /// A candidate match is skipped when `whole_word` is set and either end
    /// of the match is not a UAX#29 word boundary; subsequent candidates
    /// may overlap a skipped candidate but never an accepted one.
    pub fn find(&self, query: &str, options: SearchOptions) -> Vec<Range<usize>> {
        if query.is_empty() {
            return Vec::new();
        }
        let text = self.text();
        let query_chars: Vec<char> = query.chars().collect();
        let mut matches = Vec::new();
        let mut skip_until = 0usize;
        for (start, _) in text.char_indices() {
            if start < skip_until {
                continue;
            }
            let end = match options.case_sensitive {
                true => match_exact_at(&text, start, query),
                false => match_folded_at(&text, start, &query_chars),
            };
            let Some(end) = end else {
                continue;
            };
            if options.whole_word
                && !(words::is_word_boundary(&text, start) && words::is_word_boundary(&text, end))
            {
                continue;
            }
            matches.push(start..end);
            skip_until = end;
        }
        matches
    }

    /// Replaces every match of `query` with `replacement` in one
    /// transaction, returning the number of replacements.
    ///
    /// The whole replacement set enters the undo stack as a single group,
    /// so one `undo` reverts all of it. Uses the same matching rules as
    /// [`find`](DocumentBuffer::find). An empty query replaces nothing.
    pub fn replace_all(&mut self, query: &str, replacement: &str, options: SearchOptions) -> usize {
        let ranges = self.find(query, options);
        if ranges.is_empty() {
            return 0;
        }
        // If the caller already opened a transaction, these replacements must
        // join it instead of committing it early.
        let owns_transaction = !self.in_transaction();
        if owns_transaction {
            self.begin_transaction();
        }
        let mut count = 0;
        // Apply in reverse so each edit's range still refers to untouched
        // text; undo and redo replay this recorded order correctly.
        for range in ranges.iter().rev() {
            let edit = Edit {
                range: range.clone(),
                new_text: replacement.to_string(),
            };
            if self.apply(edit).is_ok() {
                count += 1;
            }
        }
        if owns_transaction {
            self.commit_transaction();
        }
        count
    }
}

/// Byte length of a case-insensitive match of `query_chars` at `start`,
/// or `None` when the text does not match there.
fn match_folded_at(text: &str, start: usize, query_chars: &[char]) -> Option<usize> {
    let mut cursor = start;
    for &expected in query_chars {
        let (actual, len) = next_char_at(text, cursor)?;
        if !chars_eq_folded(actual, expected) {
            return None;
        }
        cursor += len;
    }
    Some(cursor)
}

/// Byte length of an exact match of `query` at `start`, or `None`.
fn match_exact_at(text: &str, start: usize, query: &str) -> Option<usize> {
    if text[start..].starts_with(query) {
        Some(start + query.len())
    } else {
        None
    }
}

/// The `char` at byte offset `cursor` and its UTF-8 length, or `None` at
/// end of text. Assumes `cursor` is a char boundary.
fn next_char_at(text: &str, cursor: usize) -> Option<(char, usize)> {
    let ch = text[cursor..].chars().next()?;
    Some((ch, ch.len_utf8()))
}

/// Simple per-character case-insensitive equality.
fn chars_eq_folded(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase())
}
