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

/// Headings of a Markdown document, in document order, following CommonMark:
///
/// - ATX headings may be indented by 0-3 spaces; four spaces start an
///   indented code block instead. The opening sequence is 1-6 `#` followed
///   by a space, a tab, or the end of the line, and an optional closing
///   sequence of `#`s preceded by a space/tab is removed from the title.
/// - Fenced code blocks open with 0-3 spaces of indentation, a run of at
///   least three backticks or tildes, and (for backtick fences) an info
///   string containing no backtick. They close only on a line with 0-3
///   spaces, the same marker, a run at least as long as the opener, and only
///   spaces/tabs afterwards. A four-backtick block therefore keeps a
///   three-backtick line as content. Lines inside a fence never count.
/// - The title is trimmed, so `##   标题` and `## 标题` yield the same entry.
///   Empty titles are not listed (the panel would show an invisible row);
///   setext headings (the underline style) are not extracted.
///
/// Lines follow tw-text's EOL-aware model, so CRLF and lone-CR documents
/// split exactly like LF ones.
pub fn markdown_outline(text: &str) -> Vec<OutlineEntry> {
    let mut entries = Vec::new();
    // The fence currently open: its marker character and the length of its
    // opening run. A fence closes on a line of the same character whose
    // run is at least as long and carries nothing else (the CommonMark
    // closing fence rule), so ``` never closes a ~~~ fence and a longer
    // opening run needs an equally long closer.
    let mut fence: Option<(char, usize)> = None;
    for line in tw_text::lines(text) {
        let content = line.content;
        let indent = content.bytes().take_while(|&byte| byte == b' ').count();
        if let Some((marker, open_len)) = fence {
            if indent <= 3 {
                let rest = &content[indent..];
                let run = rest.chars().take_while(|c| *c == marker).count();
                if run >= open_len
                    && rest[run..]
                        .bytes()
                        .all(|byte| byte == b' ' || byte == b'\t')
                {
                    fence = None;
                }
            }
            continue;
        }
        if indent <= 3 {
            let rest = &content[indent..];
            let marker = rest.chars().next().filter(|c| matches!(c, '`' | '~'));
            if let Some(marker) = marker {
                let run = rest.chars().take_while(|c| *c == marker).count();
                let info = &rest[run..];
                // A backtick fence's info string may not contain a backtick;
                // a tilde fence has no such restriction.
                if run >= 3 && (marker == '~' || !info.contains('`')) {
                    fence = Some((marker, run));
                    continue;
                }
            }
        }
        if indent > 3 {
            continue;
        }
        let rest = &content[indent..];
        let level = rest.bytes().take_while(|&byte| byte == b'#').count();
        if level == 0 || level > MAX_LEVEL || level >= rest.len() {
            continue;
        }
        // The opening sequence must be followed by a space/tab or end of
        // line; `#标签` is plain text.
        let after_open = &rest[level..];
        if !after_open.is_empty() && !after_open.starts_with(' ') && !after_open.starts_with('\t') {
            continue;
        }
        // Strip an optional closing sequence: trailing spaces/tabs, then a
        // trailing run of `#` only when it is preceded by a space/tab.
        let mut candidate = after_open.trim_end_matches([' ', '\t']);
        let without_hashes = candidate.trim_end_matches('#');
        if without_hashes.len() < candidate.len()
            && without_hashes
                .chars()
                .last()
                .is_some_and(|ch| ch == ' ' || ch == '\t')
        {
            candidate = without_hashes;
        }
        let title = candidate.trim();
        if title.is_empty() {
            continue;
        }
        entries.push(OutlineEntry {
            level,
            title: title.to_string(),
            byte: line.start,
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
        assert!(entries("    # 四个空格是代码\n").is_empty());
        assert_eq!(
            entries("#\t制表符也算\n"),
            vec![heading(1, "制表符也算", 0)]
        );
        // CommonMark allows up to three spaces before an ATX marker.
        let text = " # 一级\n  ## 二级\n   ### 三级\n";
        assert_eq!(
            entries(text),
            vec![
                heading(1, "一级", 0),
                heading(2, "二级", at(text, "## 二级") - 2),
                heading(3, "三级", at(text, "### 三级") - 3),
            ]
        );
    }

    #[test]
    fn closing_hash_sequences_are_removed_from_titles() {
        let text = "## 标题 ##\n# 一个#号 #\n### C# ###\n# 不是结尾####\n";
        assert_eq!(
            entries(text),
            vec![
                heading(2, "标题", 0),
                heading(1, "一个#号", at(text, "# 一个#号 #")),
                heading(3, "C#", at(text, "### C# ###")),
                heading(1, "不是结尾####", at(text, "# 不是结尾####")),
            ]
        );
    }

    #[test]
    fn fence_indentation_and_closing_rules_follow_commonmark() {
        // Four spaces cannot open a fence, so the heading after it is real
        // Markdown content, not code.
        let text = "    ```\n# 真标题\n    ```\n";
        assert_eq!(
            entries(text),
            vec![heading(1, "真标题", at(text, "# 真标题"))]
        );
        // Up to three spaces may indent the opener, while a closing fence
        // needs only spaces/tabs after its run and at least the opening
        // length.
        let text = "   ````\n```\n# 仍是代码\n`````   \n# 结束\n";
        assert_eq!(
            entries(text),
            vec![heading(1, "结束", at(text, "# 结束"))],
            "a shorter run stays code and the longer run closes it"
        );
        // A backtick info string may not contain a backtick, so this line is
        // not a fence opener.
        let text = "``` foo`bar\n# 是标题\n";
        assert_eq!(
            entries(text),
            vec![heading(1, "是标题", at(text, "# 是标题"))]
        );
    }

    #[test]
    fn crlf_and_cr_line_endings_work_like_lf() {
        let crlf = "# 标题\r\n## 小节\r\n";
        assert_eq!(
            entries(crlf),
            vec![
                heading(1, "标题", 0),
                heading(2, "小节", at(crlf, "## 小节")),
            ]
        );
        let cr = "# 标题\r## 小节\r";
        assert_eq!(
            entries(cr),
            vec![heading(1, "标题", 0), heading(2, "小节", at(cr, "## 小节")),]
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
