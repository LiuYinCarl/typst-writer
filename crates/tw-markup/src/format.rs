//! Typst formatting primitives as pure text transforms.
//!
//! Every function takes the buffer text plus a byte range and returns the
//! replacement text together with the byte range the editor should select
//! afterwards, which the caller applies as one undoable step. Nothing here
//! touches GPUI, the rope or the filesystem, so the whole module is
//! unit-testable.
//!
//! Shared conventions:
//!
//! - A range is valid per [`tw_text::is_valid_range`]. Invalid ranges return
//!   the input unchanged from these whole-document engines instead of
//!   panicking, and their plans clamp the selection onto a valid range, so
//!   callers can forward raw editor state unfiltered and always apply the
//!   resulting [`EditPlan`].
//! - Wrapping returns the range of the wrapped inner text. Selecting that
//!   range again and re-applying the same style unwraps instead of nesting,
//!   which is what makes the operations behave as toggles.
//! - Toggle detection uses Typst's own lexer/parser facts. [`CharStyle::Bold`]
//!   and [`CharStyle::Italic`] unwrap only when the selection is exactly the
//!   content of a well-formed `*...*`/`_..._` node: word-internal `_`/`*`,
//!   escaped delimiters and cross-span mismatches are ordinary text and get
//!   wrapped instead. Call styles unwrap only when an unescaped `#` token
//!   starts a real call whose matching bracket or parenthesis immediately
//!   closes the selection.
//! - Line operations use the shared Typst line-marker rules (Unicode
//!   whitespace and comment starts after the marker, matching the lexer's
//!   `space_or_end`) and preserve the surrounding EOL spelling.

use std::ops::Range;

pub use crate::plan::EditPlan;
use crate::plan::plan_from_result;
use crate::typst::{self, LineMarker, TypstFacts, split_line_marker};
use tw_text::is_valid_range;

/// Styles that can be wrapped around a selection.
///
/// The names are semantic command names rather than a mirror of Typst's
/// syntax tree: [`CharStyle::Bold`] and [`CharStyle::Italic`] are delimiter
/// markup (`*text*`, `_text_`), while every other variant is a function-call
/// wrap (`#underline[text]`, `#quote[text]`, `#align(center)[text]`). Quote
/// and alignment are folded into this enum on purpose: they are content
/// wraps exactly like underline, so one entry point serves every format
/// command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharStyle {
    Bold,
    Italic,
    Underline,
    Strike,
    Highlight,
    Quote,
    AlignLeft,
    AlignCenter,
    AlignRight,
}

/// Line-level transforms applied to every line covered by the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOp {
    /// Set a heading of the given level, or cancel it on lines that already
    /// carry exactly that level. Valid levels are 1..=6; other values leave
    /// the text unchanged.
    Heading(usize),
    /// Deepen headings by `shift` levels for positive values and flatten them
    /// for negative ones, clamped to 1..=6. Zero is a no-op. Plain and list
    /// lines only gain a heading from positive shifts, and a negative shift
    /// never removes a heading entirely (use [`LineOp::Heading`] to cancel).
    /// A heading deeper than six markers keeps its marker run when shifted
    /// upward instead of being downgraded to level six.
    HeadingShift(i32),
    /// Toggle a `- ` marker at the start of each covered line.
    BulletList,
    /// Toggle a `+ ` marker at the start of each covered line.
    OrderedList,
    /// Wrap the whole covered line group between a pair of fence lines of
    /// three backticks each, leaving the covered lines verbatim and using the
    /// surrounding EOL spelling for the new fence lines. When the selection
    /// is already inside any Typst raw segment, or the covered lines contain
    /// blocky raw delimiters, the op is a no-op: raw segments do not nest, so
    /// applying the op twice never corrupts an existing code block.
    CodeFence,
}

/// Fill color for a `#text(fill: ...) [...]` wrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorValue<'a> {
    /// A named Typst color such as `red`, inserted verbatim.
    Named(&'static str),
    /// A hex color such as `#ff5500` or `ff5500`, normalized to
    /// `rgb("#ff5500")` (the given casing is preserved). Backslashes and
    /// quotes are escaped inside the generated string literal.
    Hex(&'a str),
}

/// Wrap the selection in the given style, or unwrap it when the selection is
/// already wrapped in that same style.
///
/// The returned range points at the inner text, so re-applying the same style
/// to it toggles the wrap off. An empty selection inserts an empty wrap
/// (`**`, `#underline[]`, ...) and the range stays inside it. Wrapping with a
/// different style nests (`*_text_*`); see the module docs for the exact
/// toggle-detection rules.
///
/// The whole-document engine behind [`wrap_selection_plan`]; the workspace
/// only consumes plans.
///
/// # Panics
///
/// Never: an invalid `range` returns the input unchanged.
fn wrap_selection(text: &str, range: Range<usize>, style: CharStyle) -> (String, Range<usize>) {
    if !is_valid_range(text, range.clone()) {
        return (text.to_string(), range);
    }
    let facts = TypstFacts::parse(text);
    match delimiter_of(style) {
        Some(delim) => toggle_delimited(text, range, delim, &facts),
        None => toggle_called(text, range, call_wrap_pairs(style), &facts),
    }
}

/// Remove the wrap nearest to the selection, one layer per call.
///
/// Candidates are every real [`CharStyle`] wrap enclosing the selection:
/// well-formed Typst strong/emph nodes for delimiters and unescaped,
/// bracket-matched calls for the call styles. Among the enclosing candidates
/// the one with the smallest span - the layer closest to the selection - is
/// removed, so for nested styles such as `*_text_*` the inner layer goes
/// first. The returned range covers the fully unwrapped content.
///
/// Color wraps are deliberately out of scope; use [`unwrap_color`].
///
/// The whole-document engine behind [`clear_formatting_plan`]; the workspace
/// only consumes plans.
///
/// # Panics
///
/// Never: an invalid `range` returns the input unchanged.
fn clear_formatting(text: &str, range: Range<usize>) -> (String, Range<usize>) {
    if !is_valid_range(text, range.clone()) {
        return (text.to_string(), range);
    }
    let facts = TypstFacts::parse(text);
    let mut best: Option<EnclosingWrap> = None;
    for &delim in b"*_" {
        if let Some(content) = facts.enclosing_delimiter(&range, delim) {
            consider(
                &mut best,
                Some(EnclosingWrap {
                    span_start: content.start - 1,
                    span_end: content.end + 1,
                    opener_len: 1,
                }),
            );
        }
    }
    for style in [
        CharStyle::Underline,
        CharStyle::Strike,
        CharStyle::Highlight,
        CharStyle::Quote,
        CharStyle::AlignLeft,
        CharStyle::AlignCenter,
        CharStyle::AlignRight,
    ] {
        consider(
            &mut best,
            called_candidate(text, range.clone(), call_wrap_pairs(style), &facts),
        );
    }
    let Some(found) = best else {
        return (text.to_string(), range);
    };
    let mut out = String::with_capacity(text.len() - found.span_len());
    out.push_str(&text[..found.span_start]);
    out.push_str(&text[found.span_start + found.opener_len..found.span_end - 1]);
    out.push_str(&text[found.span_end..]);
    (
        out,
        found.span_start..(found.span_end - 1 - found.opener_len),
    )
}

/// Apply a line-level transform to every line covered by the selection.
///
/// A line is covered when it contains the selection start, or contains the
/// last selected character (`range.end - 1`); an empty selection covers the
/// line holding the cursor. The transform applies to whole lines regardless
/// of how little of them is selected, and the returned range spans the full
/// set of transformed lines in the new text.
///
/// Each transform recognizes the leading markers of all three line kinds
/// (heading, bullet, ordered) at column 0 with the Typst lexer's marker
/// rules (Unicode whitespace, comment starts and end of line all qualify as
/// separators) and replaces them, so toggling a bullet on `= title` converts
/// it to `- title` rather than stacking markers. Existing EOL spellings are
/// preserved line by line.
///
/// [`LineOp::CodeFence`] is the one group-level exception: instead of
/// rewriting each covered line it inserts a fence line before and after the
/// whole group, and it leaves the text unchanged when any covered line
/// belongs to or contains existing Typst raw content.
///
/// The whole-document engine behind [`transform_lines_plan`]; the workspace
/// only consumes plans.
///
/// # Panics
///
/// Never: an invalid `range` returns the input unchanged.
fn transform_lines(text: &str, range: Range<usize>, op: LineOp) -> (String, Range<usize>) {
    if !is_valid_range(text, range.clone()) {
        return (text.to_string(), range);
    }
    let lines: Vec<tw_text::Line<'_>> = tw_text::lines(text).collect();
    let first = line_index(&lines, range.start);
    let last_byte = if range.end > range.start {
        range.end - 1
    } else {
        range.start
    };
    let last = line_index(&lines, last_byte);

    if op == LineOp::CodeFence {
        return apply_code_fence(text, &lines, first, last, range);
    }

    let mut out = String::with_capacity(text.len() + 8);
    out.push_str(&text[..lines[first].start]);
    let mut covered_end = lines[first].start;
    for line in &lines[first..=last] {
        out.push_str(&apply_line_op(line.content, op));
        covered_end = out.len();
        // Keep each line's original terminator, including a missing one on
        // the final line.
        out.push_str(line.eol);
    }
    out.push_str(&text[lines[last].end()..]);
    (out, lines[first].start..covered_end)
}

/// Wrap the selection in a `#text(fill: ...) [...]` color wrap.
///
/// Unlike [`wrap_selection`] this always wraps; toggling a color off is done
/// explicitly with [`unwrap_color`]. An empty selection inserts an empty wrap
/// and the range stays inside it. Invalid color strings are inserted as
/// given (garbage in, garbage out); only the leading `#` of hex values is
/// normalized.
///
/// The whole-document engine behind [`wrap_color_plan`]; the workspace only
/// consumes plans.
///
/// # Panics
///
/// Never: an invalid `range` returns the input unchanged.
fn wrap_color(text: &str, range: Range<usize>, color: ColorValue<'_>) -> (String, Range<usize>) {
    if !is_valid_range(text, range.clone()) {
        return (text.to_string(), range);
    }
    let fill = match color {
        ColorValue::Named(name) => name.to_string(),
        ColorValue::Hex(hex) => {
            let trimmed = hex.trim();
            let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
            format!("rgb(\"#{}\")", crate::plan::escape_typst_string(digits))
        }
    };
    let opener = format!("#text(fill: {fill})[");
    let mut out = String::with_capacity(text.len() + opener.len() + 1);
    out.push_str(&text[..range.start]);
    out.push_str(&opener);
    out.push_str(&text[range.start..range.end]);
    out.push(']');
    out.push_str(&text[range.end..]);
    let inner_start = range.start + opener.len();
    (out, inner_start..(range.end + opener.len()))
}

/// Remove a `#text(fill: ...) [...]` wrap from around the selection.
///
/// The wrap is removed only when the opener sits immediately before the
/// selection, consists of the `#text` call with `fill` as its only argument,
/// and the closing `]` sits immediately after the selection. Wraps carrying
/// extra arguments (`#text(fill: red, size: 12pt)[...]`) or other parameters
/// are left untouched.
///
/// The whole-document engine behind [`unwrap_color_plan`]; the workspace
/// only consumes plans.
///
/// # Panics
///
/// Never: an invalid `range` returns the input unchanged.
fn unwrap_color(text: &str, range: Range<usize>) -> (String, Range<usize>) {
    if !is_valid_range(text, range.clone()) {
        return (text.to_string(), range);
    }
    let facts = TypstFacts::parse(text);
    let Some(opener) = match_text_opener(text, &facts, range.start, "fill") else {
        return (text.to_string(), range);
    };
    // The `]` right after the selection must be the one paired with the
    // opener's `[`, not an inner bracket that merely ends the selection.
    if text.as_bytes().get(range.end) != Some(&b']')
        || facts.pair(range.start - 1) != Some(range.end)
    {
        return (text.to_string(), range);
    }
    let opener_start = opener.opener_start;
    let opener_len = range.start - opener_start;
    let mut out = String::with_capacity(text.len() - opener_len - 1);
    out.push_str(&text[..opener_start]);
    out.push_str(&text[range.start..range.end]);
    out.push_str(&text[range.end + 1..]);
    (out, opener_start..(range.end - opener_len))
}

/// Quoted Typst string literal for a font family name.
fn quoted_font(family: &str) -> String {
    format!("\"{}\"", crate::escape_typst_string(family.trim()))
}

/// A single-argument `#text(key: value)[` opener ending exactly at the
/// selection.
struct TextArgOpener {
    /// Byte offset of the leading `#`.
    opener_start: usize,
    /// Byte span of the argument's value.
    value_start: usize,
    value_end: usize,
}

/// Recognize a `#text(key: value)[` opener ending exactly at `start`.
///
/// The `#` must be a real Hash token and the call's parentheses and bracket
/// must be matching syntax tokens, so escaped text, string contents, raw
/// segments and nested brackets cannot be mistaken for the opener. Only one
/// top-level argument, the given `key`, is accepted, matching the wrap this
/// module generates.
fn match_text_opener(
    text: &str,
    facts: &TypstFacts,
    start: usize,
    key: &str,
) -> Option<TextArgOpener> {
    let bytes = text.as_bytes();
    if start < 2 || bytes[start - 1] != b'[' || bytes[start - 2] != b')' {
        return None;
    }
    let open = facts.pair(start - 2)?;
    if bytes.get(open) != Some(&b'(')
        || open < 5
        || !text.is_char_boundary(open - 5)
        || &text[open - 5..open] != "#text"
        || !facts.is_hash(open - 5)
    {
        return None;
    }
    let (value_start, value_end) = single_arg_value_span(text, (open + 1)..(start - 2), key)?;
    Some(TextArgOpener {
        opener_start: open - 5,
        value_start,
        value_end,
    })
}

/// The byte span of the value of a sole `key: value` argument in `range`.
///
/// The scan tracks nested brackets and double-quoted strings with backslash
/// escapes, so a comma or colon inside a string (or inside `rgb("...")`)
/// does not split or terminate the argument.
fn single_arg_value_span(text: &str, range: Range<usize>, key: &str) -> Option<(usize, usize)> {
    let segment = &text[range.clone()];
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    let mut colon = None;
    for (i, b) in segment.bytes().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b':' if depth == 0 => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    if segment[..colon].trim() != key {
        return None;
    }
    let mut nested = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for b in segment[colon + 1..].bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'(' | b'[' | b'{' => nested += 1,
            b')' | b']' | b'}' => nested -= 1,
            b',' if nested == 0 => return None,
            _ => {}
        }
    }
    let value = &segment[colon + 1..];
    if value.trim().is_empty() {
        return None;
    }
    let leading = value.len() - value.trim_start().len();
    let trailing = value.len() - value.trim_end().len();
    Some((range.start + colon + 1 + leading, range.end - trailing))
}

/// Wrap the selection in a `#text(font: "...")[...]` wrap.
///
/// Only a selection that fully covers the content of a simple `#text(font:
/// "Old")[...]` wrap (the opening `[` is directly before the selection and
/// its matching `]` directly after it) has its font value replaced. A partial
/// selection - even one ending at an inner bracket - is wrapped in a new font
/// call instead. An empty selection inserts an empty wrap and the range stays
/// inside it.
fn wrap_font(text: &str, range: Range<usize>, family: &str) -> (String, Range<usize>) {
    if !is_valid_range(text, range.clone()) {
        return (text.to_string(), range);
    }
    let facts = TypstFacts::parse(text);
    let quoted = quoted_font(family);
    if let Some(opener) = match_text_opener(text, &facts, range.start, "font")
        && text.as_bytes().get(range.end) == Some(&b']')
        && facts.pair(range.start - 1) == Some(range.end)
    {
        let mut out = String::with_capacity(text.len() + quoted.len());
        out.push_str(&text[..opener.value_start]);
        out.push_str(&quoted);
        out.push_str(&text[opener.value_end..]);
        let delta = quoted.len() as isize - (opener.value_end - opener.value_start) as isize;
        let start = (range.start as isize + delta) as usize;
        let end = (range.end as isize + delta) as usize;
        return (out, start..end);
    }
    let prefix = format!("#text(font: {quoted})[");
    let mut out = String::with_capacity(text.len() + prefix.len() + 1);
    out.push_str(&text[..range.start]);
    out.push_str(&prefix);
    out.push_str(&text[range.start..range.end]);
    out.push(']');
    out.push_str(&text[range.end..]);
    let inner_start = range.start + prefix.len();
    let inner_end = range.end + prefix.len();
    (out, inner_start..inner_end)
}

/// The byte span of the value of a `key: value` argument, when `key` is
/// `font` and the value is non-empty.
fn font_value_span(text: &str, range: Range<usize>) -> Option<(usize, usize)> {
    single_arg_value_span(text, range, "font")
}

/// Find the `font:` value span of a top-level `#set text(...)` rule.
///
/// A rule whose line starts inside any Typst raw segment (inline or blocky,
/// with any backtick run length) is ignored; raw spans come from the shared
/// [`TypstFacts`] scanner rather than a line-leading triple-backtick toggle.
fn find_set_text_font(text: &str, facts: &TypstFacts) -> Option<(usize, usize)> {
    for line in tw_text::lines(text) {
        if facts.line_start_in_raw(line.start) {
            continue;
        }
        let trimmed = line.content.trim_start();
        if !trimmed.starts_with("#set text(") {
            continue;
        }
        let leading = line.content.len() - trimmed.len();
        let hash = line.start + leading;
        if !facts.is_hash(hash) {
            continue;
        }
        let open = hash + "#set text".len();
        if text.as_bytes().get(open) != Some(&b'(') {
            continue;
        }
        let Some(close) = facts.pair(open) else {
            continue;
        };
        let mut arg_start = open + 1;
        let mut depth = 0i32;
        let mut in_string = false;
        let mut escaped = false;
        let bytes = text.as_bytes();
        let mut i = arg_start;
        while i <= close {
            let b = if i == close { b',' } else { bytes[i] };
            if i < close && in_string {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_string = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'"' => in_string = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b',' if depth == 0 => {
                    if let Some(span) = font_value_span(text, arg_start..i) {
                        return Some(span);
                    }
                    arg_start = i + 1;
                }
                _ => {}
            }
            i += 1;
        }
    }
    None
}

/// Clamp a caret to a valid UTF-8 boundary inside `text`.
fn clamp_caret(text: &str, caret: usize) -> usize {
    let mut caret = caret.min(text.len());
    while caret > 0 && !text.is_char_boundary(caret) {
        caret -= 1;
    }
    caret
}

/// Set the document font through a top-level `#set text(font: "...")` rule.
///
/// The first top-level `#set text(...)` rule carrying a `font:` argument has
/// its value replaced in place; other arguments are preserved. When the
/// document has no such rule, one is inserted at the very top, followed by
/// the document's preferred EOL spelling (`\n` when it has none). `caret` is
/// the collapsed cursor to keep after the edit (shifted by the changed span).
///
/// The whole-document engine behind [`set_document_font_plan`]; the workspace
/// only consumes plans.
///
/// # Panics
///
/// Never: an invalid `caret` is clamped onto a character boundary.
fn set_document_font(text: &str, caret: usize, family: &str) -> (String, usize) {
    let caret = clamp_caret(text, caret);
    let quoted = quoted_font(family);
    let facts = TypstFacts::parse(text);
    if let Some((value_start, value_end)) = find_set_text_font(text, &facts) {
        let mut out = String::with_capacity(text.len() + quoted.len());
        out.push_str(&text[..value_start]);
        out.push_str(&quoted);
        out.push_str(&text[value_end..]);
        let delta = quoted.len() as isize - (value_end - value_start) as isize;
        let new_caret = if caret <= value_start {
            caret
        } else if caret >= value_end {
            (caret as isize + delta) as usize
        } else {
            value_start + quoted.len()
        };
        return (out, new_caret);
    }
    let eol = typst::preferred_eol(text);
    let rule = format!("#set text(font: {quoted}){eol}");
    let mut out = String::with_capacity(text.len() + rule.len());
    out.push_str(&rule);
    out.push_str(text);
    (out, caret + rule.len())
}

/// Byte delimiter behind a markup style (`*` for bold, `_` for italic).
fn delimiter_of(style: CharStyle) -> Option<u8> {
    match style {
        CharStyle::Bold => Some(b'*'),
        CharStyle::Italic => Some(b'_'),
        _ => None,
    }
}

/// (opener, closer) pairs accepted for a call-style wrap. The first pair is
/// the canonical form this module generates; a second pair, when present, is
/// the parenthesized call form (`#underline(...)`) that is also recognized
/// when unwrapping. Alignment styles have no parenthesized form because their
/// call carries an alignment argument before the content.
fn call_wrap_pairs(style: CharStyle) -> &'static [(&'static str, &'static str)] {
    match style {
        CharStyle::Underline => &[("#underline[", "]"), ("#underline(", ")")],
        CharStyle::Strike => &[("#strike[", "]"), ("#strike(", ")")],
        CharStyle::Highlight => &[("#highlight[", "]"), ("#highlight(", ")")],
        CharStyle::Quote => &[("#quote[", "]")],
        CharStyle::AlignLeft => &[("#align(left)[", "]")],
        CharStyle::AlignCenter => &[("#align(center)[", "]")],
        CharStyle::AlignRight => &[("#align(right)[", "]")],
        CharStyle::Bold | CharStyle::Italic => &[],
    }
}

/// Toggle a single-character delimiter wrap (`*...*` / `_..._`).
///
/// The wrap is removed only when the selection is exactly the content of a
/// well-formed Typst strong/emph node, which already encodes the lexer's
/// word-boundary and escape rules and the parser's left-to-right pairing.
/// Anything else - word-internal `_`/`*`, escaped delimiters, adjacent
/// sibling spans, raw content - is ordinary text and gets wrapped.
fn toggle_delimited(
    text: &str,
    range: Range<usize>,
    delim: u8,
    facts: &TypstFacts,
) -> (String, Range<usize>) {
    let bytes = text.as_bytes();
    let (start, end) = (range.start, range.end);
    // Unwrap only for a real matched pair, including the empty `**` wrap
    // around a bare cursor.
    if facts.is_delimiter_content(&range, delim) && start > 0 && end < bytes.len() {
        let mut out = String::with_capacity(text.len() - 2);
        out.push_str(&text[..start - 1]);
        out.push_str(&text[start..end]);
        out.push_str(&text[end + 1..]);
        return (out, (start - 1)..(end - 1));
    }
    let marker = char::from(delim);
    let mut out = String::with_capacity(text.len() + 2);
    out.push_str(&text[..start]);
    out.push(marker);
    out.push_str(&text[start..end]);
    out.push(marker);
    out.push_str(&text[end..]);
    (out, (start + 1)..(end + 1))
}

/// Toggle a function-call wrap (`#underline[...]` and friends).
///
/// Unwrapping requires a real unescaped `#` token, the generated opener
/// directly before the selection, and the exact matching closer directly
/// after it. A parenthesized call with additional arguments is real code and
/// is not treated as a removable style wrap.
fn toggle_called(
    text: &str,
    range: Range<usize>,
    pairs: &[(&'static str, &'static str)],
    facts: &TypstFacts,
) -> (String, Range<usize>) {
    let (start, end) = (range.start, range.end);
    for &(opener, closer) in pairs {
        let olen = opener.len();
        if start >= olen
            && text.is_char_boundary(start - olen)
            && &text[start - olen..start] == opener
            && facts.is_hash(start - olen)
            && facts.pair(start - 1) == Some(end)
            && text[end..].starts_with(closer)
            && !(closer == ")" && has_top_level_argument_separator(&text[start..end]))
        {
            let mut out = String::with_capacity(text.len() - olen - closer.len());
            out.push_str(&text[..start - olen]);
            out.push_str(&text[start..end]);
            out.push_str(&text[end + closer.len()..]);
            return (out, (start - olen)..(end - olen));
        }
    }
    let Some(&(opener, closer)) = pairs.first() else {
        return (text.to_string(), range);
    };
    let mut out = String::with_capacity(text.len() + opener.len() + closer.len());
    out.push_str(&text[..start]);
    out.push_str(opener);
    out.push_str(&text[start..end]);
    out.push_str(closer);
    out.push_str(&text[end..]);
    (out, (start + opener.len())..(end + opener.len()))
}

/// An enclosing wrap found by [`clear_formatting`], as the span it occupies
/// (opener start through closer end) plus the opener length needed to strip
/// it.
struct EnclosingWrap {
    span_start: usize,
    span_end: usize,
    opener_len: usize,
}

impl EnclosingWrap {
    fn span_len(&self) -> usize {
        self.span_end - self.span_start
    }
}

fn consider(best: &mut Option<EnclosingWrap>, candidate: Option<EnclosingWrap>) {
    let Some(candidate) = candidate else {
        return;
    };
    let is_closer = match best {
        Some(current) => candidate.span_len() < current.span_len(),
        None => true,
    };
    if is_closer {
        *best = Some(candidate);
    }
}

/// Nearest enclosing call wrap for one style, or `None`.
fn called_candidate(
    text: &str,
    range: Range<usize>,
    pairs: &[(&'static str, &'static str)],
    facts: &TypstFacts,
) -> Option<EnclosingWrap> {
    let (start, end) = (range.start, range.end);
    let mut best: Option<EnclosingWrap> = None;
    for &(opener, closer) in pairs {
        // Occurrences of the opener, nearest first. The first one whose
        // balanced closer reaches past the selection is the nearest enclosing
        // wrap for this pair; earlier openers nest outside it and have larger
        // spans, so the search can stop there.
        let mut search_end = start;
        while let Some(p) = text[..search_end].rfind(opener) {
            if facts.is_hash(p)
                && let Some(c) = facts.pair(p + opener.len() - 1)
                && c >= end
            {
                // `#underline(你好)` is a simple wrapper, but a call with
                // named or multiple arguments is real code whose parentheses
                // must stay intact when formatting is cleared.
                if closer == ")" && has_top_level_argument_separator(&text[p + opener.len()..c]) {
                    search_end = p;
                    continue;
                }
                let candidate = EnclosingWrap {
                    span_start: p,
                    span_end: c + 1,
                    opener_len: opener.len(),
                };
                consider(&mut best, Some(candidate));
                break;
            }
            search_end = p;
        }
    }
    best
}

/// Whether a parenthesized call body contains a top-level comma or colon.
fn has_top_level_argument_separator(args: &str) -> bool {
    let mut stack = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for ch in args.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '(' | '[' | '{' => stack.push(ch),
            ')' | ']' | '}' => {
                stack.pop();
            }
            ',' | ':' if stack.is_empty() => return true,
            _ => {}
        }
    }
    false
}

/// Index of the line whose full span contains `byte`.
fn line_index(lines: &[tw_text::Line<'_>], byte: usize) -> usize {
    lines
        .partition_point(|line| line.start <= byte)
        .saturating_sub(1)
}

/// Apply one line transform to a single line's content.
///
/// [`LineOp::CodeFence`] does not belong here: fences wrap the covered group
/// as a whole, so [`transform_lines`], the only caller, handles that op
/// before any per-line rewriting happens.
fn apply_line_op(line: &str, op: LineOp) -> String {
    let (marker, rest) = split_line_marker(line);
    match op {
        LineOp::Heading(level) => {
            if !(1..=6).contains(&level) {
                return line.to_string();
            }
            match marker {
                Some(LineMarker::Heading { level: current, .. }) if current == level => {
                    rest.to_string()
                }
                _ => format!("{} {}", "=".repeat(level), rest),
            }
        }
        LineOp::HeadingShift(shift) => {
            let current = match marker {
                Some(LineMarker::Heading { level, .. }) => level,
                _ => 0,
            };
            if shift == 0 || (current == 0 && shift <= 0) {
                return line.to_string();
            }
            // A run deeper than six still renders as a level-six heading.
            // Deepening must not rewrite it into a shorter run.
            if shift > 0 && current >= 6 {
                return line.to_string();
            }
            let new_level = (current as i32 + shift).clamp(1, 6) as usize;
            if matches!(marker, Some(LineMarker::Heading { level, .. }) if level == new_level) {
                return line.to_string();
            }
            // A bare marker (`==` at the end of the line) stays bare.
            let bare =
                matches!(marker, Some(LineMarker::Heading { space: false, .. })) && rest.is_empty();
            let prefix = if bare {
                "=".repeat(new_level)
            } else {
                format!("{} ", "=".repeat(new_level))
            };
            format!("{prefix}{rest}")
        }
        LineOp::BulletList => match marker {
            Some(LineMarker::Bullet) => rest.to_string(),
            _ => format!("- {rest}"),
        },
        LineOp::OrderedList => match marker {
            Some(LineMarker::Ordered) => rest.to_string(),
            _ => format!("+ {rest}"),
        },
        // Unreachable by construction: `transform_lines`, the only caller,
        // dispatches the group-level fence op to `apply_code_fence` before
        // any per-line rewriting happens.
        LineOp::CodeFence => {
            unreachable!("CodeFence never reaches the per-line rewrite path")
        }
    }
}

/// Wrap the covered line group between a pair of fence lines.
///
/// The returned range points at the original lines inside the fences, so
/// callers keep the wrapped content selected. The operation is a no-op when
/// the selection lies in any Typst raw segment (inline raw included) or when
/// the covered lines intersect a blocky raw segment: Typst raw runs do not
/// nest, so inserting another fence there would eject the content from the
/// existing raw block. The inserted fence lines use the surrounding EOL
/// spelling.
fn apply_code_fence(
    text: &str,
    lines: &[tw_text::Line<'_>],
    first: usize,
    last: usize,
    range: Range<usize>,
) -> (String, Range<usize>) {
    let fence = "```";
    let group_start = lines[first].start;
    let group_end = lines[last].content_end();
    let group_full_end = lines[last].end();
    let facts = TypstFacts::parse(text);
    let blocky_raw_intersects_group = facts.raw_spans().iter().any(|raw| {
        raw.backticks >= 3 && raw.range.start < group_full_end && raw.range.end > group_start
    });
    let covered_would_close_fence = lines[first..=last]
        .iter()
        .any(|line| line.content.as_bytes().windows(3).any(|run| run == b"```"));
    if facts.range_in_raw(&range) || blocky_raw_intersects_group || covered_would_close_fence {
        return (text.to_string(), range);
    }
    let eol = typst::eol_around_lines(lines, first, last);
    let mut out = String::with_capacity(text.len() + 2 * fence.len() + 2 * eol.len());
    out.push_str(&text[..group_start]);
    out.push_str(fence);
    out.push_str(eol);
    out.push_str(&text[group_start..group_end]);
    out.push_str(eol);
    out.push_str(fence);
    out.push_str(&text[group_end..]);
    let inner_start = group_start + fence.len() + eol.len();
    (out, inner_start..(inner_start + group_end - group_start))
}

/// Wrap the selection in the style's delimiters -- or unwrap it when the
/// selection is already wrapped in that same style -- as an [`EditPlan`].
pub fn wrap_selection_plan(text: &str, range: Range<usize>, style: CharStyle) -> EditPlan {
    let (new_text, new_selection) = wrap_selection(text, range, style);
    plan_from_result(text, &new_text, new_selection)
}

/// Remove the wrap nearest to the selection as an [`EditPlan`].
pub fn clear_formatting_plan(text: &str, range: Range<usize>) -> EditPlan {
    let (new_text, new_selection) = clear_formatting(text, range);
    plan_from_result(text, &new_text, new_selection)
}

/// Apply a line-level transform to every covered line as an [`EditPlan`].
pub fn transform_lines_plan(text: &str, range: Range<usize>, op: LineOp) -> EditPlan {
    let (new_text, new_selection) = transform_lines(text, range, op);
    plan_from_result(text, &new_text, new_selection)
}

/// Wrap the selection in a `#text(fill: ...) [...]` color wrap as an
/// [`EditPlan`].
pub fn wrap_color_plan(text: &str, range: Range<usize>, color: ColorValue<'_>) -> EditPlan {
    let (new_text, new_selection) = wrap_color(text, range, color);
    plan_from_result(text, &new_text, new_selection)
}

/// Remove a `#text(fill: ...) [...]` wrap around the selection as an
/// [`EditPlan`].
pub fn unwrap_color_plan(text: &str, range: Range<usize>) -> EditPlan {
    let (new_text, new_selection) = unwrap_color(text, range);
    plan_from_result(text, &new_text, new_selection)
}

/// Wrap the selection in a `#text(font: "...")[...]` font wrap as an
/// [`EditPlan`]. A selection already directly inside a simple font wrap has
/// its family replaced instead of nesting another wrap.
pub fn wrap_font_plan(text: &str, range: Range<usize>, family: &str) -> EditPlan {
    let (new_text, new_selection) = wrap_font(text, range, family);
    plan_from_result(text, &new_text, new_selection)
}

/// Set the document font through a top-level `#set text(font: "...")` rule
/// as an [`EditPlan`]. The first rule carrying a `font:` argument is updated
/// in place; otherwise one is inserted at the top. The collapsed caret passed
/// in stays after the edit, shifted by the changed span.
pub fn set_document_font_plan(text: &str, caret: usize, family: &str) -> EditPlan {
    let (new_text, new_caret) = set_document_font(text, caret, family);
    plan_from_result(text, &new_text, new_caret..new_caret)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------------------
    // wrap_selection: delimiter styles
    // ------------------------------------------------------------------

    #[test]
    fn bold_wraps_selection_and_returns_inner_range() {
        assert_eq!(
            wrap_selection("hello world", 0..5, CharStyle::Bold),
            ("*hello* world".to_string(), 1..6)
        );
    }

    #[test]
    fn bold_toggle_roundtrip() {
        let (text, range) = wrap_selection("hello", 0..5, CharStyle::Bold);
        assert_eq!((text.as_str(), range.clone()), ("*hello*", 1..6));
        assert_eq!(
            wrap_selection(&text, range, CharStyle::Bold),
            ("hello".to_string(), 0..5)
        );
    }

    #[test]
    fn bold_wraps_cjk_on_char_boundaries() {
        // 0..3 covers exactly 你 (one full CJK char, three bytes).
        assert_eq!(
            wrap_selection("你好世界", 0..3, CharStyle::Bold),
            ("*你*好世界".to_string(), 1..4)
        );
        let (text, range) = wrap_selection("*你*好世界", 1..4, CharStyle::Bold);
        assert_eq!((text.as_str(), range), ("你好世界", 0..3));
    }

    #[test]
    fn bold_empty_selection_inserts_empty_wrap() {
        assert_eq!(
            wrap_selection("ab", 1..1, CharStyle::Bold),
            ("a**b".to_string(), 2..2)
        );
    }

    #[test]
    fn bold_empty_wrap_around_cursor_unwraps() {
        assert_eq!(
            wrap_selection("a**b", 2..2, CharStyle::Bold),
            ("ab".to_string(), 1..1)
        );
    }

    #[test]
    fn bold_works_at_text_end_and_full_range() {
        assert_eq!(
            wrap_selection("abc", 3..3, CharStyle::Bold),
            ("abc**".to_string(), 4..4)
        );
        assert_eq!(
            wrap_selection("abc", 0..3, CharStyle::Bold),
            ("*abc*".to_string(), 1..4)
        );
    }

    #[test]
    fn italic_toggles_and_does_not_touch_bold_delimiters() {
        let (text, range) = wrap_selection("hi", 0..2, CharStyle::Italic);
        assert_eq!((text.as_str(), range.clone()), ("_hi_", 1..3));
        assert_eq!(
            wrap_selection(&text, range, CharStyle::Italic),
            ("hi".to_string(), 0..2)
        );
        // Bold text stays bold; italic nests inside it.
        assert_eq!(
            wrap_selection("*hi*", 1..3, CharStyle::Italic),
            ("*_hi_*".to_string(), 2..4)
        );
        // Italic selection inside bold markers nests the other way round.
        assert_eq!(
            wrap_selection("_hi_", 1..3, CharStyle::Bold),
            ("_*hi*_".to_string(), 2..4)
        );
    }

    /// A deliberately reversed range, used to exercise the invalid-input
    /// policy without tripping the reversed-range-literal lint.
    fn reversed(start: usize, end: usize) -> Range<usize> {
        start..end
    }

    #[test]
    fn wrap_invalid_ranges_return_input_unchanged() {
        for range in [reversed(2, 1), 0..4] {
            assert_eq!(
                wrap_selection("abc", range.clone(), CharStyle::Bold),
                ("abc".to_string(), range.clone())
            );
        }
        // Byte 1 sits inside 你, so the range is not char-aligned.
        assert_eq!(
            wrap_selection("你好", 1..3, CharStyle::Bold),
            ("你好".to_string(), 1..3)
        );
    }

    // ------------------------------------------------------------------
    // wrap_selection: call styles
    // ------------------------------------------------------------------

    #[test]
    fn underline_wraps_unwraps_and_handles_empty_selection() {
        let (text, range) = wrap_selection("x", 0..1, CharStyle::Underline);
        assert_eq!((text.as_str(), range.clone()), ("#underline[x]", 11..12));
        assert_eq!(
            wrap_selection(&text, range, CharStyle::Underline),
            ("x".to_string(), 0..1)
        );
        assert_eq!(
            wrap_selection("a", 1..1, CharStyle::Underline),
            ("a#underline[]".to_string(), 12..12)
        );
        // The empty call wrap around a cursor toggles off too.
        assert_eq!(
            wrap_selection("a#underline[]b", 12..12, CharStyle::Underline),
            ("ab".to_string(), 1..1)
        );
    }

    #[test]
    fn underline_also_unwraps_parenthesized_call_form() {
        assert_eq!(
            wrap_selection("#underline(x)", 11..12, CharStyle::Underline),
            ("x".to_string(), 0..1)
        );
    }

    #[test]
    fn strike_and_highlight_toggle_roundtrip() {
        let (text, range) = wrap_selection("ok", 0..2, CharStyle::Strike);
        assert_eq!((text.as_str(), range.clone()), ("#strike[ok]", 8..10));
        assert_eq!(
            wrap_selection(&text, range, CharStyle::Strike),
            ("ok".to_string(), 0..2)
        );
        let (text, range) = wrap_selection("ok", 0..2, CharStyle::Highlight);
        assert_eq!((text.as_str(), range.clone()), ("#highlight[ok]", 11..13));
        assert_eq!(
            wrap_selection(&text, range, CharStyle::Highlight),
            ("ok".to_string(), 0..2)
        );
    }

    #[test]
    fn quote_and_alignment_wrap_as_content_calls() {
        assert_eq!(
            wrap_selection("引用", 0..6, CharStyle::Quote),
            ("#quote[引用]".to_string(), 7..13)
        );
        assert_eq!(
            wrap_selection("#quote[引用]", 7..13, CharStyle::Quote),
            ("引用".to_string(), 0..6)
        );
        assert_eq!(
            wrap_selection("x", 0..1, CharStyle::AlignCenter),
            ("#align(center)[x]".to_string(), 15..16)
        );
        assert_eq!(
            wrap_selection("x", 0..1, CharStyle::AlignLeft),
            ("#align(left)[x]".to_string(), 13..14)
        );
        assert_eq!(
            wrap_selection("x", 0..1, CharStyle::AlignRight),
            ("#align(right)[x]".to_string(), 14..15)
        );
    }

    #[test]
    fn call_styles_nest_inside_each_other() {
        let (text, _) = wrap_selection("x", 0..1, CharStyle::Underline);
        assert_eq!(
            wrap_selection(&text, 11..12, CharStyle::Strike),
            ("#underline[#strike[x]]".to_string(), 19..20)
        );
    }

    // ------------------------------------------------------------------
    // clear_formatting
    // ------------------------------------------------------------------

    #[test]
    fn clear_removes_delimiter_around_exact_selection() {
        assert_eq!(
            clear_formatting("*hi* there", 1..3),
            ("hi there".to_string(), 0..2)
        );
    }

    #[test]
    fn clear_does_not_pair_delimiters_from_adjacent_spans() {
        assert_eq!(
            clear_formatting("*a* and *b*", 4..7),
            ("*a* and *b*".to_string(), 4..7)
        );
        assert_eq!(
            clear_formatting("*a* and *b*", 3..8),
            ("*a* and *b*".to_string(), 3..8)
        );
        // Each real span still unwraps independently.
        assert_eq!(
            clear_formatting("*a* and *b*", 1..2),
            ("a and *b*".to_string(), 0..1)
        );
        assert_eq!(
            clear_formatting("*a* and *b*", 9..10),
            ("*a* and b".to_string(), 8..9)
        );
    }

    #[test]
    fn clear_ignores_escaped_delimiters() {
        assert_eq!(clear_formatting(r"\*a*", 2..3), (r"\*a*".to_string(), 2..3));
        // Two backslashes leave the delimiter unescaped.
        assert_eq!(clear_formatting(r"\\*a*", 3..4), (r"\\a".to_string(), 2..3));
    }

    #[test]
    fn clear_removes_delimiter_around_subrange() {
        // The selection sits inside the wrap; the returned range covers the
        // whole unwrapped content.
        assert_eq!(
            clear_formatting("*hello world*", 8..11),
            ("hello world".to_string(), 0..11)
        );
    }

    #[test]
    fn clear_strips_nested_layers_one_per_call() {
        let (text, range) = clear_formatting("*_深_*", 2..5);
        assert_eq!((text.as_str(), range.clone()), ("*深*", 1..4));
        assert_eq!(clear_formatting(&text, range), ("深".to_string(), 0..3));
    }

    #[test]
    fn clear_removes_call_wrap_around_subrange() {
        assert_eq!(
            clear_formatting("#underline[你好世界]", 11..14),
            ("你好世界".to_string(), 0..12)
        );
    }

    #[test]
    fn clear_matches_brackets_across_nesting() {
        // The first `]` inside the content is not the wrap closer.
        assert_eq!(
            clear_formatting("#underline[a [b] c]", 17..18),
            ("a [b] c".to_string(), 0..7)
        );
    }

    #[test]
    fn clear_removes_nearest_layer_only() {
        // Both a call wrap and a bold wrap enclose `a`; bold is nearer.
        assert_eq!(
            clear_formatting("#underline[*a*]", 12..13),
            ("#underline[a]".to_string(), 11..12)
        );
    }

    #[test]
    fn clear_picks_the_smallest_span_among_styles() {
        // Selection covers `b` only; the bold wrap around `b` is nearer than
        // the italic wrap around `a b`.
        assert_eq!(
            clear_formatting("_a *b* c_", 4..5),
            ("_a b c_".to_string(), 3..4)
        );
    }

    #[test]
    fn clear_handles_multiline_selection_between_line_boundaries() {
        assert_eq!(clear_formatting("*a\nb*", 1..4), ("a\nb".to_string(), 0..3));
    }

    #[test]
    fn clear_does_not_pair_delimiters_across_lines() {
        // `x*\ny` has no closing delimiter on the first line.
        assert_eq!(clear_formatting("x*\ny", 1..2), ("x*\ny".to_string(), 1..2));
    }

    #[test]
    fn clear_without_any_wrap_returns_input() {
        assert_eq!(
            clear_formatting("plain text", 0..5),
            ("plain text".to_string(), 0..5)
        );
        // A marker before the selection with no closer after it is not a wrap.
        assert_eq!(
            clear_formatting("a *b* c", 6..7),
            ("a *b* c".to_string(), 6..7)
        );
    }

    #[test]
    fn clear_ignores_color_wraps() {
        assert_eq!(
            clear_formatting("#text(fill: red)[x]", 17..18),
            ("#text(fill: red)[x]".to_string(), 17..18)
        );
    }

    #[test]
    fn clear_unwraps_parenthesized_call_form() {
        assert_eq!(
            clear_formatting("#underline(你好)", 11..17),
            ("你好".to_string(), 0..6)
        );
    }

    #[test]
    fn clear_leaves_calls_with_named_or_multiple_arguments_alone() {
        for source in ["#underline(stroke: 1pt, 你好)", "#underline(1pt, 你好)"] {
            let start = source.find("你好").expect("CJK argument");
            let range = start..start + "你好".len();
            assert_eq!(
                clear_formatting(source, range.clone()),
                (source.to_string(), range)
            );
        }
    }

    #[test]
    fn clear_invalid_range_returns_input() {
        assert_eq!(
            clear_formatting("abc", reversed(2, 1)),
            ("abc".to_string(), reversed(2, 1))
        );
        assert_eq!(clear_formatting("abc", 0..4), ("abc".to_string(), 0..4));
        assert_eq!(clear_formatting("你好", 1..3), ("你好".to_string(), 1..3));
    }

    // ------------------------------------------------------------------
    // transform_lines
    // ------------------------------------------------------------------

    #[test]
    fn heading_sets_and_cancels_level_one() {
        let (text, range) = transform_lines("标题", 0..6, LineOp::Heading(1));
        assert_eq!((text.as_str(), range.clone()), ("= 标题", 0..8));
        assert_eq!(
            transform_lines(&text, range, LineOp::Heading(1)),
            ("标题".to_string(), 0..6)
        );
    }

    #[test]
    fn heading_replaces_a_different_level() {
        assert_eq!(
            transform_lines("== 旧标题", 0..12, LineOp::Heading(1)),
            ("= 旧标题".to_string(), 0..11)
        );
        assert_eq!(
            transform_lines("text", 0..4, LineOp::Heading(3)),
            ("=== text".to_string(), 0..8)
        );
    }

    #[test]
    fn heading_covers_whole_lines_from_partial_selection() {
        assert_eq!(
            transform_lines("one\ntwo", 1..2, LineOp::Heading(2)),
            ("== one\ntwo".to_string(), 0..6)
        );
    }

    #[test]
    fn heading_out_of_range_levels_are_noop() {
        assert_eq!(
            transform_lines("x", 0..1, LineOp::Heading(0)),
            ("x".to_string(), 0..1)
        );
        assert_eq!(
            transform_lines("x", 0..1, LineOp::Heading(7)),
            ("x".to_string(), 0..1)
        );
    }

    #[test]
    fn heading_shift_deepens_and_clamps_at_six() {
        assert_eq!(
            transform_lines("===== x", 0..7, LineOp::HeadingShift(2)),
            ("====== x".to_string(), 0..8)
        );
        assert_eq!(
            transform_lines("====== x", 0..8, LineOp::HeadingShift(1)),
            ("====== x".to_string(), 0..8)
        );
    }

    #[test]
    fn heading_shift_flattens_and_clamps_at_one() {
        assert_eq!(
            transform_lines("===== x", 0..7, LineOp::HeadingShift(-1)),
            ("==== x".to_string(), 0..6)
        );
        assert_eq!(
            transform_lines("====== x", 0..8, LineOp::HeadingShift(-9)),
            ("= x".to_string(), 0..3)
        );
        // Level one stays level one; a heading is never removed by shifting.
        assert_eq!(
            transform_lines("= x", 0..3, LineOp::HeadingShift(-1)),
            ("= x".to_string(), 0..3)
        );
    }

    #[test]
    fn heading_shift_on_plain_lines_needs_a_positive_shift() {
        assert_eq!(
            transform_lines("text", 0..4, LineOp::HeadingShift(1)),
            ("= text".to_string(), 0..6)
        );
        assert_eq!(
            transform_lines("text", 0..4, LineOp::HeadingShift(3)),
            ("=== text".to_string(), 0..8)
        );
        assert_eq!(
            transform_lines("text", 0..4, LineOp::HeadingShift(-2)),
            ("text".to_string(), 0..4)
        );
        assert_eq!(
            transform_lines("text", 0..4, LineOp::HeadingShift(0)),
            ("text".to_string(), 0..4)
        );
    }

    #[test]
    fn heading_shift_converts_list_markers() {
        assert_eq!(
            transform_lines("- item", 0..6, LineOp::HeadingShift(1)),
            ("= item".to_string(), 0..6)
        );
        assert_eq!(
            transform_lines("+ item", 0..6, LineOp::HeadingShift(2)),
            ("== item".to_string(), 0..7)
        );
    }

    #[test]
    fn heading_shift_preserves_bare_markers() {
        assert_eq!(
            transform_lines("==", 0..2, LineOp::HeadingShift(1)),
            ("===".to_string(), 0..3)
        );
        assert_eq!(
            transform_lines("=", 0..1, LineOp::HeadingShift(-1)),
            ("=".to_string(), 0..1)
        );
    }

    #[test]
    fn bullet_toggles_and_converts_other_markers() {
        assert_eq!(
            transform_lines("x", 0..1, LineOp::BulletList),
            ("- x".to_string(), 0..3)
        );
        assert_eq!(
            transform_lines("- x", 0..3, LineOp::BulletList),
            ("x".to_string(), 0..1)
        );
        assert_eq!(
            transform_lines("+ x", 0..3, LineOp::BulletList),
            ("- x".to_string(), 0..3)
        );
        assert_eq!(
            transform_lines("= 标题", 0..8, LineOp::BulletList),
            ("- 标题".to_string(), 0..8)
        );
    }

    #[test]
    fn ordered_list_toggles_and_converts_other_markers() {
        assert_eq!(
            transform_lines("x", 0..1, LineOp::OrderedList),
            ("+ x".to_string(), 0..3)
        );
        assert_eq!(
            transform_lines("+ x", 0..3, LineOp::OrderedList),
            ("x".to_string(), 0..1)
        );
        assert_eq!(
            transform_lines("- x", 0..3, LineOp::OrderedList),
            ("+ x".to_string(), 0..3)
        );
    }

    #[test]
    fn transform_applies_to_every_covered_line_including_empty_ones() {
        assert_eq!(
            transform_lines("a\nb\nc", 0..3, LineOp::BulletList),
            ("- a\n- b\nc".to_string(), 0..7)
        );
        assert_eq!(
            transform_lines("a\n\nb", 0..4, LineOp::BulletList),
            ("- a\n- \n- b".to_string(), 0..10)
        );
        // Empty buffer: the single empty line is still covered.
        assert_eq!(
            transform_lines("", 0..0, LineOp::BulletList),
            ("- ".to_string(), 0..2)
        );
    }

    #[test]
    fn transform_cjk_lines_and_boundaries() {
        assert_eq!(
            transform_lines("你好\n世界", 3..10, LineOp::Heading(1)),
            ("= 你好\n= 世界".to_string(), 0..17)
        );
    }

    #[test]
    fn transform_selection_ending_at_newline_excludes_next_line() {
        assert_eq!(
            transform_lines("a\nb", 0..2, LineOp::Heading(1)),
            ("= a\nb".to_string(), 0..3)
        );
    }

    #[test]
    fn transform_recognizes_bare_markers() {
        assert_eq!(
            transform_lines("==", 0..2, LineOp::Heading(2)),
            ("".to_string(), 0..0)
        );
        assert_eq!(
            transform_lines("-", 0..1, LineOp::BulletList),
            ("".to_string(), 0..0)
        );
        // `-x` is not a list marker in Typst, so the line is plain text.
        assert_eq!(
            transform_lines("-x", 0..2, LineOp::BulletList),
            ("- -x".to_string(), 0..4)
        );
    }

    #[test]
    fn transform_invalid_range_returns_input() {
        assert_eq!(
            transform_lines("abc", reversed(2, 1), LineOp::BulletList),
            ("abc".to_string(), reversed(2, 1))
        );
        assert_eq!(
            transform_lines("你好", 1..3, LineOp::Heading(1)),
            ("你好".to_string(), 1..3)
        );
    }

    // ------------------------------------------------------------------
    // transform_lines: CodeFence
    // ------------------------------------------------------------------

    #[test]
    fn code_fence_wraps_the_covered_lines_including_cjk() {
        // The selection only touches the first line, so only it is fenced.
        assert_eq!(
            transform_lines("你好\nworld", 0..3, LineOp::CodeFence),
            ("```\n你好\n```\nworld".to_string(), 4..10)
        );
        // A selection touching two lines wraps both, whatever its width.
        assert_eq!(
            transform_lines("a\n代码\nb", 1..9, LineOp::CodeFence),
            ("```\na\n代码\n```\nb".to_string(), 4..12)
        );
    }

    #[test]
    fn code_fence_is_a_noop_when_a_covered_line_starts_a_fence() {
        let fenced = "```rust\nfn main() {}\n```";
        assert_eq!(
            transform_lines(fenced, 0..fenced.len(), LineOp::CodeFence),
            (fenced.to_string(), 0..fenced.len())
        );
        // Only covered lines count: a fence elsewhere does not block.
        assert_eq!(
            transform_lines("text\n```", 0..4, LineOp::CodeFence),
            ("```\ntext\n```\n```".to_string(), 4..8)
        );
    }

    #[test]
    fn code_fence_with_an_empty_selection_wraps_the_cursor_line() {
        assert_eq!(
            transform_lines("a\nb", 2..2, LineOp::CodeFence),
            ("a\n```\nb\n```".to_string(), 6..7)
        );
    }

    #[test]
    fn code_fence_plan_inserts_just_the_two_fence_lines() {
        let text = "intro\n代码\n";
        // 代码 spans bytes 6..12; the plan wraps exactly that line.
        let plan = transform_lines_plan(text, 6..12, LineOp::CodeFence);
        assert_eq!(plan.replaced, 6..12);
        assert_eq!(plan.replacement, "```\n代码\n```");
        assert_eq!(plan.selection, 10..16);
    }

    #[test]
    fn applying_code_fence_twice_to_the_returned_selection_is_a_noop() {
        let input = "a\nb";
        let (fenced, selection) = transform_lines(input, 0..1, LineOp::CodeFence);
        assert_eq!(fenced, "```\na\n```\nb");
        assert_eq!(
            transform_lines(&fenced, selection.clone(), LineOp::CodeFence),
            (fenced, selection)
        );
    }

    // ------------------------------------------------------------------
    // wrap_color / unwrap_color
    // ------------------------------------------------------------------

    #[test]
    fn color_named_wrap_returns_inner_range() {
        assert_eq!(
            wrap_color("x", 0..1, ColorValue::Named("red")),
            ("#text(fill: red)[x]".to_string(), 17..18)
        );
    }

    #[test]
    fn color_hex_normalizes_the_leading_hash() {
        assert_eq!(
            wrap_color("x", 0..1, ColorValue::Hex("FF5500")),
            ("#text(fill: rgb(\"#FF5500\"))[x]".to_string(), 28..29)
        );
        assert_eq!(
            wrap_color("x", 0..1, ColorValue::Hex("#ff5500")),
            ("#text(fill: rgb(\"#ff5500\"))[x]".to_string(), 28..29)
        );
    }

    #[test]
    fn color_empty_selection_inserts_empty_wrap() {
        assert_eq!(
            wrap_color("ab", 1..1, ColorValue::Named("blue")),
            ("a#text(fill: blue)[]b".to_string(), 19..19)
        );
        // Wrapping at the very end of the buffer works as well.
        assert_eq!(
            wrap_color("x", 1..1, ColorValue::Named("red")),
            ("x#text(fill: red)[]".to_string(), 18..18)
        );
    }

    #[test]
    fn color_wrap_and_unwrap_roundtrip_with_cjk() {
        let (text, range) = wrap_color("重点内容", 0..12, ColorValue::Named("red"));
        assert_eq!(
            (text.as_str(), range.clone()),
            ("#text(fill: red)[重点内容]", 17..29)
        );
        assert_eq!(unwrap_color(&text, range), ("重点内容".to_string(), 0..12));
    }

    #[test]
    fn unwrap_color_handles_hex_with_nested_rgb_call() {
        let text = "#text(fill: rgb(\"#ff5500\"))[高亮]";
        assert_eq!(unwrap_color(text, 28..34), ("高亮".to_string(), 0..6));
    }

    #[test]
    fn unwrap_color_rejects_extra_or_other_arguments() {
        let extra = "#text(fill: red, size: 12pt)[x]";
        assert_eq!(unwrap_color(extra, 29..30), (extra.to_string(), 29..30));
        let other = "#text(size: 12pt)[x]";
        assert_eq!(unwrap_color(other, 18..19), (other.to_string(), 18..19));
    }

    #[test]
    fn unwrap_color_without_a_matching_wrap_returns_input() {
        assert_eq!(unwrap_color("plain", 0..5), ("plain".to_string(), 0..5));
        // Space between the call and the bracket breaks strict adjacency.
        assert_eq!(
            unwrap_color("#text(fill: red) [x]", 18..19),
            ("#text(fill: red) [x]".to_string(), 18..19)
        );
    }

    #[test]
    fn unwrap_color_invalid_range_returns_input() {
        assert_eq!(
            unwrap_color("abc", reversed(2, 1)),
            ("abc".to_string(), reversed(2, 1))
        );
        assert_eq!(unwrap_color("abc", 0..4), ("abc".to_string(), 0..4));
        assert_eq!(unwrap_color("你好", 1..3), ("你好".to_string(), 1..3));
    }

    #[test]
    fn wrap_selection_plan_targets_only_the_markers() {
        let text = "const a = 1;";
        // Select the trailing digit `1` (byte 10..11).
        let plan = wrap_selection_plan(text, 10..11, CharStyle::Bold);
        assert_eq!(plan.replaced, 10..11);
        // The plan replaces the original span with the wrapped form.
        assert_eq!(plan.replacement, "*1*");
        // Applying the plan reproduces the whole-document result.
        let mut applied = String::new();
        applied.push_str(&text[..plan.replaced.start]);
        applied.push_str(&plan.replacement);
        applied.push_str(&text[plan.replaced.end..]);
        let (new_text, selection) = wrap_selection(text, 10..11, CharStyle::Bold);
        assert_eq!(applied, new_text);
        assert_eq!(plan.selection, selection);
    }

    #[test]
    fn unwrap_plan_targets_both_markers() {
        let text = "*你好* world";
        // Inner 你好: bytes 1..7.
        let plan = wrap_selection_plan(text, 1..7, CharStyle::Bold);
        assert_eq!(plan.replaced, 0..8);
        assert_eq!(plan.replacement, "你好");
        assert_eq!(plan.selection, 0..6);
    }

    #[test]
    fn heading_plan_replaces_only_the_changed_line_prefix() {
        let text = "intro\n标题\n";
        // 标题 spans bytes 6..12; the range covers that line.
        let plan = transform_lines_plan(text, 6..12, LineOp::Heading(1));
        assert_eq!(plan.replaced, 6..6);
        assert_eq!(plan.replacement, "= ");
    }

    #[test]
    fn noop_plan_stays_at_the_original_selection() {
        let plan = clear_formatting_plan("plain text", 2..7);
        assert_eq!(plan.replaced, 2..2);
        assert_eq!(plan.replacement, "");
        assert_eq!(plan.selection, 2..7);
    }

    #[test]
    fn font_wrap_wraps_selection_and_escapes_the_family() {
        let (out, selection) = wrap_font("hello world", 0..5, "SimSun");
        assert_eq!(out, "#text(font: \"SimSun\")[hello] world");
        assert_eq!(&out[selection.clone()], "hello");
        assert_eq!(selection.start, "#text(font: \"SimSun\")[".len());

        let (escaped, _) = wrap_font("x", 0..1, "A \"B\"");
        assert_eq!(escaped, "#text(font: \"A \\\"B\\\"\")[x]");
    }

    #[test]
    fn font_wrap_replaces_an_existing_font_wrap_in_place() {
        let text = "#text(font: \"Old\")[hello]";
        let inner = text.find("hello").unwrap()..text.find("hello").unwrap() + 5;
        let (out, selection) = wrap_font(text, inner, "Long Font Name");
        assert_eq!(out, "#text(font: \"Long Font Name\")[hello]");
        assert_eq!(&out[selection], "hello");
        // A non-font wrap (or one with extra arguments) is left nested.
        let extra = "#text(size: 12pt)[x]";
        let (nested, _) = wrap_font(extra, 18..19, "Serif");
        assert_eq!(nested, "#text(size: 12pt)[#text(font: \"Serif\")[x]]");
    }

    #[test]
    fn font_wrap_empty_selection_inserts_empty_wrap() {
        let (out, selection) = wrap_font("ab", 1..1, "Serif");
        assert_eq!(out, "a#text(font: \"Serif\")[]b");
        assert_eq!(selection.start, selection.end);
        assert!(out[..selection.start].ends_with(")["));
        assert!(out[selection.start..].starts_with("]"));
    }

    #[test]
    fn set_document_font_inserts_a_leading_rule_and_keeps_the_caret() {
        let text = "#set page(width: 1pt)\nHello";
        let (out, caret) = set_document_font(text, 5, "SimSun");
        let rule = "#set text(font: \"SimSun\")\n";
        assert_eq!(out, format!("{rule}{text}"));
        assert_eq!(caret, 5 + rule.len());

        let plan = set_document_font_plan("", 0, "SimSun");
        assert_eq!(plan.replaced, 0..0);
        assert_eq!(plan.replacement, rule);
        assert_eq!(plan.selection, rule.len()..rule.len());
    }

    #[test]
    fn set_document_font_updates_existing_rule_and_preserves_other_args() {
        let text = "#set text(font: \"Old\", size: 11pt)\n正文";
        let (out, caret) = set_document_font(text, text.len(), "New");
        assert_eq!(out, "#set text(font: \"New\", size: 11pt)\n正文");
        assert_eq!(caret, out.len());

        let text = "#set text(size: 12pt, font: \"Old\")\nbody";
        let (out, _) = set_document_font(text, 0, "宋体");
        assert_eq!(out, "#set text(size: 12pt, font: \"宋体\")\nbody");

        // A code fence is prose, not a document rule: the rule is inserted
        // at the top and the fenced example stays untouched.
        let fenced = "```rust\n#set text(font: \"Old\")\n```\n= 标题\n";
        let (out, _) = set_document_font(fenced, 0, "New");
        assert!(out.starts_with("#set text(font: \"New\")\n```rust"));
        assert!(out.contains("```rust\n#set text(font: \"Old\")\n```"));
    }

    #[test]
    fn set_document_font_clamps_invalid_caret_to_char_boundary() {
        let text = "你好";
        let (out, caret) = set_document_font(text, 1, "New");
        assert!(out.starts_with("#set text(font: \"New\")\n"));
        assert!(out.is_char_boundary(caret - "#set text(font: \"New\")\n".len()));
        assert!(set_document_font_plan("abc", 99, "X").selection.start <= "abc".len() + 30);
    }

    #[test]
    fn delimiters_inside_words_and_escaped_delimiters_are_wrapped_not_unwrapped() {
        let (text, range) = wrap_selection("foo_bar_baz", 4..7, CharStyle::Italic);
        assert_eq!(text, "foo__bar__baz");
        assert_eq!(&text[range], "bar");
        let (text, range) = wrap_selection("foo*bar*baz", 4..7, CharStyle::Bold);
        assert_eq!(text, "foo**bar**baz");
        assert_eq!(&text[range], "bar");
        let (text, range) = wrap_selection(r"\*a*", 2..3, CharStyle::Bold);
        assert_eq!(text, r"\**a**");
        assert_eq!(&text[range], "a");
    }

    #[test]
    fn sibling_spans_do_not_form_a_delimiter_pair_across_the_selection() {
        let (text, range) = wrap_selection("*a* and *b*", 3..8, CharStyle::Bold);
        assert_eq!(text, "*a** and **b*");
        assert_eq!(&text[range], " and ");
        assert_eq!(
            wrap_selection("*a* and *b*", 1..2, CharStyle::Bold),
            ("a and *b*".to_string(), 0..1)
        );
    }

    #[test]
    fn escaped_hash_is_not_a_call_wrap() {
        let (text, range) = wrap_selection(r"\#underline[x]", 12..13, CharStyle::Underline);
        assert_eq!(text, r"\#underline[#underline[x]]");
        assert_eq!(&text[range], "x");
    }

    #[test]
    fn call_toggle_tracks_strings_and_escaped_brackets() {
        let text = r"#underline[a \] b]";
        let start = text.find(r"a \] b").expect("content");
        let range = start..start + 6;
        assert_eq!(
            wrap_selection(text, range, CharStyle::Underline),
            (r"a \] b".to_string(), 0..6)
        );
        let text = "#underline(\")\")";
        assert_eq!(
            wrap_selection(text, 11..14, CharStyle::Underline),
            ("\")\"".to_string(), 0..3)
        );
    }

    #[test]
    fn code_fence_is_a_noop_inside_any_typst_raw_segment() {
        let inline = "x `a` y";
        let nested = "````\n```\n= a\n```\n````";
        let nested_start = nested.find("= a").expect("heading inside raw");
        for (text, range) in [
            ("```\na\nb\n```", 4..5),
            (inline, 3..4),
            (nested, nested_start..nested_start + 3),
        ] {
            assert_eq!(
                transform_lines(text, range.clone(), LineOp::CodeFence),
                (text.to_string(), range),
                "{text:?}"
            );
        }
        // A selection beside inline raw on the same line still wraps the
        // whole line.
        assert_eq!(
            transform_lines(inline, 0..2, LineOp::CodeFence),
            ("```\nx `a` y\n```".to_string(), 4..11)
        );
        // Selecting the whole line that contains inline raw is outside the
        // raw segment and still wraps safely.
        assert_eq!(
            transform_lines(inline, 0..inline.len(), LineOp::CodeFence),
            ("```\nx `a` y\n```".to_string(), 4..11)
        );
        // A covered line whose text contains a backtick run that would close
        // the inserted fence is never wrapped, even when the raw is inline.
        let closing_run = "x `a ``` b` y";
        assert_eq!(
            transform_lines(closing_run, 0..2, LineOp::CodeFence),
            (closing_run.to_string(), 0..2)
        );
    }

    #[test]
    fn code_fence_and_line_transforms_preserve_crlf_eol() {
        assert_eq!(
            transform_lines("a\r\nb\r\nc", 3..4, LineOp::CodeFence),
            ("a\r\n```\r\nb\r\n```\r\nc".to_string(), 8..9)
        );
        assert_eq!(
            transform_lines("a\r\nb", 0..1, LineOp::BulletList),
            ("- a\r\nb".to_string(), 0..3)
        );
        assert_eq!(
            transform_lines("a\r\nb", 0..4, LineOp::BulletList),
            ("- a\r\n- b".to_string(), 0..8)
        );
    }

    #[test]
    fn marker_separators_include_tabs_unicode_space_and_comments() {
        let (text, range) = transform_lines("=\t标题", 0..8, LineOp::Heading(1));
        assert_eq!((text.as_str(), range), ("标题", 0..6));
        let (text, range) = transform_lines("=// 注释", 0..10, LineOp::BulletList);
        assert_eq!((text.as_str(), range), ("- // 注释", 0..11));
        let fullwidth = "=\u{3000}标题";
        let (text, range) = transform_lines(fullwidth, 0..fullwidth.len(), LineOp::Heading(2));
        assert_eq!((text.as_str(), range), ("== 标题", 0..9));
    }

    #[test]
    fn deepening_a_deep_heading_does_not_downgrade_it() {
        assert_eq!(
            transform_lines("======= x", 0..9, LineOp::HeadingShift(1)),
            ("======= x".to_string(), 0..9)
        );
        assert_eq!(
            transform_lines("======= x", 0..9, LineOp::HeadingShift(-1)),
            ("====== x".to_string(), 0..8)
        );
    }

    #[test]
    fn font_wrap_replaces_only_when_the_selection_covers_the_whole_wrap() {
        let text = "#text(font: \"Old\")[a [b] c]";
        let start = text.find("a [b]").expect("partial content");
        let range = start..start + "a [b]".len();
        let (out, selection) = wrap_font(text, range, "New");
        assert_eq!(out, "#text(font: \"Old\")[#text(font: \"New\")[a [b]] c]");
        assert_eq!(&out[selection], "a [b]");
    }

    #[test]
    fn text_fill_opener_tracks_escapes_and_commas_inside_strings() {
        for text in [
            r#"#text(fill: "a,b")[x]"#,
            r#"#text(fill: "a\"b")[x]"#,
            r#"#text(fill: "a\\")[x]"#,
        ] {
            let index = text.find("[x]").expect("x present") + 1;
            assert_eq!(
                unwrap_color(text, index..index + 1),
                ("x".to_string(), 0..1),
                "{text}"
            );
        }
    }

    #[test]
    fn color_unwrap_requires_the_paired_closing_bracket() {
        let text = "#text(fill: red)[a [b] c]";
        let start = text.find("a [b]").expect("partial content");
        let range = start..start + "a [b]".len();
        assert_eq!(unwrap_color(text, range.clone()), (text.to_string(), range));
    }

    #[test]
    fn color_hex_escapes_string_metacharacters() {
        let (out, selection) = wrap_color("x", 0..1, ColorValue::Hex("ff\"55\\00"));
        assert_eq!(out, r##"#text(fill: rgb("#ff\"55\\00"))[x]"##);
        assert_eq!(&out[selection], "x");
    }

    #[test]
    fn set_document_font_uses_the_document_eol() {
        let text = "#set page(width: 1pt)\r\nHello";
        let (out, caret) = set_document_font(text, 5, "SimSun");
        let rule = "#set text(font: \"SimSun\")\r\n";
        assert_eq!(out, format!("{rule}{text}"));
        assert_eq!(caret, 5 + rule.len());
    }

    fn apply_plan(text: &str, plan: &EditPlan) -> String {
        let mut out = String::new();
        out.push_str(&text[..plan.replaced.start]);
        out.push_str(&plan.replacement);
        out.push_str(&text[plan.replaced.end..]);
        out
    }

    fn assert_applicable_plan(text: &str, plan: &EditPlan) {
        assert!(plan.replaced.start <= plan.replaced.end);
        assert!(plan.replaced.end <= text.len());
        assert!(text.is_char_boundary(plan.replaced.start));
        assert!(text.is_char_boundary(plan.replaced.end));
        let out = apply_plan(text, plan);
        assert!(
            plan.selection.start <= plan.selection.end
                && plan.selection.end <= out.len()
                && out.is_char_boundary(plan.selection.start)
                && out.is_char_boundary(plan.selection.end),
            "selection {:?} is not applicable to {out:?}",
            plan.selection
        );
    }

    #[test]
    fn invalid_ranges_produce_applicable_plans() {
        for range in [reversed(2, 1), 0..4, 2..99] {
            let plans = [
                wrap_selection_plan("abc", range.clone(), CharStyle::Bold),
                clear_formatting_plan("abc", range.clone()),
                transform_lines_plan("abc", range.clone(), LineOp::BulletList),
                wrap_color_plan("abc", range.clone(), ColorValue::Named("red")),
                unwrap_color_plan("abc", range.clone()),
                wrap_font_plan("abc", range.clone(), "Serif"),
            ];
            for plan in &plans {
                assert_applicable_plan("abc", plan);
            }
        }
        for range in [reversed(2, 1), 1..3, 0..99] {
            let plans = [
                wrap_selection_plan("你好", range.clone(), CharStyle::Italic),
                transform_lines_plan("你好", range.clone(), LineOp::Heading(2)),
                wrap_color_plan("你好", range, ColorValue::Named("red")),
            ];
            for plan in &plans {
                assert_applicable_plan("你好", plan);
            }
        }
        assert_applicable_plan("abc", &set_document_font_plan("abc", 99, "X"));
    }
}
