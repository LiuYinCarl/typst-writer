//! Compilation output types: page bitmaps, diagnostics, and main-source jump
//! helpers built on `typst-ide`.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use typst::introspection::PagedPosition;
use typst::layout::{Abs, Point};
use typst::syntax::{DiagSpanKind, LinkedNode, Side};
use typst_ide::Jump;

use crate::world::TwWorld;

/// A rendered page bitmap plus the page geometry in points.
#[derive(Debug, Clone, PartialEq)]
pub struct PageImage {
    /// Straight (unpremultiplied) RGBA8 pixel data, row-major from the
    /// top-left, `width_px * height_px * 4` bytes. tiny-skia renders into
    /// premultiplied buffers and the engine converts each page before
    /// publishing it, so preview consumers (GPUI bridges and similar) and
    /// PNG encoders can use the bytes directly as straight RGBA. A fully
    /// transparent pixel is `[0, 0, 0, 0]`; a half-transparent red fill is
    /// `[255, 0, 0, 128]`.
    pub rgba: Vec<u8>,
    pub width_px: u32,
    pub height_px: u32,
    /// Page size in typographic points (1 pt = 1/72 inch).
    pub width_pt: f64,
    pub height_pt: f64,
}

/// A location on a rendered page, in pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PagePoint {
    /// Zero-based page index into [`CompileOutput::pages`].
    pub page: usize,
    pub x_px: f64,
    pub y_px: f64,
}

/// The severity of a [`Diagnostic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A compile diagnostic.
///
/// * `file` is `None` for the submitted entry source and for detached
///   diagnostics. For a project file it is that file's disk path resolved
///   against the root. For a package file it is a display path of the form
///   `@namespace/name:version/<virtual path>`; it is not a path on disk.
/// * `range` is a byte interval in the source named by `file` (the entry
///   source when `file` is `None`). It is `None` for detached diagnostics or
///   when the span cannot be resolved. Without `file` the range refers to
///   the entry source.
/// * `hints` carries typst's additional hint texts for this diagnostic, in
///   order. A hint that is attached to a secondary source location still
///   appears here as text; consumers that want to show the location must
///   pair it with the diagnostic's own location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub range: Option<Range<usize>>,
    pub file: Option<PathBuf>,
    pub hints: Vec<String>,
}

/// One event from the engine's compile loop.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    Compiled(Arc<CompileOutput>),
}

/// The result of one compilation: rendered pages, diagnostics, and the data
/// needed for click-to-source and cursor-to-page jumps.
///
/// Instances are shared across threads via `Arc`; all fields are immutable.
#[derive(Clone)]
pub struct CompileOutput {
    /// Monotonically increasing compile counter of the engine.
    pub version: u64,
    /// Submission token of the source that produced this output.
    pub submission: u64,
    /// Pages rendered with the configured `pixel_per_pt`.
    pub pages: Vec<PageImage>,
    /// Errors and warnings from this compilation.
    pub diagnostics: Vec<Diagnostic>,
    /// Wall-clock duration of the typst compile step (excluding rendering).
    pub compile_ms: u64,

    // Private snapshot state backing the jump queries.
    pub(crate) document: Option<Arc<typst_layout::PagedDocument>>,
    pub(crate) world: Arc<TwWorld>,
    pub(crate) pixel_per_pt: f64,
}

impl std::fmt::Debug for CompileOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompileOutput")
            .field("version", &self.version)
            .field("submission", &self.submission)
            .field("pages", &self.pages.len())
            .field("diagnostics", &self.diagnostics)
            .field("compile_ms", &self.compile_ms)
            .finish_non_exhaustive()
    }
}

impl CompileOutput {
    /// Map a click on a rendered page to a byte interval in the main source
    /// file. `page` is the zero-based page index, coordinates are page pixels.
    /// Returns `None` when the click hits no source-backed content, the page
    /// is out of range, or the compilation had produced no document.
    ///
    /// Only jumps into the submitted entry source are resolved: a click on
    /// content that belongs to an included file, a package file, a URL link
    /// or an internal position yields `None`. Runs on the caller's thread
    /// against the output's immutable snapshot.
    pub fn jump_from_click(&self, page: usize, x_px: f64, y_px: f64) -> Option<Range<usize>> {
        let document = self.document.as_ref()?;
        let page = NonZeroUsize::new(page.checked_add(1)?)?;
        let point = Point::new(
            Abs::pt(x_px / self.pixel_per_pt),
            Abs::pt(y_px / self.pixel_per_pt),
        );
        let position = PagedPosition { page, point };
        match typst_ide::jump_from_click(&*self.world, &**document, &position)? {
            Jump::File(id, offset) if id == self.world.main_id() => {
                Some(self.node_range_around(offset))
            }
            // Links to other files or internal positions are not main-file
            // jumps for preview purposes.
            _ => None,
        }
    }

    /// Map a byte offset in the main source file to a page position. Returns
    /// `None` for offsets that produce no on-page content (e.g. pure markup
    /// punctuation, out-of-bounds offsets, or a failed compilation). The
    /// offset is interpreted against the submitted entry text, never against
    /// an included file. Runs on the caller's thread against the output's
    /// immutable snapshot.
    pub fn jump_from_cursor(&self, byte: usize) -> Option<PagePoint> {
        let document = self.document.as_ref()?;
        let position =
            *typst_ide::jump_from_cursor(&**document, self.world.source(), byte).first()?;
        Some(PagePoint {
            page: position.page.get() - 1,
            x_px: position.point.x.to_pt() * self.pixel_per_pt,
            y_px: position.point.y.to_pt() * self.pixel_per_pt,
        })
    }

    /// Widen a plain byte offset to the range of the surrounding syntax node,
    /// so click jumps return a meaningful selection instead of an empty range.
    fn node_range_around(&self, offset: usize) -> Range<usize> {
        let source = self.world.source();
        let offset = offset.min(source.text().len());
        LinkedNode::new(source.root())
            .leaf_at(offset, Side::Before)
            .map(|node| node.range())
            .unwrap_or(offset..offset)
    }
}

/// Convert typst diagnostics into engine diagnostics, resolving spans against
/// the world of this compilation.
pub(crate) fn convert_diagnostics(
    world: &TwWorld,
    diagnostics: impl IntoIterator<Item = typst::diag::SourceDiagnostic>,
) -> Vec<Diagnostic> {
    diagnostics
        .into_iter()
        .map(|diag| {
            let severity = match diag.severity {
                typst::diag::Severity::Error => Severity::Error,
                typst::diag::Severity::Warning => Severity::Warning,
            };
            let (range, file) = match diag.span.get() {
                DiagSpanKind::Detached => (None, None),
                DiagSpanKind::Number { id, .. } | DiagSpanKind::Range { id, .. } => {
                    let range = typst::WorldExt::range(world, diag.span);
                    let file = (id != world.main_id()).then(|| world.file_path(id));
                    (range, file)
                }
            };
            Diagnostic {
                severity,
                message: diag.message.to_string(),
                range,
                file,
                hints: diag.hints.iter().map(|hint| hint.v.to_string()).collect(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use typst::diag::SourceDiagnostic;
    use typst::syntax::Span;
    use typst_layout::PagedDocument;

    use super::*;
    use crate::EngineConfig;
    use crate::world::load_fonts;

    /// Compile `source` into a snapshot output without rendered bitmaps: the
    /// jump queries resolve against the document and world, not the pages.
    fn output_for(source: &str) -> CompileOutput {
        let fonts = load_fonts(&EngineConfig::default().font_dirs);
        let world = TwWorld::new(fonts, None, Arc::new(Vec::new()), source.to_owned());
        let warned = typst::compile::<PagedDocument>(&world);
        CompileOutput {
            version: 1,
            submission: 1,
            pages: Vec::new(),
            diagnostics: Vec::new(),
            compile_ms: 0,
            document: warned.output.ok().map(Arc::new),
            world: Arc::new(world),
            pixel_per_pt: 2.0,
        }
    }

    #[test]
    fn debug_output_reports_public_fields_and_hides_the_snapshot_state() {
        let text = format!("{:?}", output_for("Hello"));
        assert!(text.starts_with("CompileOutput"), "{text}");
        assert!(text.contains("version: 1"), "{text}");
        assert!(text.contains("submission: 1"), "{text}");
        assert!(text.contains("pages: 0"), "{text}");
        assert!(text.contains("diagnostics: []"), "{text}");
        assert!(text.contains("compile_ms: 0"), "{text}");
        assert!(text.contains(".."), "{text}");
    }

    #[test]
    fn detached_diagnostics_carry_neither_range_nor_file() {
        let output = output_for("");
        let diags = convert_diagnostics(
            &output.world,
            [
                SourceDiagnostic::error(Span::detached(), "detached failure"),
                SourceDiagnostic::warning(Span::detached(), "detached notice"),
            ],
        );
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].severity, Severity::Error);
        assert_eq!(diags[0].message, "detached failure");
        assert_eq!(diags[0].range, None);
        assert_eq!(diags[0].file, None);
        assert_eq!(diags[1].severity, Severity::Warning);
        assert_eq!(diags[1].message, "detached notice");
        assert_eq!(diags[1].range, None);
        assert_eq!(diags[1].file, None);
        assert!(diags.iter().all(|diag| diag.hints.is_empty()));
    }

    #[test]
    fn diagnostic_hints_are_preserved_as_text() {
        let output = output_for("");
        let mut diag = SourceDiagnostic::error(Span::detached(), "unknown thing");
        diag.hint("did you mean `known-thing`?");
        diag.hint("check the spelling");
        let converted = convert_diagnostics(&output.world, [diag]);
        assert_eq!(converted.len(), 1);
        assert_eq!(
            converted[0].hints,
            vec!["did you mean `known-thing`?", "check the spelling"]
        );
    }

    #[test]
    fn jump_queries_return_none_without_a_document() {
        // A failed compile publishes an output with no document: jump queries
        // must answer None instead of panicking.
        let failed = output_for("#fake-fn");
        assert!(
            failed.document.is_none(),
            "a failed compile carries no document"
        );
        assert_eq!(failed.jump_from_click(0, 10.0, 10.0), None);
        assert_eq!(failed.jump_from_cursor(0), None);
    }

    #[test]
    fn jump_from_click_rejects_out_of_range_pages() {
        let output = output_for("Hello, world!");
        // A page index past the end of the document has no geometry.
        assert_eq!(output.jump_from_click(5, 10.0, 10.0), None);
        // The one-based page number must not overflow.
        assert_eq!(output.jump_from_click(usize::MAX, 0.0, 0.0), None);
    }

    #[test]
    fn clicks_on_a_blank_page_map_nowhere() {
        let output = output_for("");
        for &(x_px, y_px) in &[(0.0, 0.0), (100.0, 100.0), (500.0, 800.0)] {
            assert_eq!(
                output.jump_from_click(0, x_px, y_px),
                None,
                "a click at ({x_px}, {y_px}) hits no source-backed content"
            );
        }
        // An empty source has no cursor content either.
        assert_eq!(output.jump_from_cursor(0), None);
    }

    #[test]
    fn click_on_rendered_text_round_trips_to_a_source_range() {
        let source = "Hello, world!";
        let output = output_for(source);
        let cursor = source.find("world").expect("word present");

        let point = output
            .jump_from_cursor(cursor)
            .expect("text maps onto the page");
        assert_eq!(point.page, 0);
        assert!(point.x_px >= 0.0 && point.y_px >= 0.0);

        let range = output
            .jump_from_click(point.page, point.x_px, point.y_px)
            .expect("the clicked word maps back into the source");
        assert!(
            range.start <= cursor && cursor <= range.end,
            "range {range:?} must cover the cursor at {cursor}"
        );
        assert!(range.end <= source.len(), "range {range:?} stays in bounds");
    }

    #[test]
    fn node_ranges_stay_in_bounds_for_extreme_offsets() {
        let source = "Hello, world!";
        let output = output_for(source);
        let clamped = output.node_range_around(source.len() + 100);
        assert!(
            clamped.end <= source.len(),
            "clamped range {clamped:?} must stay within the source"
        );
    }

    #[test]
    fn node_ranges_fall_back_to_an_empty_range_without_a_leaf() {
        let output = output_for("");
        assert_eq!(output.node_range_around(0), 0..0);
        assert_eq!(output.node_range_around(500), 0..0);
    }
}
