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

/// Expand an LSP snippet body to plain text.
///
/// Tabstops (`$1`, `$0`, `${1}`) vanish, placeholders (`${1:default}`)
/// yield their default, choices (`${1|a,b|}`) take the first option, and
/// nested placeholders expand recursively. LSP escapes (`\$`, `\}`, `\\`)
/// pass through as the escaped character, and unknown variable forms
/// resolve to nothing rather than leaking syntax into the buffer.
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
                i += expand_placeholder(snippet, i, out);
                text_start = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&snippet[text_start..]);
}

/// Expand one `$`-form at `start`, pushing the resolved text and returning
/// the number of bytes consumed.
fn expand_placeholder(snippet: &str, start: usize, out: &mut String) -> usize {
    let bytes = snippet.as_bytes();
    let i = start + 1; // past '$'
    if i >= bytes.len() {
        out.push('$');
        return 1;
    }
    if bytes[i] == b'{' {
        // ${...}: find the matching close brace, honoring escapes.
        let mut depth = 1usize;
        let mut j = i + 1;
        while j < bytes.len() {
            match bytes[j] {
                b'\\' if j + 1 < bytes.len() => j += 2,
                b'{' => {
                    depth += 1;
                    j += 1;
                }
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    j += 1;
                }
                _ => j += 1,
            }
        }
        if depth != 0 {
            // Unterminated form: keep the text as written.
            out.push_str(&snippet[start..]);
            return snippet.len() - start;
        }
        let body = &snippet[i + 1..j];
        expand_braced(body, out);
        return j + 1 - start;
    }
    // Bare form: `$` followed by a number (tabstop) or an identifier
    // (variable). Tabstops resolve away; unknown variables resolve to
    // nothing.
    if bytes[i].is_ascii_digit() {
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        return j - start;
    }
    if bytes[i] == b'_' || bytes[i].is_ascii_alphabetic() {
        let mut j = i;
        while j < bytes.len() && (bytes[j] == b'_' || bytes[j].is_ascii_alphanumeric()) {
            j += 1;
        }
        return j - start;
    }
    out.push('$');
    1
}

/// Expand the body of a `${...}` form: `tabstop`, `tabstop:placeholder`,
/// `tabstop|a,b,c|`, or a variable name.
fn expand_braced(body: &str, out: &mut String) {
    if body.chars().all(|c| c.is_ascii_digit()) {
        return; // bare `${1}`: no default text
    }
    if let Some((head, rest)) = body.split_once(':')
        && head.chars().all(|c| c.is_ascii_digit())
    {
        // Placeholder: keep the default text (it may itself contain
        // nested placeholders).
        if let Some(choice_list) = rest.strip_prefix('|') {
            // `${1|a,b|}` after a colon: the pipes delimit a
            // comma-separated option list; the first option wins.
            if let Some(first) = choice_list.split(',').next() {
                expand_into(first, out);
            }
            return;
        }
        expand_into(rest, out);
        return;
    }
    if let Some((_, choice_list)) = body.split_once('|') {
        // Choice without a colon (`${1|a,b|}`): the pipes delimit the
        // comma-separated options; the first option wins.
        if let Some(first) = choice_list.split(',').next() {
            expand_into(first, out);
        }
    }
    // Anything else is an unknown variable: nothing.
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
    }

    #[test]
    fn unterminated_forms_stay_as_written() {
        assert_eq!(expand_snippet("a${1:b"), "a${1:b");
        assert_eq!(expand_snippet("a$"), "a$");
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
