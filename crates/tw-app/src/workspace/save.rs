//! Saving: the save/Save-As commands, the shared write-back path behind
//! closing and quitting, and auto-save (idle debounce plus the conflict
//! suppression while an external change is pending).

use std::future::Future;

use super::*;
use tw_text::paths::ensure_extension;

/// The name a Save As dialog suggests for a document that has none.
const UNTITLED_SAVE_NAME: &str = "未命名.typ";

impl WorkspaceView {
    /// Start the Save As dialog for the focused document: it opens in the
    /// document's own folder when the document is already on disk, else in
    /// the opened folder (the tree's root), else wherever the system picks,
    /// suggesting `未命名.typ`. The dialog is registered before returning,
    /// so the caller only awaits the answer: a chosen name without an
    /// extension gains `.typ`; a canceled or failed dialog answers `None`.
    pub(crate) fn prompt_save_as(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Option<PathBuf>> + use<> {
        let start = self
            .focus_doc()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .or(self.tree_root_dir().as_deref())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let prompt = cx.prompt_for_new_path(&start, Some(UNTITLED_SAVE_NAME));
        async move {
            match prompt.await {
                Ok(Ok(Some(path))) => Some(ensure_extension(&path, "typ")),
                _ => None,
            }
        }
    }

    /// Auto-save timer fired: write the document back to its file when it
    /// still carries unsaved changes and auto-save is enabled. Untitled
    /// documents have no destination and are never written. The write is
    /// deliberately silent: the input path already keeps the engine and the
    /// language server current, so no document reset or recompile follows.
    pub(crate) fn auto_save_if_due(&mut self, ix: usize, version: u64, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.get(ix) else {
            return;
        };
        if doc.changed_version != version || !doc.dirty || !self.settings.auto_save {
            return;
        }
        // An external change is pending: writing back would silently decide
        // the conflict against the disk content. The status-bar note stays up
        // until the user reloads, keeps their version or saves explicitly,
        // and auto-save resumes from whichever choice was made.
        if doc.external_changed {
            return;
        }
        let Some(path) = doc.file_path.clone() else {
            return;
        };
        let text = doc.editor_text(cx);
        let write_text = text.clone();
        let write_path = path.clone();
        let generation = self.document_generation;
        let task =
            cx.background_spawn(async move { write_document_atomic(&write_path, &write_text) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                // A newer edit, document switch or Save As owns the state now.
                let unchanged = this.documents.get(ix).is_some_and(|doc| {
                    doc.changed_version == version
                        && doc.file_path.as_deref() == Some(path.as_path())
                });
                if !unchanged || this.document_generation != generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        let doc = &mut this.documents[ix];
                        doc.saved_digest = Some(digest(&text));
                        doc.dirty = false;
                        doc.disk_snapshot = DiskSnapshot::stat(&path);
                        this.flash_auto_saved(cx);
                    }
                    Err(error) => {
                        this.show_command_notice(
                            format!("自动保存失败：{error}"),
                            NoticeKind::Error,
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Show the「已自动保存」note in the status bar, then clear it once it
    /// has been on screen long enough to read.
    fn flash_auto_saved(&mut self, cx: &mut Context<Self>) {
        self.auto_saved_note_until = Some(cx.background_executor().now() + AUTO_SAVE_NOTE);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTO_SAVE_NOTE).await;
            this.update(cx, |this, cx| {
                this.auto_saved_note_until = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Save document `ix` (through Save As when untitled), then close it.
    pub(crate) fn save_then_close(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.documents[ix].id;
        if let Some(path) = self.documents[ix].file_path.clone() {
            if self.save_document_to(ix, path, cx) {
                self.close_confirmed(id, window, cx);
            }
            return;
        }
        let task = self.prompt_save_as(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = task.await else {
                this.update_in(cx, |this, window, cx| {
                    this.focus_editor(window, cx);
                    cx.notify();
                })
                .ok();
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.document_index(id) else {
                    return;
                };
                if this.save_document_to(ix, path, cx) {
                    this.close_confirmed(id, window, cx);
                } else {
                    this.focus_editor(window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Write document `ix` to `path` and update its save state. A path
    /// change (Save As, or the first save of an untitled document) moves the
    /// engine root and the language-server entry for that document; the
    /// compile pipeline is only re-kicked while the document is on screen.
    pub(crate) fn save_document_to(
        &mut self,
        ix: usize,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> bool {
        let path = absolute_path(path);
        let text = self.documents[ix].editor_text(cx);
        let old_path = self.documents[ix].file_path.clone();
        let path_changed = old_path.as_deref() != Some(path.as_path());
        match write_document_atomic(&path, &text) {
            Ok(()) => {
                {
                    let doc = &mut self.documents[ix];
                    doc.file_path = Some(path.clone());
                    doc.saved_digest = Some(digest(&text));
                    doc.disk_snapshot = DiskSnapshot::stat(&path);
                    doc.dirty = false;
                    doc.external_changed = false;
                }
                // A pinned entry follows its document through Save As: the
                // pin names the document, not one particular path.
                if self.pinned_entry.as_deref() == old_path.as_deref() {
                    self.pinned_entry = Some(path.clone());
                }
                self.record_recent_file(&path, cx);
                if path_changed {
                    // A Save As can move the document between the two
                    // formats (an extension edit is all it takes): the
                    // kind, the editor's grammar and the outline all
                    // follow the new path, and the pipelines settle from
                    // submit_entry below.
                    self.documents[ix].kind = DocumentKind::of(Some(path.as_path()));
                    let kind = self.documents[ix].kind;
                    self.documents[ix].outline_entries = outline_for(kind, &text);
                    self.documents[ix].editor.update(cx, |ed, cx| {
                        ed.set_highlighter(kind.language(), cx);
                    });
                    self.documents[ix].compile_status = CompileStatus::Compiling;
                    if ix == self.focus_doc_index() {
                        self.submit_entry(cx);
                        self.apply_doc_diagnostics(ix, &text, cx);
                    }
                    self.lsp_sync_document_uri(ix, &text, cx);
                    // The saved file is new on disk (a first save, or a Save
                    // As to another name or folder): re-read the tree now so
                    // it lists the file, following the root to the
                    // document's new folder when the tree had none of its
                    // own.
                    self.sync_tree(cx);
                    self.refresh_tree(cx);
                }
                true
            }
            Err(e) => {
                self.show_command_notice(format!("保存失败：{e}"), NoticeKind::Error, cx);
                false
            }
        }
    }

    /// [`Self::save_document_to`] for the focused document.
    pub(crate) fn write_active_document_to(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> bool {
        let ix = self.focus_doc_index();
        self.save_document_to(ix, path, cx)
    }

    pub fn handle_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        match self.focus_doc().file_path.clone() {
            Some(path) => {
                let _ = self.write_active_document_to(path, cx);
                cx.notify();
            }
            None => self.handle_save_as(window, cx),
        }
    }

    pub fn handle_save_as(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let task = self.prompt_save_as(cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = task.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.pending_save_as = Some(path);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
