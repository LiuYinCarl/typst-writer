//! Markdown outline extraction: the `#` ATX headings of a document, as the
//! outline panel and jump show them.
//!
//! Pure functions like [`crate::outline::outline`]: a single pass over the
//! text, no rope or GPUI.

use crate::outline::OutlineEntry;

/// Deepest heading level the outline reports, shared with the Typst
/// outline: Markdown offers `#` through `######`, so nothing is clamped in
/// practice, but the type stays the one the panel already renders.
const MAX_LEVEL: usize = 6;

/// Headings of a Markdown document, in document order. An ATX heading is
/// a line whose first non-blank characters are 1-6 `#` followed by a space
/// and the title; indented headings do not exist in Markdown, so leading
/// whitespace disqualifies the line like the Typst outline's column-zero
/// rule. The title is trimmed, `##   标题` and `## 标题` yield the same
/// entry. Lines inside a fenced code block never count, whichever of
/// ``` or ~~~ opened it and whichever closes it; a `#` comment inside a
/// fence is code, not a heading. Setext headings (the underline style) are
/// not extracted: the outline shows the six ATX levels only.
pub fn markdown_outline(text: &str) -> Vec<OutlineEntry> {
    let mut entries = Vec::new();
    // The fence currently open: its marker character and the length of its
    // opening run. A fence closes on a line of the same character whose
    // run is at least as long and carries nothing else (the CommonMark
    // closing fence rule), so ``` never closes a ~~~ fence and a longer
    // opening run needs an equally long closer.
    let mut fence: Option<(char, usize)> = None;
    // Line starts come from tw-text, the single line-splitting authority,
    // so heading offsets cannot drift from how the rest of the app splits
    // lines.
    for (line_start, line) in tw_text::line_starts(text).into_iter().zip(text.split('\n')) {
        let trimmed = line.trim_end();
        let bare = trimmed.trim_start();
        if let Some((marker, open_len)) = fence {
            let run = bare.chars().take_while(|c| *c == marker).count();
            if run >= open_len && bare[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        // An opening fence is a run of at least three backticks or tildes;
        // unlike a closer it may carry an info string after the run
        // (```rust), so only the run itself is checked.
        let open = bare
            .chars()
            .next()
            .filter(|c| matches!(c, '`' | '~'))
            .map(|c| (c, bare.chars().take_while(|c2| *c2 == c).count()))
            .filter(|(_, run)| *run >= 3);
        if let Some((marker, run)) = open {
            fence = Some((marker, run));
            continue;
        }
        let level = trimmed.bytes().take_while(|b| *b == b'#').count();
        if level == 0 || level > MAX_LEVEL || level >= trimmed.len() {
            continue;
        }
        let Some(title) = trimmed[level..].strip_prefix([' ', '\t']) else {
            continue;
        };
        let title = title.trim();
        if title.is_empty() {
            continue;
        }
        entries.push(OutlineEntry {
            level,
            title: title.to_string(),
            byte: line_start,
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(text: &str) -> Vec<(usize, String, usize)> {
        markdown_outline(text)
            .into_iter()
            .map(|entry| (entry.level, entry.title, entry.byte))
            .collect()
    }

    fn heading(level: usize, title: &str, byte: usize) -> (usize, String, usize) {
        (level, title.to_string(), byte)
    }

    /// The offset of the heading line, computed from the text instead of
    /// hand-counted (CJK titles are three bytes per character).
    fn at(text: &str, line: &str) -> usize {
        text.find(line).expect("line present")
    }

    #[test]
    fn atx_headings_report_level_title_and_offset() {
        let text = "前言\n\n# 顶层\n## 第二章\n###### 最深\n";
        assert_eq!(
            entries(text),
            vec![
                heading(1, "顶层", at(text, "# 顶层")),
                heading(2, "第二章", at(text, "## 第二章")),
                heading(6, "最深", at(text, "###### 最深")),
            ]
        );
    }

    #[test]
    fn seven_or_more_hashes_are_not_a_heading() {
        assert!(entries("####### 七个\n").is_empty());
        assert_eq!(entries("###### 六个\n"), vec![heading(6, "六个", 0)]);
    }

    #[test]
    fn the_hash_run_needs_a_space_before_the_title() {
        assert!(entries("#标签\n").is_empty(), "a bare run is plain text");
        assert!(entries("#\n").is_empty(), "a bare marker has no title");
        assert!(
            entries(" # 缩进的不算\n").is_empty(),
            "headings sit at column zero"
        );
        assert_eq!(
            entries("#\t制表符也算\n"),
            vec![heading(1, "制表符也算", 0)]
        );
    }

    #[test]
    fn titles_are_trimmed() {
        assert_eq!(
            entries("##   两边都有空格   \n"),
            vec![heading(2, "两边都有空格", 0)]
        );
    }

    #[test]
    fn headings_inside_a_fence_do_not_count() {
        let text = "# 真标题\n```rust\n# 注释不是标题\n~~~\n# 也不算\n```\n# 又是真标题\n";
        assert_eq!(
            entries(text),
            vec![
                heading(1, "真标题", 0),
                heading(1, "又是真标题", at(text, "# 又是真标题"))
            ]
        );
    }

    #[test]
    fn a_fence_closes_only_on_its_own_marker() {
        let text = "~~~\n# 在波浪围栏里\n```\n# 在嵌套反引号里，波浪围栏未关\n~~~\n# 关了\n";
        assert_eq!(
            entries(text),
            vec![heading(1, "关了", at(text, "# 关了")),],
            "both # lines sit inside the ~~~ fence: ``` is not its closer"
        );
    }

    #[test]
    fn an_empty_fence_marker_line_does_not_end_the_scan() {
        let text = "```\n# 在围栏里\n```\n# 出来了\n";
        assert_eq!(
            entries(text),
            vec![heading(1, "出来了", at(text, "# 出来了"))]
        );
    }

    #[test]
    fn setext_underlines_are_not_extracted() {
        let text = "标题\n===\n正文\n---\n";
        assert!(entries(text).is_empty());
    }
}
