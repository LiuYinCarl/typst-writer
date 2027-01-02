//! Compile artifacts of the preview entry while its tab is closed.
//!
//! A pinned entry whose tab is closed compiles from disk: no
//! [`OpenDocument`] exists to carry its pages and jump data, so the
//! workspace holds them in [`CompileArtifacts`]. Its five values are what
//! one finished compile produces, and they are cleared as a whole when the
//! pin starts or changes ([`WorkspaceView::pin_preview_entry`]), when the
//! pin ends ([`WorkspaceView::unpin_preview_entry`]), and when the pinned
//! tab closes and the entry moves into this slot
//! ([`WorkspaceView::close_document_at`]). While the pinned file has its
//! own tab again, [`WorkspaceView::entry_artifacts`] reads that tab's slots
//! and this detached slot is simply ignored until the next clear.
//!
//! [`Artifacts`] is the borrowed shape an open document and the detached
//! pin both lend to the entry accessors, so the choice of which slot the
//! preview reads (the pinned tab, the detached pin, or the focused
//! document) is made once, in [`WorkspaceView::entry_artifacts`].

use std::sync::Arc;

use gpui::RenderImage;
use tw_typst_engine::{CompileOutput, Diagnostic};

use super::{CompileStatus, OpenDocument, WorkspaceView};

/// What one finished compile produced for the detached pinned entry.
pub(crate) struct CompileArtifacts {
    pub(crate) pages: Vec<Arc<RenderImage>>,
    pub(crate) page_sizes: Vec<(f64, f64)>,
    pub(crate) last_output: Option<Arc<CompileOutput>>,
    pub(crate) status: CompileStatus,
    pub(crate) engine_diagnostics: Vec<Diagnostic>,
}

impl CompileArtifacts {
    /// The state before the entry's first compile lands.
    pub(crate) fn pending() -> Self {
        Self {
            pages: Vec::new(),
            page_sizes: Vec::new(),
            last_output: None,
            status: CompileStatus::Compiling,
            engine_diagnostics: Vec::new(),
        }
    }

    /// Back to [`Self::pending`]: stale output must never survive a pin
    /// change.
    pub(crate) fn clear(&mut self) {
        *self = Self::pending();
    }

    pub(crate) fn artifacts(&self) -> Artifacts<'_> {
        Artifacts {
            pages: &self.pages,
            page_sizes: &self.page_sizes,
            last_output: self.last_output.as_ref(),
            status: &self.status,
            engine_diagnostics: &self.engine_diagnostics,
        }
    }
}

/// What one finished compile produced, ready to be stored into whichever
/// slot belongs to the preview entry.
pub(crate) struct Compiled {
    pub(crate) pages: Vec<Arc<RenderImage>>,
    pub(crate) page_sizes: Vec<(f64, f64)>,
    pub(crate) output: Arc<CompileOutput>,
    pub(crate) status: CompileStatus,
    pub(crate) engine_diagnostics: Vec<Diagnostic>,
}

impl Compiled {
    /// Store into an open document's slots and mark `version` as the one
    /// its output describes.
    pub(crate) fn store_in(self, doc: &mut OpenDocument, version: u64) {
        doc.compiled_version = version;
        doc.pages = self.pages;
        doc.page_sizes = self.page_sizes;
        doc.last_output = Some(self.output);
        doc.compile_status = self.status;
        doc.engine_diagnostics = self.engine_diagnostics;
    }

    /// Store into the detached pin's slots.
    pub(crate) fn store_in_pin(self, pin: &mut CompileArtifacts) {
        pin.pages = self.pages;
        pin.page_sizes = self.page_sizes;
        pin.last_output = Some(self.output);
        pin.status = self.status;
        pin.engine_diagnostics = self.engine_diagnostics;
    }
}

/// The entry's compile artifacts, borrowed from whichever slot holds them.
pub(crate) struct Artifacts<'a> {
    pub(crate) pages: &'a [Arc<RenderImage>],
    pub(crate) page_sizes: &'a [(f64, f64)],
    pub(crate) last_output: Option<&'a Arc<CompileOutput>>,
    pub(crate) status: &'a CompileStatus,
    pub(crate) engine_diagnostics: &'a [Diagnostic],
}

impl OpenDocument {
    pub(crate) fn artifacts(&self) -> Artifacts<'_> {
        Artifacts {
            pages: &self.pages,
            page_sizes: &self.page_sizes,
            last_output: self.last_output.as_ref(),
            status: &self.compile_status,
            engine_diagnostics: &self.engine_diagnostics,
        }
    }
}

impl WorkspaceView {
    /// The preview entry's compile artifacts: the pinned tab's while the
    /// pinned file is open, the detached pin's while it compiles from disk,
    /// and the focused document's when nothing is pinned. Every `entry_*`
    /// accessor reads through here, so the five artifacts always come from
    /// the same slot.
    pub(crate) fn entry_artifacts(&self) -> Artifacts<'_> {
        match self.pinned_doc_index() {
            Some(ix) => self.documents[ix].artifacts(),
            None if self.pinned_entry.is_some() => self.pinned_artifacts.artifacts(),
            None => self.focus_doc().artifacts(),
        }
    }
}
