//! Insert-menu primitives: snippets and image assets as pure transforms.
//!
//! Mirrors [`crate::format`]: every function takes the buffer text plus a
//! byte range and returns an [`EditPlan`] the workspace applies as one
//! undoable step through `WorkspaceView::apply_format`. Nothing here touches
//! GPUI, so the whole module is unit-testable.
//!
//! Conventions shared with the format module:
//!
//! - A range is valid when `start <= end <= text.len()` and both ends sit on
//!   char boundaries. Invalid ranges yield a no-op plan that keeps the given
//!   range as the selection, so callers can forward raw editor state
//!   unfiltered.
//! - A snippet may carry `|` cursor markers: the returned selection points
//!   at the first marker's position and the markers themselves never land
//!   in the document. Without a marker the selection collapses at the end
//!   of the inserted text.

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::format::EditPlan;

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
        return EditPlan {
            replaced: range.start..range.start,
            replacement: String::new(),
            selection: range,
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
        return EditPlan {
            replaced: range.start..range.start,
            replacement: String::new(),
            selection: range,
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
        return EditPlan {
            replaced: range.start..range.start,
            replacement: String::new(),
            selection: range,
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

/// Build a directly compilable `#table(...)` skeleton with a header row.
///
/// `rows` counts every row including the header, so `rows = 3` yields one
/// header row plus two data rows and `rows: 3` in the call. `rows` and
/// `cols` saturate at 1, because a zero-dimension table cannot compile; the
/// upper bound is the dialog's concern (see `TABLE_DIMENSION_MAX` in the
/// tw-app table dialog).
pub fn table_skeleton(rows: usize, cols: usize) -> String {
    let rows = rows.max(1);
    let cols = cols.max(1);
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

/// The `assets` directory kept next to a document. Documents without a
/// parent directory (a root path) resolve against the current directory;
/// a bare file name keeps the reference relative (`assets/...`).
pub fn assets_dir(document: &Path) -> PathBuf {
    document.parent().unwrap_or(Path::new(".")).join("assets")
}

/// Destination of a picked image inside the document's [`assets_dir`]: the
/// original file name, kept verbatim.
pub fn asset_destination(document: &Path, image: &Path) -> PathBuf {
    assets_dir(document).join(file_name_of(image))
}

/// The document-relative reference a snippet uses for an image copied
/// beside the document.
pub fn asset_reference(image: &Path) -> String {
    format!("assets/{}", file_name_of(image).to_string_lossy())
}

/// What stands between a picked image and its destination name under the
/// document's `assets` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetConflict {
    /// No file under the destination name yet.
    Missing,
    /// The destination exists with byte-identical content: the same image
    /// is being re-inserted, so the stored copy can be reused as it is.
    SameContent,
    /// The destination exists with different content: another file owns
    /// the name, and replacing it is the user's call to make.
    DifferentContent,
}

/// Compare a picked image with whatever already sits at its destination
/// name under the document's [`assets_dir`]. Reading the destination
/// failing counts as [`AssetConflict::Missing`]; a failure reading the
/// picked image surfaces to the caller.
pub fn asset_conflict(document: &Path, image: &Path) -> std::io::Result<AssetConflict> {
    let destination = asset_destination(document, image);
    let Ok(existing) = std::fs::read(&destination) else {
        return Ok(AssetConflict::Missing);
    };
    let picked = std::fs::read(image)?;
    Ok(if existing == picked {
        AssetConflict::SameContent
    } else {
        AssetConflict::DifferentContent
    })
}

/// The next free numbered variant of the destination name (`figure-2.png`,
/// `figure-3.png`, ...), for when the user renames instead of replacing.
pub fn renamed_asset_destination(document: &Path, image: &Path) -> PathBuf {
    let destination = asset_destination(document, image);
    let file_name = file_name_of(image).to_string_lossy().into_owned();
    let (stem, extension) = match file_name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem.to_owned(), extension.to_owned()),
        _ => (file_name, String::new()),
    };
    let parent = destination.parent().unwrap_or(Path::new("."));
    for index in 2..u32::MAX {
        let candidate = if extension.is_empty() {
            parent.join(format!("{stem}-{index}"))
        } else {
            parent.join(format!("{stem}-{index}.{extension}"))
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("a free numbered name always exists below u32::MAX")
}

/// Copy a picked image into the document's `assets` directory and return
/// its destination path. The copy replaces a file already under the
/// destination name, so callers resolve an [`AssetConflict::DifferentContent`]
/// with the user before reaching for it.
///
/// Path policy: images live beside the document under `assets/`, keeping
/// the document portable across machines (absolute local paths would break
/// the preview on any other box). The file name is kept verbatim -- no
/// `-1`/`-2` dedup -- so a confirmed overwrite refreshes the copy in place.
pub fn copy_image_to_assets(document: &Path, image: &Path) -> std::io::Result<PathBuf> {
    copy_to(document, image, asset_destination(document, image))
}

/// Copy a picked image under the next free numbered name beside the
/// document ([`renamed_asset_destination`]) and return that path. Never
/// replaces an existing file.
pub fn copy_image_as_renamed(document: &Path, image: &Path) -> std::io::Result<PathBuf> {
    copy_to(document, image, renamed_asset_destination(document, image))
}

fn copy_to(document: &Path, image: &Path, destination: PathBuf) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(assets_dir(document))?;
    std::fs::copy(image, &destination)?;
    Ok(destination)
}

/// The `#image(...)` call for a document-relative asset reference, sized to
/// a sensible default width.
pub fn image_snippet(reference: &str) -> String {
    format!("#image(\"{}\", width: 80%)", escape_typst_string(reference))
}

/// File name of `path`, with a neutral fallback for degenerate paths
/// (a root or empty path has none).
fn file_name_of(path: &Path) -> std::borrow::Cow<'_, std::ffi::OsStr> {
    path.file_name()
        .map(std::borrow::Cow::from)
        .unwrap_or_else(|| std::borrow::Cow::Borrowed(std::ffi::OsStr::new("image")))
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

/// Shared range validation: bounded and on char boundaries (same rule as
/// [`crate::format`]).
fn is_valid_range(text: &str, range: Range<usize>) -> bool {
    range.start <= range.end
        && range.end <= text.len()
        && text.is_char_boundary(range.start)
        && text.is_char_boundary(range.end)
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
            assert_eq!(plan.selection, range);
            assert_eq!(applied("abc", &plan), "abc");
        }
        // Byte 1 sits inside 你, so the range is not char-aligned.
        let plan = insert_snippet("你好", 1..3, INLINE_MATH);
        assert_eq!(plan.replacement, "");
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
        assert_eq!(plan.selection, 2..9);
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

    #[test]
    fn assets_live_beside_the_document() {
        use std::path::Path;
        assert_eq!(
            assets_dir(Path::new("/tmp/paper/main.typ")),
            PathBuf::from("/tmp/paper/assets")
        );
        assert_eq!(
            asset_destination(Path::new("/tmp/paper/main.typ"), Path::new("/dl/pic.png")),
            PathBuf::from("/tmp/paper/assets/pic.png")
        );
        assert_eq!(asset_reference(Path::new("/dl/pic.png")), "assets/pic.png");
        // A bare file name resolves against the current directory.
        assert_eq!(assets_dir(Path::new("main.typ")), PathBuf::from("assets"));
    }

    #[test]
    fn image_snippet_embeds_an_escaped_reference() {
        assert_eq!(
            image_snippet("assets/pic.png"),
            "#image(\"assets/pic.png\", width: 80%)"
        );
        // Quotes in file names must not terminate the string literal.
        assert_eq!(
            image_snippet("assets/a\"b.png"),
            "#image(\"assets/a\\\"b.png\", width: 80%)"
        );
    }

    #[test]
    fn copy_places_the_image_into_the_assets_directory() {
        let dir = tempfile::tempdir().unwrap();
        let document = dir.path().join("main.typ");
        std::fs::write(&document, "= x\n").unwrap();
        let source = dir.path().join("pic.png");
        std::fs::write(&source, b"png").unwrap();

        let destination = copy_image_to_assets(&document, &source).unwrap();
        assert_eq!(destination, dir.path().join("assets").join("pic.png"));
        assert_eq!(std::fs::read(&destination).unwrap(), b"png");
    }

    /// The conflict states drive the flow: a fresh name reads Missing, the
    /// identical image reads SameContent, and another file under the same
    /// name reads DifferentContent -- the one state that must reach the
    /// user before anything is replaced.
    #[test]
    fn asset_conflict_tells_the_three_situations_apart() {
        let dir = tempfile::tempdir().unwrap();
        let document = dir.path().join("main.typ");
        std::fs::write(&document, "= x\n").unwrap();
        let source = dir.path().join("pic.png");
        std::fs::write(&source, b"png").unwrap();

        assert_eq!(
            asset_conflict(&document, &source).unwrap(),
            AssetConflict::Missing
        );
        let destination = copy_image_to_assets(&document, &source).unwrap();
        assert_eq!(
            asset_conflict(&document, &source).unwrap(),
            AssetConflict::SameContent
        );
        std::fs::write(&source, b"different bytes").unwrap();
        assert_eq!(
            asset_conflict(&document, &source).unwrap(),
            AssetConflict::DifferentContent
        );
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"png",
            "checking the conflict never touches the stored file"
        );
    }

    /// Renaming stores the picked image under the next free numbered name
    /// and leaves every existing file alone.
    #[test]
    fn renamed_copies_land_on_the_next_free_numbered_name() {
        let dir = tempfile::tempdir().unwrap();
        let document = dir.path().join("main.typ");
        std::fs::write(&document, "= x\n").unwrap();
        let source = dir.path().join("pic.png");
        std::fs::write(&source, b"new").unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir(&assets).unwrap();
        std::fs::write(assets.join("pic.png"), b"taken").unwrap();

        let renamed = renamed_asset_destination(&document, &source);
        assert_eq!(renamed, assets.join("pic-2.png"));
        let destination = copy_image_as_renamed(&document, &source).unwrap();
        assert_eq!(destination, renamed);
        assert_eq!(std::fs::read(&destination).unwrap(), b"new");
        assert_eq!(
            std::fs::read(assets.join("pic.png")).unwrap(),
            b"taken",
            "renaming never replaces the stored file"
        );

        // The numbering steps past whatever is already there, and a name
        // without an extension gets the suffix directly.
        std::fs::write(assets.join("pic-2.png"), b"also taken").unwrap();
        assert_eq!(
            renamed_asset_destination(&document, &source),
            assets.join("pic-3.png")
        );
        let no_ext = dir.path().join("rawfile");
        std::fs::write(&no_ext, b"x").unwrap();
        assert_eq!(
            renamed_asset_destination(&document, &no_ext),
            assets.join("rawfile-2")
        );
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
