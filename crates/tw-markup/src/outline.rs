//! Document outline extraction: the heading entries the outline sidebar
//! lists, parsed from the raw source with line-level scans.
//!
//! The parser is a pure function over the document text, scanning line by
//! line for the two shapes typst gives a heading: a run of `=` at column
//! zero followed by a space and a title, and a bare run of `=` (a heading
//! marker still being typed). One deliberate deviation: the title is
//! trimmed, so `=   标题` and `= 标题` yield the same entry the way typst
//! collapses the whitespace after the marker. Lines inside a fenced raw
//! block (` ``` `) never parse as headings, because the fence state is
//! tracked while scanning.

/// Deepest heading level the outline reports; typst renders deeper markers
/// the same way, so they are clamped here.
pub const MAX_LEVEL: usize = 6;

/// One heading in the document outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    /// Heading level 1-6 (`=` count, clamped at [`MAX_LEVEL`]).
    pub level: usize,
    /// Title text after the marker, trimmed; empty for a bare `=` run.
    pub title: String,
    /// Byte offset of the heading line's start in the full text, ready to
    /// become a jump target for a caret move.
    pub byte: usize,
}

/// A line's shape as far as heading detection cares.
enum LineShape {
    /// Opens or closes a fenced raw block (` ``` `, optionally with an info
    /// string such as ` ```rust `).
    Fence,
    /// A heading with the given level and trimmed title.
    Heading(usize, String),
    /// Anything else.
    Other,
}

/// Classify one line (without its trailing newline).
fn classify(line: &str) -> LineShape {
    let trimmed = line.trim_end();
    if trimmed.trim_start().starts_with("```") {
        return LineShape::Fence;
    }
    // Regex anchor `^`: leading whitespace disqualifies the line, matching
    // how typst only reads a heading marker at column zero.
    if !trimmed.starts_with('=') {
        return LineShape::Other;
    }
    let level = trimmed.bytes().take_while(|&b| b == b'=').count();
    let rest = &trimmed[level..];
    // `^(=+) (.+)$` needs the separating whitespace; `^(=+)$` is the bare
    // form with an empty title. `=foo` (no space) is plain text.
    if rest.is_empty() || rest.starts_with([' ', '\t']) {
        // `starts_with('=')` above guarantees level >= 1; typst renders
        // anything deeper than six the same, so clamp it.
        LineShape::Heading(level.min(MAX_LEVEL), rest.trim().to_string())
    } else {
        LineShape::Other
    }
}

/// Parse the document outline: one entry per heading, in document order.
///
/// Lines are scanned left to right with a fence toggle, so a `= 标题` line
/// inside a ` ``` ` block is code, not a heading, and headings resume once
/// the block closes.
pub fn outline(text: &str) -> Vec<OutlineEntry> {
    let mut entries = Vec::new();
    let mut in_fence = false;
    // Line starts come from tw-text, the single line-splitting authority,
    // so heading offsets cannot drift from how the rest of the app splits
    // lines.
    for (line_start, line) in tw_text::line_starts(text).into_iter().zip(text.split('\n')) {
        match classify(line) {
            LineShape::Fence => in_fence = !in_fence,
            LineShape::Heading(level, title) if !in_fence => {
                entries.push(OutlineEntry {
                    level,
                    title,
                    byte: line_start,
                });
            }
            _ => {}
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flatten the outline into `(level, title, byte)` tuples for compact
    /// assertions. Titles are owned: the parse result never outlives them.
    fn entries(text: &str) -> Vec<(usize, String, usize)> {
        outline(text)
            .into_iter()
            .map(|entry| (entry.level, entry.title, entry.byte))
            .collect()
    }

    /// The owned-tuple expectation for one heading.
    fn heading(level: usize, title: &str, byte: usize) -> (usize, String, usize) {
        (level, title.to_string(), byte)
    }

    #[test]
    fn parses_multi_level_headings_with_byte_offsets() {
        // Offsets: "= A\n" is 4 bytes, "text\n" is 5, "== B\n" starts at 9.
        assert_eq!(
            entries("= A\ntext\n== B\n== C"),
            vec![heading(1, "A", 0), heading(2, "B", 9), heading(2, "C", 14)],
            "one entry per heading, byte at the line start"
        );
    }

    #[test]
    fn cjk_titles_survive_the_parse() {
        // "= 你好" is 8 bytes, so the second line starts at 9.
        assert_eq!(
            entries("= 你好\n== 世界"),
            vec![heading(1, "你好", 0), heading(2, "世界", 9)]
        );
    }

    #[test]
    fn empty_text_has_no_entries() {
        assert!(outline("").is_empty());
        assert!(outline("\n\n\n").is_empty());
    }

    #[test]
    fn code_fence_content_is_not_a_heading() {
        // "= 真\n" (6) + "```rust\n" (8) + "= 假\n" (6) + "== 也假\n" (10)
        // + "```\n" (4): the last heading line starts at 34.
        assert_eq!(
            entries("= 真\n```rust\n= 假\n== 也假\n```\n== 真二级\n"),
            vec![heading(1, "真", 0), heading(2, "真二级", 34)],
            "fenced `=` lines are code; headings resume after the fence"
        );
        // An unterminated fence swallows the rest of the document.
        assert!(entries("```typ\n= 不算\n").is_empty());
        assert_eq!(
            entries("= 首页\n```\n= 围栏内\n```\n= 尾页\n"),
            vec![heading(1, "首页", 0), heading(1, "尾页", 29)],
            "the closing fence re-enables headings"
        );
    }

    #[test]
    fn bare_marker_lines_count_as_empty_headings() {
        // The bare `^(=+)$` form: a marker the user has not typed a title
        // for yet still navigates.
        assert_eq!(
            entries("==\ntext\n= \n"),
            vec![heading(2, "", 0), heading(1, "", 8)],
            "bare `==` and a marker with only a space both parse"
        );
    }

    #[test]
    fn non_heading_lookalikes_are_rejected() {
        // No space after the marker: plain text in typst too.
        assert!(outline("=not-a-heading\n==also-not\n").is_empty());
        // Indented marker: the `^` anchor rejects it.
        assert!(outline("  = 缩进的不算\n").is_empty());
        // Inline code spans are not fences, so the heading after them stands.
        assert_eq!(
            entries("`=` 不是围栏\n= 标题\n"),
            vec![heading(1, "标题", 17)]
        );
    }

    #[test]
    fn deep_markers_clamp_at_level_six() {
        let all = outline("======= 七个等号\n");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].level, MAX_LEVEL);
        assert_eq!(
            entries("====== 六个等号\n"),
            vec![heading(6, "六个等号", 0)]
        );
    }

    #[test]
    fn trailing_whitespace_and_crlf_do_not_break_titles() {
        assert_eq!(
            entries("= 标题  \n== 小节\r\n"),
            vec![heading(1, "标题", 0), heading(2, "小节", 11)],
            "trailing spaces and a CR are trimmed away"
        );
    }
}
