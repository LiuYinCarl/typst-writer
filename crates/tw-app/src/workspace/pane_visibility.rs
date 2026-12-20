//! Pane visibility: the editor and preview panes' independent show/hide
//! switches.
//!
//! The two panes toggle independently, one click per reveal/hide, and every
//! entry point (toolbar buttons, pane footers, the view menu) funnels into
//! the setters here. The single invariant is「至少一个面板可见」: a hide
//! that would leave nothing on screen is rejected with a command notice,
//! and the settings stay untouched.

use super::*;

impl WorkspaceView {
    /// Show or hide the preview pane. Hiding the last visible pane is
    /// rejected with a notice and changes nothing.
    pub(crate) fn set_preview_visible(
        &mut self,
        visible: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        if !visible && !self.settings.editor_visible {
            self.show_command_notice("至少保留一个面板", NoticeKind::Error, cx);
            return;
        }
        if self.settings.preview_visible == visible {
            return;
        }
        self.settings.preview_visible = visible;
        self.save_settings();
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// The「显示预览」command and every preview pane toggle entry.
    pub(crate) fn toggle_preview_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = !self.settings.preview_visible;
        self.set_preview_visible(visible, window, cx);
    }

    /// Show or hide the source editor pane. Hiding the last visible pane is
    /// rejected with a notice and changes nothing.
    pub(crate) fn set_editor_visible(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        if !visible && !self.settings.preview_visible {
            self.show_command_notice("至少保留一个面板", NoticeKind::Error, cx);
            return;
        }
        if self.settings.editor_visible == visible {
            return;
        }
        self.settings.editor_visible = visible;
        self.save_settings();
        self.refresh_app_menus(cx);
        if visible {
            // Typing belongs back in the document once the editor returns.
            self.focus_editor(window, cx);
        } else {
            // The editor (and possibly its focus) unmounts with the pane.
            // Parking the keyboard on the workspace root keeps the dispatch
            // path alive, so the view menu and global shortcuts still reach
            // the workspace's handlers while only the preview shows.
            window.focus(&self.workspace_focus, cx);
        }
        cx.notify();
    }

    /// The「显示编辑器」command and every editor pane toggle entry.
    pub(crate) fn toggle_editor_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = !self.settings.editor_visible;
        self.set_editor_visible(visible, window, cx);
    }

    /// `(editor_visible, preview_visible)`, exposed for UI verification of
    /// the toggles and the invariant.
    #[doc(hidden)]
    pub fn pane_visibility_for_testing(&self) -> (bool, bool) {
        (self.settings.editor_visible, self.settings.preview_visible)
    }
}
