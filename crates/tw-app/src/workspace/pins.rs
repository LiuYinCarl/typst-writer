//! Preview entry pin: the「设为预览入口」/「取消固定预览入口」commands and
//! the workspace-level slots that carry a pinned entry's compile artifacts
//! while its own tab is closed.

use super::*;

impl WorkspaceView {
    /// Index of the open tab showing the pinned file, if the pinned file is
    /// open at all.
    pub(crate) fn pinned_doc_index(&self) -> Option<usize> {
        let pinned = self.pinned_entry.as_deref()?;
        self.documents.iter().position(|doc| {
            doc.file_path
                .as_deref()
                .is_some_and(|path| paths_equal(path, pinned))
        })
    }

    /// The「设为预览入口」command: pin the active document as the preview
    /// compile entry. Untitled documents have no path to pin and report a
    /// hint instead. Pinning compiles the pinned file right away, so the
    /// preview switches to it even while live preview is paused.
    pub(crate) fn pin_preview_entry(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let Some(path) = self.focus_doc().file_path.clone() else {
            self.show_command_notice(
                "未存储的文档无法设为预览入口，请先存储",
                NoticeKind::Error,
                cx,
            );
            return;
        };
        if self
            .pinned_entry
            .as_deref()
            .is_some_and(|pinned| paths_equal(pinned, &path))
        {
            return;
        }
        self.pinned_entry = Some(path);
        self.invalidate_diagnostics_cache();
        self.clear_pinned_slots();
        self.reset_preview_follow();
        self.submit_entry(cx);
        cx.notify();
    }

    /// The「取消固定预览入口」command: back to the active document as the
    /// entry, recompiling it immediately.
    pub(crate) fn unpin_preview_entry(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.pinned_entry.take().is_none() {
            return;
        }
        self.invalidate_diagnostics_cache();
        self.clear_pinned_slots();
        self.reset_preview_follow();
        self.focus_doc_mut().compile_status = CompileStatus::Compiling;
        self.submit_entry(cx);
        cx.notify();
    }

    /// Reset the slots of a closed pinned entry. Stale output must never
    /// survive a pin change.
    pub(crate) fn clear_pinned_slots(&mut self) {
        self.pinned_artifacts.clear();
    }
}
