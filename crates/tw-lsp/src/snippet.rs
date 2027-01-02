//! LSP snippet grammar expansion: the editor inserts plain text, so a
//! snippet-formatted completion item must be flattened before it reaches
//! the buffer. tinymist returns every completion in snippet format, which
//! makes this expansion a required hop on the completion path rather than
//! a nicety.
//!
//! Placeholder defaults are kept: `${1:caption}` yields `caption`, so the
//! inserted text stays valid, editable Typst code. Only the tabstop and
//! choice markers themselves resolve away -- the editor has no way to
//! place the cursor at a tabstop, which is the one behavior this
//! expansion cannot carry over.
//!
//! Supported subset of the LSP snippet grammar:
//! - tabstops (`$1`, `${1}`), placeholders (`${1:default}`), and choices
//!   (`${1|a,b|}`) with the first choice selected;
//! - nested placeholders and choices inside placeholders;
//! - escapes `\$`, `\}`, `\\` in text, plus `\,` and `\|` in choice options;
//! - unknown variables (`$TM_FILENAME`, `${CLIPBOARD:default}`) resolve to
//!   nothing, and their default text is not inserted.
//!
//! Braces inside a placeholder default are ordinary text, not nested snippet
//! syntax: `${1:{field}` expands to `{field`. The client advertises
//! `snippetSupport` because this expansion handles the constructs tinymist
//! emits; the unsupported variable interpolation above is documented in
//! `client_capabilities`.

/// Expand an LSP snippet body to plain text.
///
/// Tabstops (`$1`, `${1}`) vanish, placeholders (`${1:default}`) yield their
/// default, choices (`${1|a,b|}`) take the first option, and nested
/// placeholders expand recursively. LSP escapes (`\$`, `\}`, `\\`, and in
/// choices `\,`, `\|`) pass through as the escaped character, and unknown
/// variable forms resolve to nothing rather than leaking syntax into the
/// buffer. Forms left unterminated stay as written.
pub fn expand_snippet(snippet: &str) -> String {
    let mut out = String::with_capacity(snippet.len());
    expand_into(snippet, &mut out);
    out
}

fn expand_into(snippet: &str, out: &mut String) {
    // The scanner walks bytes but only ever inspects the ASCII structural
    // ones (`$`, `{`, `}`, `\`); ordinary text -- including multi-byte
    // characters -- is copied as whole slices so UTF-8 survives intact.
    let bytes = snippet.as_bytes();
    let mut i = 0;
    let mut text_start = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() && matches!(bytes[i + 1], b'$' | b'}' | b'\\') => {
                out.push_str(&snippet[text_start..i]);
                out.push(bytes[i + 1] as char);
                i += 2;
                text_start = i;
            }
            b'$' => {
                out.push_str(&snippet[text_start..i]);
                match parse_form(snippet, i) {
                    Some((expanded, consumed)) => {
                        out.push_str(&expanded);
                        i += consumed;
                        text_start = i;
                    }
                    None => {
                        // Unterminated form: keep the remainder as written.
                        out.push_str(&snippet[i..]);
                        return;
                    }
                }
            }
            _ => i += 1,
        }
    }
    out.push_str(&snippet[text_start..]);
}

/// Parse the `$`-form starting at `start`, returning its expanded text and
/// the number of bytes consumed. Returns `None` for an unterminated braced
/// form so the caller can keep the raw remainder.
fn parse_form(snippet: &str, start: usize) -> Option<(String, usize)> {
    let bytes = snippet.as_bytes();
    let i = start + 1; // past '$'
    if i >= bytes.len() {
        return Some(("$".to_owned(), 1));
    }
    if bytes[i] == b'{' {
        return parse_braced(snippet, start);
    }
    if bytes[i].is_ascii_digit() {
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        return Some((String::new(), j - start));
    }
    if bytes[i] == b'_' || bytes[i].is_ascii_alphabetic() {
        let mut j = i;
        while j < bytes.len() && (bytes[j] == b'_' || bytes[j].is_ascii_alphanumeric()) {
            j += 1;
        }
        return Some((String::new(), j - start));
    }
    Some(("$".to_owned(), 1))
}

/// Parse a `${...}` form starting at `start` (the `$`).
fn parse_braced(snippet: &str, start: usize) -> Option<(String, usize)> {
    let bytes = snippet.as_bytes();
    let open = start + 1; // '{'
    let mut j = open + 1;
    while j < bytes.len() && bytes[j].is_ascii_digit() {
        j += 1;
    }
    let has_digits = j > open + 1;

    if has_digits {
        if j < bytes.len() && bytes[j] == b'}' {
            // `${1}`: bare tabstop.
            return Some((String::new(), j + 1 - start));
        }
        if j < bytes.len() && bytes[j] == b'|' {
            // `${1|a,b|}`: choice without a colon.
            let (first, end) = parse_choice(snippet, j)?;
            return Some((first, end - start));
        }
        if j < bytes.len() && bytes[j] == b':' {
            // `${1:default}`: placeholder. Only a colon introduces a
            // placeholder default; a leading `|` after the colon is ordinary
            // text, not a choice.
            let (expanded, close) = parse_body(snippet, j + 1)?;
            return Some((expanded, close + 1 - start));
        }
    }

    let next = bytes.get(open + 1).copied();
    if next.is_some_and(|b| b == b'_' || b.is_ascii_alphabetic()) {
        // Variable: `${NAME}` or `${NAME:default}`. The client cannot resolve
        // editor variables, so both forms expand to nothing.
        let mut k = open + 1;
        while k < bytes.len() && (bytes[k] == b'_' || bytes[k].is_ascii_alphanumeric()) {
            k += 1;
        }
        if k < bytes.len() && bytes[k] == b'}' {
            return Some((String::new(), k + 1 - start));
        }
        if k < bytes.len() && bytes[k] == b':' {
            let (_, close) = parse_body(snippet, k + 1)?;
            return Some((String::new(), close + 1 - start));
        }
        if k < bytes.len() && bytes[k] == b'|' {
            let (_, end) = parse_choice(snippet, k)?;
            return Some((String::new(), end - start));
        }
    }

    // Malformed or unknown braced form: consume through its closing brace
    // (honoring nested snippet forms) and emit nothing.
    let (_, close) = parse_body(snippet, open + 1)?;
    Some((String::new(), close + 1 - start))
}

/// Parse placeholder/default text starting at `start` until the unescaped
/// closing `}`. Returns the expanded text and the byte index of that `}`.
/// Braces inside text are literal unless they belong to a nested `$` form;
/// only an unescaped `}` closes the form.
fn parse_body(snippet: &str, start: usize) -> Option<(String, usize)> {
    let bytes = snippet.as_bytes();
    let mut out = String::new();
    let mut i = start;
    let mut text_start = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if i + 1 < bytes.len() && matches!(bytes[i + 1], b'$' | b'}' | b'\\') => {
                out.push_str(&snippet[text_start..i]);
                out.push(bytes[i + 1] as char);
                i += 2;
                text_start = i;
            }
            b'$' => {
                out.push_str(&snippet[text_start..i]);
                let (expanded, consumed) = parse_form(snippet, i)?;
                out.push_str(&expanded);
                i += consumed;
                text_start = i;
            }
            b'}' => {
                out.push_str(&snippet[text_start..i]);
                return Some((out, i));
            }
            _ => i += 1,
        }
    }
    None
}

/// Parse a choice list starting at the opening `|`, returning the unescaped
/// first option and the index just past the closing `|}`.
fn parse_choice(snippet: &str, open_pipe: usize) -> Option<(String, usize)> {
    let bytes = snippet.as_bytes();
    let mut i = open_pipe + 1;
    let first_start = i;
    let mut first_end: Option<usize> = None;
    while i < bytes.len() {
        match bytes[i] {
            b'\\'
                if i + 1 < bytes.len()
                    && matches!(bytes[i + 1], b'$' | b'}' | b'\\' | b',' | b'|') =>
            {
                i += 2;
            }
            b',' => {
                if first_end.is_none() {
                    first_end = Some(i);
                }
                i += 1;
            }
            b'|' if i + 1 < bytes.len() && bytes[i + 1] == b'}' => {
                let end = first_end.unwrap_or(i);
                let first = unescape_choice(&snippet[first_start..end]);
                return Some((first, i + 2));
            }
            _ => i += 1,
        }
    }
    None
}

/// Unescape the text of one choice option. In choice text `,` and `|` are
/// escapable in addition to the usual `$`, `}` and `\`.
fn unescape_choice(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut text_start = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 1 < bytes.len()
            && matches!(bytes[i + 1], b'$' | b'}' | b'\\' | b',' | b'|')
        {
            out.push_str(&text[text_start..i]);
            out.push(bytes[i + 1] as char);
            i += 2;
            text_start = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[text_start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_passes_through() {
        assert_eq!(expand_snippet("figure"), "figure");
        assert_eq!(
            expand_snippet("#set page(margin: 1cm)"),
            "#set page(margin: 1cm)"
        );
    }

    #[test]
    fn tabstops_disappear_and_placeholders_keep_their_default() {
        assert_eq!(expand_snippet("figure[${1:}]"), "figure[]");
        assert_eq!(expand_snippet("figure(${1:})"), "figure()");
        // Placeholder defaults stay: the inserted skeleton remains valid,
        // editable Typst code.
        assert_eq!(
            expand_snippet("link(${1:url})[${2:body}]"),
            "link(url)[body]"
        );
        assert_eq!(expand_snippet("${1}tail"), "tail");
        assert_eq!(expand_snippet("a$0b"), "ab");
    }

    #[test]
    fn nested_placeholders_expand_to_the_inner_default() {
        assert_eq!(expand_snippet("${1:outer ${2:inner}}"), "outer inner");
        assert_eq!(expand_snippet("${1:a${2|b,c|}d}"), "abd");
    }

    #[test]
    fn choices_take_the_first_option() {
        assert_eq!(expand_snippet("${1|left,right|}"), "left");
        assert_eq!(
            expand_snippet("${1:default|notachoice|}"),
            "default|notachoice|"
        );
    }

    #[test]
    fn choices_honor_escaped_commas_and_pipes() {
        assert_eq!(expand_snippet("${1|a\\,b,c|}"), "a,b");
        assert_eq!(expand_snippet("${1|a\\|b,c|}"), "a|b");
        assert_eq!(expand_snippet("${1|a\\\\,b|c|}"), "a\\");
        assert_eq!(expand_snippet("${1|first,second|}"), "first");
    }

    #[test]
    fn a_pipe_after_a_placeholder_colon_is_text_not_a_choice() {
        // `${1:|x}` is a placeholder whose default is literally `|x`; the
        // choice form is `${1|x|}` with the pipe directly after the digits.
        assert_eq!(expand_snippet("${1:|x}"), "|x");
        assert_eq!(expand_snippet("${1:|x,y|}"), "|x,y|");
        assert_eq!(expand_snippet("${1|:x|}"), ":x");
    }

    #[test]
    fn braces_in_placeholder_defaults_are_ordinary_text() {
        assert_eq!(expand_snippet("${1:{field}"), "{field");
        assert_eq!(expand_snippet("${1:{field}}"), "{field}");
        assert_eq!(expand_snippet("${1:fn {name}}"), "fn {name}");
        assert_eq!(expand_snippet("${1:a\\}b}"), "a}b");
    }

    #[test]
    fn escapes_pass_through_as_the_escaped_character() {
        assert_eq!(expand_snippet("a\\$b"), "a$b");
        assert_eq!(expand_snippet("a\\}b"), "a}b");
        assert_eq!(expand_snippet("a\\\\b"), "a\\b");
        // A backslash that escapes nothing is text.
        assert_eq!(expand_snippet("a\\nb"), "a\\nb");
    }

    #[test]
    fn unknown_variables_resolve_to_nothing() {
        assert_eq!(expand_snippet("$TM_FILENAME/x"), "/x");
        assert_eq!(expand_snippet("${CLIPBOARD}x"), "x");
        assert_eq!(expand_snippet("${TM_FILENAME:default}/x"), "/x");
    }

    #[test]
    fn unterminated_forms_stay_as_written() {
        assert_eq!(expand_snippet("a${1:b"), "a${1:b");
        assert_eq!(expand_snippet("a$"), "a$");
        assert_eq!(expand_snippet("a${1|left,right"), "a${1|left,right");
    }

    #[test]
    fn multibyte_text_survives_the_scan() {
        assert_eq!(expand_snippet("#图${1:注}释"), "#图注释");
        assert_eq!(expand_snippet("第${1}页"), "第页");
    }

    #[test]
    fn tinymist_figure_shapes_expand_cleanly() {
        // The exact shapes the tinymist probe returned (2026-12-21).
        assert_eq!(expand_snippet("figure"), "figure");
        assert_eq!(expand_snippet("figure[${1:}]"), "figure[]");
        assert_eq!(expand_snippet("figure(${1:})"), "figure()");
    }
}
