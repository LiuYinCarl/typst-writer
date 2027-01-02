//! Saving: the save/Save-As commands, the shared write-back path behind
//! closing and quitting, and auto-save (idle debounce plus the conflict
//! suppression while an external change is pending).
//!
//! Every write of a document goes through [`WorkspaceView::reserve_write`]
//! and [`write_if_latest`]: the newest claimed sequence wins, so an older
//! auto-save that finishes late cannot overwrite a newer save, Save As or
//! rename. The explicit save commands write on a background task for the
//! same reason; the blocking helper remains for callers that must know the
//! result before continuing (close/quit, the agent command).

use std::future::Future;

use super::*;
use tw_text::paths::ensure_extension;

/// The name a Save As dialog suggests for a document that has none.
const UNTITLED_SAVE_NAME: &str = "未命名.typ";

/// Why a document write was scheduled; decides how a failure is reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SavePurpose {
    AutoSave,
    Explicit,
}

/// Move the preview pin from `old_path` to `new_path` when the pin still
/// names the saved document. An untitled first save has no old path, so it
/// must never claim the pin (even though `None == None` would compare equal).
fn follow_pin_after_save(pinned: &mut Option<PathBuf>, old_path: Option<&Path>, new_path: &Path) {
    if let Some(old) = old_path
        && pinned
            .as_deref()
            .is_some_and(|current| paths_equal(current, old))
    {
        *pinned = Some(new_path.to_path_buf());
    }
}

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

    /// Auto-save timer fired: write document `id` back to its file when it
    /// still carries unsaved changes and auto-save is enabled. Untitled
    /// documents have no destination and are never written. The document is
    /// named by its stable id, so a tab closed or reordered while the timer
    /// waited cannot redirect the write; a replacement supersedes the write
    /// sequence and the late completion settles nothing.
    pub(crate) fn auto_save_if_due(&mut self, id: u64, version: u64, cx: &mut Context<Self>) {
        let Some(ix) = self.document_index(id) else {
            return;
        };
        let doc = &self.documents[ix];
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
        self.spawn_document_save(id, path, text, SavePurpose::AutoSave, cx);
    }

    /// Schedule a background write of `text` to `path` for document `id` and
    /// settle its result on the UI thread. The write carries a fresh
    /// sequence number, so every older in-flight write of the document is
    /// superseded and the completion only settles while it is still newest.
    pub(crate) fn spawn_document_save(
        &mut self,
        id: u64,
        path: PathBuf,
        text: String,
        purpose: SavePurpose,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.document_index(id) else {
            return;
        };
        let seq = self.reserve_write(id);
        self.documents[ix].write_seq = seq;
        let gate = self.write_gate.clone();
        let task_path = path.clone();
        let task_text = text.clone();
        let task = cx
            .background_spawn(async move { write_if_latest(&gate, id, seq, task_path, task_text) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.finish_document_save(id, seq, &path, &text, result, purpose, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Completion of a background write: settle the document only when `seq`
    /// is still its newest write and the document is still open.
    #[allow(clippy::too_many_arguments)]
    fn finish_document_save(
        &mut self,
        id: u64,
        seq: u64,
        path: &Path,
        text: &str,
        result: Result<bool, String>,
        purpose: SavePurpose,
        cx: &mut Context<Self>,
    ) {
        self.write_gate.finish(id);
        let Some(ix) = self.document_index(id) else {
            return;
        };
        if self.documents[ix].write_seq != seq {
            return;
        }
        match result {
            Ok(true) => {
                self.settle_saved_document(id, path, text, cx);
                if purpose == SavePurpose::AutoSave {
                    self.flash_auto_saved(cx);
                }
            }
            Ok(false) => {}
            Err(error) => {
                let message = match purpose {
                    SavePurpose::AutoSave => format!("自动保存失败：{error}"),
                    SavePurpose::Explicit => format!("保存失败：{error}"),
                };
                self.show_command_notice(message, NoticeKind::Error, cx);
            }
        }
    }

    /// Settle document `id` after `text` was written to `path`: the saved
    /// digest, dirty mark against the live buffer (an edit during the write
    /// stays dirty), the disk baseline and clearing the external-change flag
    /// this write just resolved. A path change then follows the same path
    /// change routine as a tree rename: kind, outline, highlighter, compile,
    /// language server and tree all move with it.
    pub(crate) fn settle_saved_document(
        &mut self,
        id: u64,
        path: &Path,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.document_index(id) else {
            return;
        };
        let old_path = self.documents[ix].file_path.clone();
        let current_text = self.documents[ix].editor_text(cx);
        {
            let doc = &mut self.documents[ix];
            doc.file_path = Some(path.to_path_buf());
            doc.saved_digest = Some(digest(text));
            doc.dirty = doc.saved_digest != Some(digest(&current_text));
            doc.disk_snapshot = DiskSnapshot::stat(path);
            doc.external_changed = false;
        }
        self.cache_file_text(path, text);
        let path_changed = old_path
            .as_deref()
            .is_none_or(|old| !paths_equal(old, path));
        if !path_changed {
            return;
        }
        // A pinned entry follows its document through Save As: the pin
        // names the document, not one particular path. An untitled document
        // was never pinned, so only a real old path can own the pin.
        follow_pin_after_save(&mut self.pinned_entry, old_path.as_deref(), path);
        self.record_recent_file(path, cx);
        self.apply_document_path_change(id, old_path.as_deref(), path, cx);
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

    /// Write document `ix` to `path` and settle its save state. This blocking
    /// form is for callers that need the result before continuing (closing,
    /// quitting, the agent command); the explicit save commands use
    /// [`Self::spawn_document_save`] instead. It still claims a sequence
    /// number and takes the document's write lock, so an auto-save that is
    /// already running finishes first and a queued older one skips.
    pub(crate) fn save_document_to(
        &mut self,
        ix: usize,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> bool {
        let path = absolute_path(path);
        let Some(doc) = self.documents.get(ix) else {
            return false;
        };
        let id = doc.id;
        let text = doc.editor_text(cx);
        let seq = self.reserve_write(id);
        self.documents[ix].write_seq = seq;
        let result = write_if_latest(&self.write_gate, id, seq, path.clone(), text.clone());
        self.write_gate.finish(id);
        match result {
            Ok(true) => {
                self.settle_saved_document(id, &path, &text, cx);
                true
            }
            Ok(false) => false,
            Err(error) => {
                self.show_command_notice(format!("保存失败：{error}"), NoticeKind::Error, cx);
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
        let id = self.focus_doc().id;
        let Some(path) = self.focus_doc().file_path.clone() else {
            self.handle_save_as(window, cx);
            return;
        };
        let text = self.focus_doc().editor_text(cx);
        self.spawn_document_save(id, absolute_path(path), text, SavePurpose::Explicit, cx);
        cx.notify();
    }

    pub fn handle_save_as(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        // The destination belongs to the document that was focused when the
        // dialog opened, not whatever happens to be focused when its answer
        // drains on a later frame.
        let id = self.focus_doc().id;
        let task = self.prompt_save_as(cx);
        cx.spawn(async move |this, cx| {
            let Some(path) = task.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.pending_save_as = Some((id, absolute_path(path)));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_untitled_first_save_does_not_claim_the_pin() {
        let mut pinned: Option<PathBuf> = None;
        follow_pin_after_save(&mut pinned, None, Path::new("/tmp/first.typ"));
        assert_eq!(pinned, None, "no old path can own the pin");
    }

    #[test]
    fn a_pinned_document_follows_its_save_as() {
        let mut pinned = Some(PathBuf::from("/tmp/chapter.typ"));
        follow_pin_after_save(
            &mut pinned,
            Some(Path::new("/tmp/chapter.typ")),
            Path::new("/tmp/chapter-v2.typ"),
        );
        assert_eq!(pinned, Some(PathBuf::from("/tmp/chapter-v2.typ")));
    }

    #[test]
    fn a_pin_on_another_document_stays_put() {
        let mut pinned = Some(PathBuf::from("/tmp/other.typ"));
        follow_pin_after_save(
            &mut pinned,
            Some(Path::new("/tmp/chapter.typ")),
            Path::new("/tmp/chapter-v2.typ"),
        );
        assert_eq!(pinned, Some(PathBuf::from("/tmp/other.typ")));
    }
}
