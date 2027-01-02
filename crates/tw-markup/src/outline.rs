//! Document outline extraction: the heading entries the outline sidebar
//! lists, parsed from the raw source with line-level scans.
//!
//! The parser is a pure function over the document text, scanning line by
//! line with the shared Typst marker rules: a run of `=` at column zero
//! followed by Typst's `space_or_end` (Unicode whitespace, end of line, or a
//! comment start) and a title, or a bare run of `=` (a heading marker still
//! being typed). One deliberate deviation: the title is trimmed and leading
//! markup comments are skipped, so `=   标题`, `= \t标题` and `= /* c */ 标题`
//! yield the same entry the way typst collapses the whitespace after the
//! marker. A line whose start lies inside any Typst raw segment - inline
//! raw, triple-backtick blocks, longer backtick runs, or an unterminated
//! raw segment - never parses as a heading; the raw spans come from the
//! shared syntax scanner rather than a line-leading fence toggle.

use crate::typst::{TypstFacts, heading_of_line};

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

/// Parse the document outline: one entry per heading, in document order.
///
/// Lines are scanned left to right using the shared EOL-aware line model, so
/// a `= 标题` line inside raw content is code, not a heading, and headings
/// resume once the raw segment closes. Deeper-than-six markers are reported
/// at [`MAX_LEVEL`].
pub fn outline(text: &str) -> Vec<OutlineEntry> {
    let mut entries = Vec::new();
    let facts = TypstFacts::parse(text);
    for line in tw_text::lines(text) {
        if facts.line_start_in_raw(line.start) {
            continue;
        }
        if let Some((level, title)) = heading_of_line(line.content) {
            entries.push(OutlineEntry {
                level: level.min(MAX_LEVEL),
                title,
                byte: line.start,
            });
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

    #[test]
    fn inline_raw_and_longer_backtick_runs_follow_typst_raw_rules() {
        // A single-line inline raw hides only its own content.
        let text = "`= 不是标题`\n= 真标题\n";
        assert_eq!(
            entries(text),
            vec![heading(1, "真标题", at(text, "= 真标题"))]
        );
        // Four backticks open a block that a three-backtick line does not
        // close; the heading inside is code, and headings resume after the
        // four-backtick closer.
        let text = "````\n```\n= 假\n```\n````\n= 真\n";
        assert_eq!(entries(text), vec![heading(1, "真", at(text, "= 真"))]);
        // Inline raw inside a heading title does not hide the line start.
        assert_eq!(
            entries("= `code` 标题\n"),
            vec![heading(1, "`code` 标题", 0)]
        );
    }

    #[test]
    fn marker_separators_follow_the_typst_lexer() {
        // Tab, Unicode whitespace, end of line and comment starts all satisfy
        // `space_or_end`.
        let text = "=\t制表符\n=\u{3000}全角空格\n=// 行注释\n= /* 块注释 */ 标题\n";
        assert_eq!(
            entries(text),
            vec![
                heading(1, "制表符", 0),
                heading(1, "全角空格", at(text, "=\u{3000}全角空格")),
                heading(1, "", at(text, "=// 行注释")),
                heading(1, "标题", at(text, "= /* 块注释 */ 标题")),
            ]
        );
        // `=x` is still plain text.
        assert!(entries("=x\n").is_empty());
    }

    fn at(text: &str, needle: &str) -> usize {
        text.find(needle).expect("needle present")
    }
}
