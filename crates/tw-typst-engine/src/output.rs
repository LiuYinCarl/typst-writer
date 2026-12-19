//! Compilation output types: page bitmaps, diagnostics, and bidirectional
//! jump helpers built on `typst-ide`.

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
    /// RGBA8 pixel data (`width_px * height_px * 4` bytes). Note that
    /// tiny-skia stores premultiplied alpha; pages are fully opaque so this
    /// equals straight alpha in practice.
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

/// A compile diagnostic. `range` is a byte interval in the main source file
/// when the diagnostic belongs to the main file; diagnostics from other files
/// carry the originating `file` path instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub range: Option<Range<usize>>,
    pub file: Option<PathBuf>,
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
    /// punctuation, out-of-bounds offsets, or a failed compilation).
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
            }
        })
        .collect()
}
