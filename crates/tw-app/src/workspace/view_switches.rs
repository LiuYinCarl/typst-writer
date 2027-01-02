//! View switches: the per-tab gutter/soft-wrap toggles with their per-path
//! memory, the live-preview and scroll-sync toggles, the seeded switches
//! for fresh tabs, and the app-menu rebuild.

use super::*;

impl WorkspaceView {
    /// The view switches a tab for `path` starts out with: the remembered
    /// override of the document's path when one exists, the global defaults
    /// otherwise (and always for an untitled document).
    pub(crate) fn seed_view_switches(&self, path: Option<&Path>) -> (bool, bool) {
        match path.and_then(|path| self.settings.view_override(path)) {
            Some((line_numbers, soft_wrap)) => (line_numbers, soft_wrap),
            None => (self.settings.line_numbers, self.settings.soft_wrap),
        }
    }

    /// Rebuild the app menus from the current settings: the「打开最近」
    /// submenu, the auto-save checkmark and the view switches. The view
    /// checkmarks report the active tab, not the settings.
    /// `Context` derefs to `App`, which owns the platform menu bar.
    pub(crate) fn refresh_app_menus(&mut self, cx: &mut Context<Self>) {
        let view = ViewSwitches {
            line_numbers: self.focus_doc().line_numbers,
            soft_wrap: self.focus_doc().soft_wrap,
        };
        cx.set_menus(crate::app_menus(
            &self.settings,
            view,
            self.split_open,
            self.settings.split_vertical,
        ));
    }

    /// Toggle live preview and persist the choice. Re-enabling compiles the
    /// preview entry once so the preview catches up instead of waiting for
    /// the next keystroke;「重新编译」keeps working either way.
    pub(crate) fn toggle_live_preview(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.settings.live_preview = !self.settings.live_preview;
        if self.settings.live_preview {
            self.submit_entry(cx);
        }
        self.save_settings();
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Toggle preview-follows-cursor and persist the choice. Re-enabling
    /// follows the caret once right away, so the preview catches up instead
    /// of waiting for the next cursor move.
    pub(crate) fn toggle_scroll_sync(&mut self, cx: &mut Context<Self>) {
        self.settings.scroll_sync = !self.settings.scroll_sync;
        // A toggle kills any pending reverse sync: while sync is off the
        // wheel listener does not schedule one, and re-enabling follows the
        // caret instead of a burst that was already in flight.
        self.reverse_scroll_version.bump();
        if self.settings.scroll_sync {
            self.synced_cursor_byte = None;
            self.scheduled_cursor_byte = None;
            self.sync_preview_to_cursor(cx);
        }
        self.save_settings();
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Toggle the line-number gutter of the focused tab and apply it to its
    /// editor. View switches are per tab; a stored document also writes its
    /// switches to the per-path memory, so reopening it seeds from them.
    pub(crate) fn toggle_line_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = {
            let doc = self.focus_doc_mut();
            doc.line_numbers = !doc.line_numbers;
            doc.line_numbers
        };
        self.focus_doc().editor.update(cx, |editor, cx| {
            editor.set_line_number(shown, window, cx);
        });
        self.record_view_override(cx);
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Toggle soft wrap in the focused tab and apply it to its editor. The
    /// state setter re-lays the text out and keeps the viewport sane across
    /// the change; other tabs keep their own wrap state, and a stored
    /// document writes its switches to the per-path memory.
    pub(crate) fn toggle_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wrap = {
            let doc = self.focus_doc_mut();
            doc.soft_wrap = !doc.soft_wrap;
            doc.soft_wrap
        };
        self.focus_doc().editor.update(cx, |editor, cx| {
            editor.set_soft_wrap(wrap, window, cx);
        });
        self.record_view_override(cx);
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Remember the active document's view switches under its path and
    /// persist them through the throttled settings save. An untitled
    /// document has no path to remember under.
    fn record_view_override(&mut self, cx: &mut Context<Self>) {
        // The toggles apply to the focused group's document, which is the
        // right group's while it holds the focus; recording the left tab's
        // path there would write the focused tab's switches under the wrong
        // file (or skip a stored focused document when the left one is
        // untitled).
        let doc = self.focus_doc();
        let Some(path) = doc.file_path.clone() else {
            return;
        };
        self.settings
            .push_view_override(&path, doc.line_numbers, doc.soft_wrap);
        self.schedule_settings_save(cx);
    }
}
