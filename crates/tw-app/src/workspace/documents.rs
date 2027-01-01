//! The document pool behind the tab strip: opening a tab, replacing a
//! document in place, activating and switching tabs, and the close path
//! (with the unsaved-changes confirmation resolved by id), plus the two
//! file-opening entry points shared by the menus, the tree and the LSP.

use super::*;

impl WorkspaceView {
    /// Replace the content and path of the document at `ix`. Used by the
    /// command line startup path and the external-change reload; interactive
    /// commands open a separate tab instead.
    pub(crate) fn load_document_at(
        &mut self,
        ix: usize,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document_generation = self.document_generation.wrapping_add(1);
        // Baseline for the external-change notice: what the file looked like
        // when this text was read in (untitled loads have no baseline).
        let disk_snapshot = path.as_deref().and_then(DiskSnapshot::stat);
        {
            // Replacing in place mints a fresh untitled identity so the
            // document never shares a URI or label with another tab.
            self.untitled_count += 1;
            let ordinal = self.untitled_count;
            let doc = &mut self.documents[ix];
            let kind = doc.kind;
            doc.reset_for_replacement(
                &text,
                path.clone(),
                path.is_none().then_some(ordinal),
                path.is_none().then(|| untitled_uri(ordinal)),
                disk_snapshot,
            );
            doc.editor.update(cx, |ed, cx| {
                ed.set_value(text.clone(), window, cx);
                // The replacement may have brought a different kind along
                // (reset_for_replacement recomputed it from the path); the
                // editor follows.
                ed.set_highlighter(kind.language(), cx);
            });
        }
        // The follow state belongs to the old document; the viewport returns
        // to the top and the next caret move re-establishes the follow. A
        // pending reverse sync dies with the document too: its wheel gesture
        // must not scroll the editor onto a stale page.
        self.reset_preview_follow();
        // Unconditional like the tab-switch path: the replacement must reach
        // the preview once even with live preview off.
        self.submit_entry(cx);
        self.lsp_sync_document_uri(ix, &text, cx);
        self.apply_doc_diagnostics(ix, &text, cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Replace the focused document's buffer content wholesale, keeping its
    /// tab identity, path and language-server entry. The `set_value` fires
    /// the editor's Change event, which drives stats, the dirty mark (the
    /// digest decides), the edit version and the language-server push; this
    /// method adds what a wholesale replacement needs beyond that: cursor
    /// history invalidation and an unconditional compile (the same
    /// 「替换必达预览」contract as [`Self::load_document_at`]).
    pub(crate) fn set_document_text(
        &mut self,
        ix: usize,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document_generation = self.document_generation.wrapping_add(1);
        let doc = &mut self.documents[ix];
        doc.editor.update(cx, |ed, cx| {
            ed.set_value(text.clone(), window, cx);
        });
        // The editor's Change event is queued, so stats and the outline are
        // refreshed here as well -- the event's own recomputation is
        // idempotent and lands right after.
        let doc = &mut self.documents[ix];
        doc.stats = DocStats::of_str(&text);
        doc.outline_entries = outline_for(doc.kind, &text);
        doc.cursor_history = CursorHistory::default();
        doc.compile_status = CompileStatus::Compiling;
        // `set_value` suppresses the editor's Change event, so the saved
        // state is settled here too: the buffer differs from its file
        // exactly when the digest differs from the saved one.
        doc.dirty = doc.saved_digest != Some(digest(&text));
        // The replacement must reach the preview once even with live
        // preview off (the Change-driven submit is gated by the switch).
        self.submit_entry(cx);
        self.reset_preview_follow();
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// [`Self::load_document_at`] for the left group's document. The command
    /// line startup path and tests land here.
    pub fn load_document(
        &mut self,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = self.active;
        self.load_document_at(ix, text, path, window, cx);
    }

    /// Open `text` as a new tab and make it active, backed by `path` when
    /// the document exists on disk. The「新建」「打开」「打开最近」and
    /// template commands all land here, so they can never lose the
    /// previous tab's buffer, undo history or unsaved state.
    pub(crate) fn open_document_tab(
        &mut self,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document_generation = self.document_generation.wrapping_add(1);
        let kind = DocumentKind::of(path.as_deref());
        let (seed_line_numbers, seed_soft_wrap) = self.seed_view_switches(path.as_deref());
        let editor =
            Self::create_editor_state(kind, seed_line_numbers, seed_soft_wrap, &text, window, cx);
        let ordinal = path.is_none().then(|| {
            self.untitled_count += 1;
            self.untitled_count
        });
        self.next_document_id += 1;
        let lsp_uri = match (&path, ordinal) {
            (Some(p), _) => document_uri(Some(p)),
            (None, Some(n)) => untitled_uri(n),
            (None, None) => unreachable!("a tab is either path-backed or untitled"),
        };
        // Baseline for the external-change notice: the state on disk at the
        // moment the document was opened.
        let disk_snapshot = path.as_deref().and_then(DiskSnapshot::stat);
        let doc = OpenDocument::new(
            self.next_document_id,
            kind,
            editor.clone(),
            seed_line_numbers,
            seed_soft_wrap,
            path,
            ordinal,
            lsp_uri,
            disk_snapshot,
            &text,
        );
        self.documents.push(doc);
        let ix = self.documents.len() - 1;
        self.active = ix;
        // A freshly opened tab lands in the left group and receives the
        // attention; the right group keeps its own document.
        self.focused_pane = PaneFocus::Primary;
        self.subscribe_document(ix, cx);
        self.activate_document(window, cx);
    }

    /// Point every document-scoped surface at the active tab: the compile
    /// queue (at the current preview entry), the language-server entry and
    /// editor providers, the preview follow state and the cursor label.
    /// Called after a tab switch or a freshly opened tab. The compile entry
    /// is not the active tab while a pin points elsewhere: the preview keeps
    /// compiling the pinned document across tab switches. Also the catch-up
    /// path for the left group when a tab drag between the two groups swaps
    /// the pointers from the right group's side.
    ///
    /// The `submit_entry` below is unconditional on purpose: entering a tab
    /// compiles once even with live preview off, so the preview always has
    /// this document's content. `live_preview` gates only the edit-driven
    /// path (`on_editor_changed`).
    pub(crate) fn activate_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active;
        let text = self.documents[ix].editor_text(cx);
        self.documents[ix].compile_status = CompileStatus::Compiling;
        // Per-tab view switches ride with the tab: put this document's
        // gutter and wrap state back onto its editor. Both setters only
        // touch the display layer, so this never triggers a compile or a
        // language-server update on its own.
        let (line_numbers, soft_wrap) = {
            let doc = &self.documents[ix];
            (doc.line_numbers, doc.soft_wrap)
        };
        self.documents[ix].editor.update(cx, |editor, cx| {
            editor.set_line_number(line_numbers, window, cx);
            editor.set_soft_wrap(soft_wrap, window, cx);
        });
        // The compile entry is the active document unless a pin points
        // elsewhere; submit_entry owns the engine root for either case.
        self.submit_entry(cx);
        // Balanced per document: a switch never closes another tab's
        // server entry, so cross-file imports keep resolving.
        self.lsp_sync_document_uri(ix, &text, cx);
        // The follow state belongs to whatever was on screen before; the
        // viewport returns to the top and the next caret move or compile
        // re-establishes the follow.
        self.reset_preview_follow();
        self.cursor_status.update(cx, |status, cx| {
            let editor = self.documents[ix].editor.clone();
            status.set_editor(editor, cx);
        });
        self.apply_editor_diagnostics(&text, cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Switch the visible tab. The previous tab keeps its buffer, undo
    /// history, dirty mark and pipeline artifacts untouched. While the
    /// split is open, moving the left group onto the document the right
    /// group shows swaps the two pointers, so the right group never renders
    /// the same document as the left one.
    pub(crate) fn switch_to_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.documents.len() || ix == self.active {
            return;
        }
        if self.secondary_active == Some(ix) {
            self.secondary_active = Some(self.active);
            // The right group just inherited the previous left document;
            // its footer's cursor label follows along.
            self.sync_secondary_cursor(cx);
        }
        self.active = ix;
        // A tab brought forward receives the attention: the entry surfaces
        // and the keyboard follow the left group again.
        self.focused_pane = PaneFocus::Primary;
        self.document_generation = self.document_generation.wrapping_add(1);
        self.activate_document(window, cx);
    }

    /// Close the tab with the given id. A dirty tab first asks whether to
    /// store its changes; the language-server entry is closed with it so
    /// `didOpen`/`didClose` stay balanced. Closing the last tab leaves a
    /// fresh empty document, like other editors do.
    pub(crate) fn request_close_document(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.guard_unsaved_changes(PendingFileAction::CloseDocument(id), window, cx);
    }

    /// Remove a document from the tab list once any confirmation is
    /// settled. `ix` must be re-resolved from the id by the caller.
    fn close_document_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A pinned tab can close while the pin survives: the entry then
        // compiles from disk and its output moves into workspace slots.
        let closed_pin = self.documents[ix].file_path.is_some()
            && self.pinned_entry.as_deref() == self.documents[ix].file_path.as_deref();
        let closed_secondary = self.secondary_active == Some(ix);
        self.lsp_close_document(ix);
        self.documents.remove(ix);
        // The right group's pointer must survive the removal as a valid
        // index other than the left group's tab; otherwise it falls back to
        // the empty placeholder until another tab is chosen there.
        self.secondary_active = match self.secondary_active {
            Some(sec) if sec > ix => Some(sec - 1),
            Some(sec) if sec == ix => Some(ix.min(self.documents.len().saturating_sub(1))),
            other => other,
        };
        if self.documents.is_empty() {
            // The workspace never shows zero tabs: a fresh empty document
            // takes the closed one's place.
            self.open_document_tab(String::new(), None, window, cx);
        } else {
            self.document_generation = self.document_generation.wrapping_add(1);
            if ix < self.active {
                // The closed tab sat before the active one: the visible
                // document itself shifted one slot left.
                self.active -= 1;
            } else if ix == self.active || self.active >= self.documents.len() {
                // The visible tab is gone: its neighbour takes the screen.
                if self.active >= self.documents.len() {
                    self.active = self.documents.len() - 1;
                }
                self.activate_document(window, cx);
            } else {
                // A background tab behind the active one closed: nothing
                // moves.
                self.focus_editor(window, cx);
                cx.notify();
            }
            // The focused group's own tab was closed in the right group:
            // bring its neighbour in through the same activation path a
            // direct tab click uses, so view switches, the entry and
            // squiggles follow. While the left group holds the focus, the
            // entry stays put and the right group just shows another tab.
            if closed_secondary
                && self.focused_pane == PaneFocus::Secondary
                && self.secondary_active.is_some()
            {
                self.activate_secondary_document(window, cx);
            }
        }
        // Both groups can never show one document; the placeholder takes
        // over when only the left group's tab remains.
        if self.secondary_active == Some(self.active) {
            self.secondary_active = None;
        }
        // The removal shifts the indices, so the right group may name
        // another document now; its footer's cursor label follows.
        self.sync_secondary_cursor(cx);
        if closed_pin {
            // The pinned tab is gone; recompile from disk so the preview
            // keeps showing the pinned document, now via the workspace
            // slots.
            self.clear_pinned_slots();
            self.reset_preview_follow();
            self.submit_entry(cx);
            cx.notify();
        }
    }

    /// Close a confirmed document by id, resolved against the live list.
    pub(crate) fn close_confirmed(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.document_index(id) else {
            return;
        };
        self.close_document_at(ix, window, cx);
    }

    /// Index of the document with the given id, if still open.
    pub(crate) fn document_index(&self, id: u64) -> Option<usize> {
        self.documents.iter().position(|doc| doc.id == id)
    }

    pub(crate) fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = absolute_path(path);
        // An already-open document reuses its tab instead of duplicating.
        if let Some(ix) = self
            .documents
            .iter()
            .position(|doc| doc.file_path.as_deref() == Some(path.as_path()))
        {
            self.switch_to_tab(ix, window, cx);
            self.record_recent_file(&path, cx);
            return;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            self.show_command_notice(
                format!("无法读取 {}", path.display()),
                NoticeKind::Error,
                cx,
            );
            return;
        };
        self.open_document_tab(text, Some(path.clone()), window, cx);
        self.record_recent_file(&path, cx);
    }

    /// [`Self::open_path`] for the「打开最近」submenu: the parameterized
    /// `OpenRecent` action lands here, and opening moves the file back to
    /// the front of the recent list.
    pub(crate) fn open_recent(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path(path, window, cx);
    }
}
