//! Insert-menu primitives as pure text transforms.
//!
//! Mirrors [`crate::format`]: every function takes the buffer text plus a
//! byte range and returns an [`EditPlan`] the caller applies as one
//! undoable step. Nothing here touches GPUI or the filesystem, so the whole
//! module is unit-testable; the workspace owns the path strategy and the
//! copying of picked images.
//!
//! Conventions shared with the format module:
//!
//! - A range is valid when `start <= end <= text.len()` and both ends sit on
//!   char boundaries. Invalid ranges yield a no-op plan whose selection is
//!   clamped onto a valid character boundary, so callers can forward raw
//!   editor state unfiltered and always apply the returned [`EditPlan`].
//! - A snippet may carry `|` cursor markers: the returned selection points
//!   at the first marker's position and the markers themselves never land
//!   in the document. Without a marker the selection collapses at the end
//!   of the inserted text.

use std::ops::Range;
use std::path::Path;

use tw_text::is_valid_range;

pub use crate::plan::escape_typst_string;
use crate::plan::{EditPlan, safe_range};

/// 行内公式：光标落在两个美元符号之间。
pub const INLINE_MATH: &str = "$|$";

/// 独立公式块：光标落在中间的内容行上。
pub const BLOCK_MATH: &str = "$ \n| \n$";

/// 大纲占位：插入后光标紧跟参数列表，便于继续调整参数。
pub const OUTLINE: &str = "#outline(depth: 3)|";

/// 水平分隔线：Typst 的 `#line(length: 100%)`。
pub const HORIZONTAL_RULE: &str = "#line(length: 100%)|";

/// Insert a snippet at the given range, replacing the selected text.
///
/// The `|` characters inside `snippet` are cursor markers, not content: the
/// first one fixes where the selection collapses, and all of them are
/// stripped from the text that lands in the document. A non-empty `range`
/// is replaced outright (the caller decides whether that is wanted; wrapping
/// callers use [`wrap_selection_with`] instead).
///
/// # Panics
///
/// Never: an invalid `range` yields a no-op plan.
pub fn insert_snippet(text: &str, range: Range<usize>, snippet: &str) -> EditPlan {
    if !is_valid_range(text, range.clone()) {
        let selection = safe_range(text, range);
        return EditPlan {
            replaced: selection.start..selection.start,
            replacement: String::new(),
            selection,
        };
    }
    let marker = snippet.find('|');
    let replacement = snippet.replace('|', "");
    // Everything before the first marker is byte-identical in the stripped
    // snippet, so the marker's byte offset doubles as the insertion offset.
    let anchor = range.start + marker.unwrap_or(replacement.len());
    EditPlan {
        replaced: range,
        replacement,
        selection: anchor..anchor,
    }
}

/// Insert literal text without interpreting `|` or any other character as
/// metadata. External content such as URLs, link labels and file names must
/// use this entry point so their bytes are preserved verbatim.
///
/// The caret collapses at the end of the inserted text. Invalid ranges yield
/// a no-op plan.
pub fn insert_literal(text: &str, range: Range<usize>, literal: &str) -> EditPlan {
    if !is_valid_range(text, range.clone()) {
        let selection = safe_range(text, range);
        return EditPlan {
            replaced: selection.start..selection.start,
            replacement: String::new(),
            selection,
        };
    }
    let anchor = range.start + literal.len();
    EditPlan {
        replaced: range,
        replacement: literal.to_string(),
        selection: anchor..anchor,
    }
}

/// Wrap the selection between `prefix` and `suffix`, keeping the wrapped
/// text selected.
///
/// Unlike the toggling wraps in [`crate::format`] this always wraps; the
/// link command uses it to turn the selection into the display text of a
/// `#link("...")[...]` call.
///
/// # Panics
///
/// Never: an invalid `range` yields a no-op plan.
pub fn wrap_selection_with(
    text: &str,
    range: Range<usize>,
    prefix: &str,
    suffix: &str,
) -> EditPlan {
    if !is_valid_range(text, range.clone()) {
        let selection = safe_range(text, range);
        return EditPlan {
            replaced: selection.start..selection.start,
            replacement: String::new(),
            selection,
        };
    }
    let mut replacement =
        String::with_capacity(prefix.len() + (range.end - range.start) + suffix.len());
    replacement.push_str(prefix);
    replacement.push_str(&text[range.start..range.end]);
    replacement.push_str(suffix);
    // Offsets first: `Range` is not `Copy`, so `range` moves into the plan.
    let inner = (range.start + prefix.len())..(range.end + prefix.len());
    EditPlan {
        replaced: range,
        replacement,
        selection: inner,
    }
}

/// Largest accepted row or column count for [`table_skeleton`]. The table
/// dialog and agent boundary use the same ceiling; clamping here as well
/// keeps direct callers from allocating an unbounded grid.
pub const TABLE_DIMENSION_MAX: usize = 20;

/// Build a directly compilable `#table(...)` skeleton with a header row.
///
/// `rows` counts every row including the header, so `rows = 3` yields one
/// header row plus two data rows and `rows: 3` in the call. `rows` and
/// `cols` are clamped into `1..=TABLE_DIMENSION_MAX`: zero-dimension tables
/// cannot compile, and an unbounded grid from a direct caller could exhaust
/// memory. Interactive callers validate the dimensions first and report an
/// error instead of silently clamping.
pub fn table_skeleton(rows: usize, cols: usize) -> String {
    let rows = rows.clamp(1, TABLE_DIMENSION_MAX);
    let cols = cols.clamp(1, TABLE_DIMENSION_MAX);
    let mut out = format!("#table(\n  columns: {cols},\n  rows: {rows},\n");
    // Header row: one labeled placeholder cell per column.
    out.push_str("  ");
    for col in 1..=cols {
        out.push_str(&format!("[表头 {col}]"));
        if col < cols {
            out.push_str(", ");
        }
    }
    out.push_str(",\n");
    // Data rows: empty cells the user fills in. The loop body only runs
    // when there is at least one data row, so each one ends with a comma.
    for _ in 1..rows {
        out.push_str("  ");
        for col in 1..=cols {
            out.push_str("[ ]");
            if col < cols {
                out.push_str(", ");
            }
        }
        out.push_str(",\n");
    }
    out.push(')');
    out
}

/// Image formats the insert command accepts. The native picker cannot
/// filter by extension, so the check runs after the pick; `jpeg` is listed
/// alongside `jpg` because both spellings occur in the wild.
pub fn is_supported_image(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "svg")
    )
}

/// The `#image(...)` call for a document-relative asset reference, sized to
/// a sensible default width.
pub fn image_snippet(reference: &str) -> String {
    format!("#image(\"{}\", width: 80%)", escape_typst_string(reference))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply a plan to the whole document the way the editor does.
    fn applied(text: &str, plan: &EditPlan) -> String {
        let mut out = String::new();
        out.push_str(&text[..plan.replaced.start]);
        out.push_str(&plan.replacement);
        out.push_str(&text[plan.replaced.end..]);
        out
    }

    // ------------------------------------------------------------------
    // insert_snippet
    // ------------------------------------------------------------------

    #[test]
    fn inline_math_inserts_at_the_cursor_with_the_selection_inside() {
        let plan = insert_snippet("ab", 1..1, INLINE_MATH);
        assert_eq!(plan.replaced, 1..1);
        assert_eq!(plan.replacement, "$$", "the marker goes, the dollars stay");
        assert_eq!(plan.selection, 2..2, "the cursor lands between the dollars");
        assert_eq!(applied("ab", &plan), "a$$b");
    }

    #[test]
    fn snippet_replaces_a_non_empty_selection() {
        let plan = insert_snippet("选中内容", 0..12, INLINE_MATH);
        assert_eq!(plan.replaced, 0..12);
        assert_eq!(applied("选中内容", &plan), "$$");
        assert_eq!(plan.selection, 1..1);
    }

    #[test]
    fn block_math_marker_sits_on_the_content_line() {
        let plan = insert_snippet("x", 1..1, BLOCK_MATH);
        assert_eq!(plan.replacement, "$ \n \n$");
        assert_eq!(
            plan.selection,
            4..4,
            "cursor on the middle line, before the space"
        );
        assert_eq!(applied("x", &plan), "x$ \n \n$");
    }

    #[test]
    fn tailless_snippets_collapse_at_the_end_of_the_insertion() {
        let plan = insert_snippet("", 0..0, OUTLINE);
        assert_eq!(plan.replacement, "#outline(depth: 3)");
        assert_eq!(
            plan.selection,
            18..18,
            "no marker: cursor after the snippet"
        );
        assert_eq!(
            insert_snippet("", 0..0, HORIZONTAL_RULE).replacement,
            "#line(length: 100%)"
        );
    }

    #[test]
    fn every_marker_is_stripped_and_the_first_one_wins() {
        let plan = insert_snippet("", 0..0, "a|b|c");
        assert_eq!(plan.replacement, "abc");
        assert_eq!(plan.selection, 1..1);
        assert_eq!(applied("", &plan), "abc");
    }

    #[test]
    fn literal_insertion_preserves_pipes_in_external_content() {
        let link = insert_literal("", 0..0, "#link(\"https://x\")[a|b]");
        assert_eq!(link.replacement, "#link(\"https://x\")[a|b]");
        assert_eq!(link.selection, 23..23);

        let image = insert_literal("x", 0..1, "#image(\"assets/a|b.png\")");
        assert_eq!(applied("x", &image), "#image(\"assets/a|b.png\")");
        assert_eq!(image.selection, 24..24);
    }

    #[test]
    fn snippet_inserts_on_cjk_char_boundaries() {
        // 你 is three bytes; inserting after it keeps the boundaries intact.
        let plan = insert_snippet("你好", 3..3, INLINE_MATH);
        assert_eq!(applied("你好", &plan), "你$$好");
        assert_eq!(plan.selection, 4..4);
    }

    /// A deliberately reversed range, used to exercise the invalid-input
    /// policy without tripping the reversed-range-literal lint.
    fn reversed(start: usize, end: usize) -> Range<usize> {
        start..end
    }

    #[test]
    fn snippet_invalid_ranges_yield_a_noop_plan() {
        for range in [reversed(3, 1), 0..4] {
            let plan = insert_snippet("abc", range.clone(), INLINE_MATH);
            assert_eq!(plan.replacement, "");
            // The no-op plan still has an applicable, clamped selection and
            // replaces an empty valid span rather than the invalid range.
            assert!(plan.selection.end <= 3);
            assert!(plan.replaced.start <= 3 && plan.replaced.start == plan.replaced.end);
            assert_eq!(plan.replaced.start, plan.selection.start);
            assert_eq!(applied("abc", &plan), "abc");
        }
        // Byte 1 sits inside 你, so the range is not char-aligned.
        let plan = insert_snippet("你好", 1..3, INLINE_MATH);
        assert_eq!(plan.replacement, "");
        assert!(plan.selection.end <= "你好".len());
    }

    // ------------------------------------------------------------------
    // wrap_selection_with
    // ------------------------------------------------------------------

    #[test]
    fn wrap_keeps_the_wrapped_text_selected() {
        let plan = wrap_selection_with("正文", 0..6, "#link(\"u\")[", "]");
        assert_eq!(plan.replacement, "#link(\"u\")[正文]");
        assert_eq!(plan.selection, 11..17, "the inner text stays selected");
        assert_eq!(applied("正文", &plan), "#link(\"u\")[正文]");
    }

    #[test]
    fn wrap_with_an_empty_selection_inserts_an_empty_pair() {
        let plan = wrap_selection_with("ab", 1..1, "[", "]");
        assert_eq!(plan.replacement, "[]");
        assert_eq!(plan.selection, 2..2);
    }

    #[test]
    fn wrap_invalid_range_yields_a_noop_plan() {
        let plan = wrap_selection_with("abc", 2..9, "[", "]");
        assert_eq!(plan.replacement, "");
        assert_eq!(plan.selection, 2..3);
        assert_eq!(plan.replaced, 2..2);
        assert_eq!(applied("abc", &plan), "abc");
    }

    // ------------------------------------------------------------------
    // table_skeleton
    // ------------------------------------------------------------------

    #[test]
    fn skeleton_matches_the_requested_shape_exactly() {
        let skeleton = table_skeleton(3, 2);
        assert_eq!(
            skeleton,
            "#table(\n  columns: 2,\n  rows: 3,\n  [表头 1], [表头 2],\n  [ ], [ ],\n  [ ], [ ],\n)"
        );
    }

    #[test]
    fn skeleton_single_row_is_header_only() {
        let skeleton = table_skeleton(1, 3);
        assert_eq!(
            skeleton,
            "#table(\n  columns: 3,\n  rows: 1,\n  [表头 1], [表头 2], [表头 3],\n)"
        );
    }

    #[test]
    fn skeleton_zero_dimensions_saturate_to_one() {
        assert_eq!(table_skeleton(0, 0), table_skeleton(1, 1));
        assert_eq!(
            table_skeleton(0, 0),
            "#table(\n  columns: 1,\n  rows: 1,\n  [表头 1],\n)"
        );
    }

    #[test]
    fn skeleton_clamps_oversized_dimensions_before_allocating() {
        let capped = table_skeleton(TABLE_DIMENSION_MAX, TABLE_DIMENSION_MAX);
        assert_eq!(
            table_skeleton(usize::MAX, usize::MAX),
            capped,
            "huge dimensions clamp to the shared ceiling instead of looping"
        );
        assert!(capped.contains(&format!("columns: {TABLE_DIMENSION_MAX}")));
        assert!(capped.contains(&format!("rows: {TABLE_DIMENSION_MAX}")));
        assert_eq!(
            capped.matches("[ ]").count(),
            (TABLE_DIMENSION_MAX - 1) * TABLE_DIMENSION_MAX
        );
    }

    #[test]
    fn skeleton_cell_counts_follow_rows_and_cols() {
        let skeleton = table_skeleton(4, 5);
        assert_eq!(
            skeleton.matches("[表头").count(),
            5,
            "one header cell per column"
        );
        assert_eq!(
            skeleton.matches("[ ]").count(),
            15,
            "three data rows times five columns"
        );
        assert!(skeleton.contains("columns: 5"));
        assert!(skeleton.contains("rows: 4"));
    }

    // ------------------------------------------------------------------
    // image assets
    // ------------------------------------------------------------------

    #[test]
    fn supported_images_are_png_jpg_and_svg() {
        use std::path::Path;
        for name in ["a.png", "b.PNG", "c.jpg", "d.JPG", "e.jpeg", "f.svg"] {
            assert!(is_supported_image(Path::new(name)), "{name}");
        }
        for name in ["a.gif", "b.webp", "c", "d.typ", "e."] {
            assert!(!is_supported_image(Path::new(name)), "{name}");
        }
    }

    // ------------------------------------------------------------------
    // escaping
    // ------------------------------------------------------------------

    #[test]
    fn escaping_takes_care_of_backslash_and_quote_only() {
        assert_eq!(escape_typst_string("plain"), "plain");
        assert_eq!(escape_typst_string("a\"b\\c"), "a\\\"b\\\\c");
        // Multi-byte characters pass through untouched.
        assert_eq!(escape_typst_string("图片.png"), "图片.png");
    }
}
