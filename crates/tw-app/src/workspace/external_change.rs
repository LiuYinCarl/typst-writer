//! External-change detection: the disk snapshot model, the re-stat pass that
//! compile landings and a periodic poll both run, and the
//!「重新加载」/「保留我的版本」answers to the external-change note.

use super::*;

/// How often the open documents' files are re-stated between compiles: one
/// stat per open document, cheap enough to run unconditionally, and short
/// enough that an outside write shows up about as soon as the user is back
/// in the window. Public so the headless tests can move the clock by
/// exactly one poll.
pub const EXTERNAL_CHANGE_POLL: Duration = Duration::from_secs(2);

impl WorkspaceView {
    /// Watch the open documents' files between compiles, so that an outside
    /// write is noticed with live preview off or while nothing is typed:
    /// every [`EXTERNAL_CHANGE_POLL`] the same re-stat pass runs that a
    /// compile landing triggers.
    pub(crate) fn spawn_external_change_watch(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EXTERNAL_CHANGE_POLL).await;
                if this
                    .update(cx, |this, cx| this.refresh_external_changes(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Re-stat every open document's file and mark the ones whose disk state
    /// no longer matches the snapshot taken at open/save/reload time. Runs on
    /// compile landings -- the cheapest steady moment after every relevant
    /// interaction (edits settle, tabs switch, pins change, refresh runs) --
    /// and on the poll of [`Self::spawn_external_change_watch`], which
    /// covers the stretches without a compile: the UI toolkit keeps
    /// window-activation notifications private, so there is no public
    /// re-focus hook to hang this on. The cost is one stat per open
    /// document per run.
    pub(crate) fn refresh_external_changes(&mut self, cx: &mut Context<Self>) {
        let mut noticed = false;
        // Documents with a write in flight are skipped: the disk is about to
        // change because of the app's own save, and comparing the fresh stat
        // against the old baseline would mistake that write for an external
        // edit.
        let saving: Vec<u64> = self
            .documents
            .iter()
            .filter(|doc| self.write_gate.has_in_flight(doc.id))
            .map(|doc| doc.id)
            .collect();
        for doc in &mut self.documents {
            // Sticky once noticed: a later compile must not clear the flag,
            // because the disk still differs from the buffer's baseline.
            // Only reload, keep-my-version or an explicit save resolve it.
            if doc.file_path.is_none() || doc.external_changed {
                continue;
            }
            if saving.contains(&doc.id) {
                continue;
            }
            let path = doc.file_path.clone();
            if path
                .as_deref()
                .is_some_and(|path| disk_differs(doc.disk_snapshot, path))
            {
                doc.external_changed = true;
                noticed = true;
            }
        }
        if noticed {
            cx.notify();
        }
    }

    /// The「重新加载」click on the external-change note. A clean document
    /// reloads from disk right away; a dirty one confirms first, because
    /// reloading discards the unsaved edits and must never happen silently.
    pub(crate) fn handle_external_reload_click(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        let doc = self.focus_doc();
        if !doc.external_changed || doc.file_path.is_none() {
            return;
        }
        if !doc.dirty {
            self.reload_active_document_from_disk(window, cx);
            return;
        }
        let prompt = window.prompt(
            PromptLevel::Warning,
            "文件已在磁盘上修改",
            Some("重新加载会丢弃未保存的修改。"),
            &[
                PromptButton::ok("重新加载"),
                PromptButton::cancel("取消"),
                PromptButton::new("保留我的版本"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = prompt.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match choice {
                0 => this.reload_active_document_from_disk(window, cx),
                2 => this.keep_active_document_version(window, cx),
                _ => {
                    this.focus_editor(window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Read the focused document's file back into the editor through the
    /// per-document replace path ([`Self::load_document_at`]), which
    /// recompiles, re-syncs the language-server entry and re-applies
    /// diagnostics. The replace path also re-takes the disk snapshot, so the
    /// note clears.
    fn reload_active_document_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.focus_doc().file_path.clone() else {
            return;
        };
        let id = self.focus_doc().id;
        let read_path = path.clone();
        // Reading a possibly large file happens off the UI thread; the
        // resulting text is applied to the document the reload started for,
        // resolved by its stable id (a close or switch meanwhile skips it).
        let task = cx.background_spawn(async move {
            std::fs::read_to_string(&read_path).map(|t| (read_path, t))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok((loaded_path, text)) => {
                    if let Some(ix) = this.document_index(id)
                        && this.documents[ix]
                            .file_path
                            .as_deref()
                            .is_some_and(|current| paths_equal(current, &loaded_path))
                    {
                        this.load_document_at(ix, text, Some(loaded_path), window, cx);
                    }
                }
                Err(error) => {
                    this.show_command_notice(
                        format!("无法重新加载 {}: {error}", path.display()),
                        NoticeKind::Error,
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// The「保留我的版本」answer: treat the disk content as already seen.
    /// The buffer stays untouched and no recompile runs; the snapshot moves
    /// to the file's current state so only later outside writes notify.
    pub(crate) fn keep_active_document_version(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.focus_doc().file_path.clone() else {
            return;
        };
        let ix = self.focus_doc_index();
        let id = self.documents[ix].id;
        let doc = &mut self.documents[ix];
        doc.disk_snapshot = DiskSnapshot::stat(&path);
        doc.external_changed = false;
        // The auto-save timer the pending conflict suppressed is gone: arm
        // a fresh one so an auto-saved document with unsaved changes still
        // settles onto the disk. A newer edit replaces this timer with its
        // own, and a clean document lets the due check decline.
        let version = self.documents[ix].changed_version;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTO_SAVE_IDLE).await;
            this.update(cx, |this, cx| this.auto_save_if_due(id, version, cx))
                .ok();
        })
        .detach();
        self.focus_editor(window, cx);
        cx.notify();
    }
}

/// Disk state a document was last opened, saved or reloaded against:
/// modification time plus size, all a stat can tell without reading the
/// file back. A rewrite that preserves both values (same-size write inside
/// one timestamp step) is indistinguishable at this cost; reloads of dirty
/// documents additionally go through a confirmation, so nothing is ever
/// silently overwritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiskSnapshot {
    pub(crate) mtime: Option<SystemTime>,
    pub(crate) size: u64,
}

impl DiskSnapshot {
    /// Snapshot `path`'s current disk state; `None` when the file cannot be
    /// stated (missing or inaccessible).
    pub(crate) fn stat(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            mtime: metadata.modified().ok(),
            size: metadata.len(),
        })
    }
}

/// Whether `current` describes a file state other than `baseline`. Either
/// side missing (the file vanished, or there never was a baseline) never
/// counts as a change: with nothing comparable, no note should fire.
pub(crate) fn snapshot_differs(
    baseline: Option<DiskSnapshot>,
    current: Option<DiskSnapshot>,
) -> bool {
    match (baseline, current) {
        (Some(baseline), Some(current)) => baseline != current,
        _ => false,
    }
}

/// Whether `path`'s disk state now differs from `baseline`.
pub(crate) fn disk_differs(baseline: Option<DiskSnapshot>, path: &Path) -> bool {
    snapshot_differs(baseline, DiskSnapshot::stat(path))
}
