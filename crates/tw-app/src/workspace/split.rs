//! Split editing: the secondary editor group, its tab strip, and the
//! focus switching between the two groups over the shared document pool.

use super::*;

impl WorkspaceView {
    /// The「分屏」command: show or collapse the secondary editor group.
    pub(crate) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.set_split_open(!self.split_open, window, cx);
    }

    /// Show or collapse the secondary group. Opening points it at a
    /// document the left group is not showing, if one is open -- one editor
    /// state must never be mounted twice in the same window, so with a
    /// single document the group starts on its empty placeholder until
    /// another tab is chosen there. Collapsing keeps the left group's
    /// context untouched and hands the entry-following surfaces back to it.
    pub(crate) fn set_split_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.split_open == open {
            return;
        }
        self.split_open = open;
        if open {
            self.secondary_active = (0..self.documents.len()).find(|&ix| ix != self.active);
            self.sync_secondary_cursor(cx);
        } else {
            let secondary_held_focus = self.focused_pane == PaneFocus::Secondary;
            self.secondary_active = None;
            self.focused_pane = PaneFocus::Primary;
            if secondary_held_focus {
                // The entry surfaces were following the secondary group's
                // document; move them back onto the left group's.
                self.refocus_entry(window, cx);
            }
        }
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Switch the shape of the two split groups: `true` stacks them
    /// vertically (the primary group on top), `false` puts them side by
    /// side. The tree keeps anchoring the left edge either way, and the
    /// preview keeps its own side setting. Persisted like the preview side;
    /// rebuilding the menus reports the choice on the direction submenu.
    pub(crate) fn set_split_direction(&mut self, vertical: bool, cx: &mut Context<Self>) {
        if self.settings.split_vertical == vertical {
            return;
        }
        self.settings.split_vertical = vertical;
        self.save_settings();
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Make `pane` the focused group and point the entry-following surfaces
    /// at its document. The split closed, there is only the primary group.
    pub(crate) fn set_focused_pane(
        &mut self,
        pane: PaneFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if pane == PaneFocus::Secondary && !self.split_open {
            return;
        }
        if self.focused_pane == pane {
            return;
        }
        self.focused_pane = pane;
        self.refocus_entry(window, cx);
    }

    /// Point the entry-following surfaces at the focused group's document:
    /// recompile (the entry follows the focus while nothing is pinned),
    /// reset the follow state, balance the language-server entry and
    /// repaint squiggles. The focus click itself already moved the caret
    /// surface; this moves everything that reads the entry.
    fn refocus_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.focus_doc_index();
        let text = self.documents[ix].editor_text(cx);
        if self.pinned_entry.is_none() {
            self.documents[ix].compile_status = CompileStatus::Compiling;
            self.submit_entry(cx);
            self.reset_preview_follow();
        }
        self.lsp_sync_document_uri(ix, &text, cx);
        self.apply_doc_diagnostics(ix, &text, cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Switch the secondary group's tab. The right group never renders the
    /// document the left group is showing (one editor state must not be
    /// mounted twice), so a click on that one tab is a no-op. Clicking any
    /// other tab focuses the right group.
    pub(crate) fn switch_secondary_tab(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.split_open || ix >= self.documents.len() || ix == self.active {
            return;
        }
        if self.secondary_active != Some(ix) {
            self.secondary_active = Some(ix);
            self.activate_secondary_document(window, cx);
            return;
        }
        // Already shown: the click only asks for focus.
        self.set_focused_pane(PaneFocus::Secondary, window, cx);
    }

    /// Point the secondary group's surfaces at its document: re-apply the
    /// per-tab view switches, and -- while nothing is pinned -- move the
    /// compile entry onto it. The left group's editor, cursor label and
    /// follow state stay untouched.
    pub(crate) fn activate_secondary_document(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self
            .secondary_active
            .filter(|&ix| ix < self.documents.len())
        else {
            return;
        };
        self.focused_pane = PaneFocus::Secondary;
        let text = self.documents[ix].editor_text(cx);
        // Per-tab view switches ride with the tab, exactly as they do when
        // a tab comes forward in the left group.
        let (line_numbers, soft_wrap) = {
            let doc = &self.documents[ix];
            (doc.line_numbers, doc.soft_wrap)
        };
        self.documents[ix].editor.update(cx, |editor, cx| {
            editor.set_line_number(line_numbers, window, cx);
            editor.set_soft_wrap(soft_wrap, window, cx);
        });
        if self.pinned_entry.is_none() {
            self.documents[ix].compile_status = CompileStatus::Compiling;
            self.submit_entry(cx);
            self.reset_preview_follow();
        }
        self.lsp_sync_document_uri(ix, &text, cx);
        self.apply_doc_diagnostics(ix, &text, cx);
        self.sync_secondary_cursor(cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Point the secondary footer's cursor label at the document the
    /// secondary group currently shows. Every path that moves the group's
    /// pointer lands here: opening the split, a tab switch inside the group,
    /// a primary switch that swaps the two pointers, and a close that shifts
    /// the indices. With the group on its empty placeholder the label keeps
    /// observing its last editor -- the footer is not rendered with a label
    /// then.
    pub(crate) fn sync_secondary_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self
            .secondary_active
            .filter(|&ix| ix < self.documents.len())
        else {
            return;
        };
        let editor = self.documents[ix].editor.clone();
        self.secondary_cursor_status
            .update(cx, |status, cx| status.set_editor(editor, cx));
    }

    /// The right editor group: its own tab strip over the shared document
    /// pool, the editor of the document its pointer names (or a hint while
    /// it has none of its own), the footer with its own cursor label, and
    /// the close button that collapses the group.
    pub(crate) fn render_secondary_editor_pane(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let editor_zoom = self.settings.editor_zoom;
        let content = match self
            .secondary_active
            .filter(|&ix| ix < self.documents.len())
        {
            Some(ix) => {
                let editor = Editor::new(&self.documents[ix].editor)
                    .size_full()
                    .text_size(theme.mono_font_size * editor_zoom);
                div().flex_1().min_h_0().child(editor).into_any_element()
            }
            None => div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(SMALL_TEXT))
                .text_color(theme.muted_foreground)
                .child("在此组选择一个其他标签即可并排查看")
                .into_any_element(),
        };

        // The footer mirrors the left group's, but reports this group's own
        // document's caret. On the empty placeholder there is no document to
        // report a caret for, so the label is left out entirely instead of
        // showing a stale or synthetic position; the footer strip itself
        // stays so the group's height does not jump when a tab moves in.
        // The editor zoom stays a global setting: the left footer's stepper
        // (and the view menu) drive it for both groups, so this footer
        // carries no stepper of its own.
        let footer = pane_footer(cx)
            .debug_selector(|| "editor-footer-secondary".into())
            .when_some(
                self.secondary_active
                    .filter(|&ix| ix < self.documents.len()),
                |footer, _| footer.child(self.secondary_cursor_status.clone()),
            )
            .child(div().flex_1());

        let pane = super::tab_drag::drop_target_pane(
            v_flex()
                .id("editor-pane-secondary")
                .debug_selector(|| "editor-pane-secondary".into())
                .size_full()
                .relative()
                .bg(theme.background)
                // Focus follows the press, exactly as in the left group.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                        this.set_focused_pane(PaneFocus::Secondary, window, cx)
                    }),
                )
                .child(self.render_secondary_tab_strip(cx))
                // The toolbar shows only where there is document content;
                // the group's empty placeholder gets none.
                .when_some(
                    self.secondary_active
                        .filter(|&ix| ix < self.documents.len()),
                    |pane, _| pane.child(self.render_secondary_format_toolbar(cx)),
                )
                .child(content)
                .child(footer)
                // The highlight paints last, so it stays visible over the
                // group's own surfaces.
                .when(self.tab_drag_receptive(PaneFocus::Secondary), |pane| {
                    pane.child(super::tab_drag::tab_drag_highlight(
                        theme.accent,
                        "tab-drag-highlight-secondary",
                    ))
                }),
            PaneFocus::Secondary,
            cx,
        );
        // The group separator follows the split direction: a vertical rule
        // between side-by-side groups, a horizontal one above the stacked
        // group.
        let pane = if self.settings.split_vertical {
            pane.border_t_1()
        } else {
            pane.border_l_1()
        };
        pane.border_color(theme.border)
    }

    /// The secondary group's tab strip: every open document, the group's
    /// own tab highlighted, each tab closable, plus the button that
    /// collapses the whole group. Clicking the left group's tab is a no-op,
    /// since one editor state must not be mounted twice.
    fn render_secondary_tab_strip(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let workspace = cx.entity().downgrade();
        let selected = self.secondary_active;
        let mut bar = TabBar::new("doc-tabs-secondary")
            .small()
            .selected_index(selected.unwrap_or(self.active))
            .on_click(move |ix, window, cx| {
                if let Some(workspace) = workspace.upgrade() {
                    workspace.update(cx, |this, cx| this.switch_secondary_tab(*ix, window, cx));
                }
            });
        for (ix, doc) in self.documents.iter().enumerate() {
            let workspace = cx.entity().downgrade();
            let id = doc.id;
            let label: SharedString = tab_label(doc).into();
            let dirty = doc.dirty;
            // The pinned entry's tab carries the pin mark so the entry stays
            // identifiable while other tabs are on screen.
            let pinned =
                doc.file_path.is_some() && self.pinned_entry.as_deref() == doc.file_path.as_deref();
            // The lifted tab of this strip dims until the drag resolves.
            let dragging = self.is_tab_drag_source(id, PaneFocus::Secondary);
            let tab = Tab::new()
                .debug_selector(move || format!("secondary-tab-{ix}"))
                .aria_label(format!("分屏标签 {label}"))
                .label(label.clone())
                .selected(selected == Some(ix))
                .when(dragging, |tab| tab.opacity(0.45))
                .when(pinned, |tab| {
                    tab.prefix(
                        div()
                            .id(("secondary-tab-pin", ix))
                            .flex_none()
                            .mr_1()
                            .child(
                                crate::assets::Lucide::Pin
                                    .svg()
                                    .flex_none()
                                    .size(px(12.0))
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                })
                .when(dirty, |tab| {
                    tab.prefix(
                        div()
                            .id(("secondary-tab-dirty", ix))
                            .flex_none()
                            .size(px(5.0))
                            .mr_1()
                            .rounded_full()
                            .bg(theme.muted_foreground),
                    )
                })
                .suffix(
                    Button::new(("secondary-close-tab", ix))
                        .ghost()
                        .xsmall()
                        .icon(crate::assets::Lucide::X)
                        .tab_stop(false)
                        .tooltip("关闭标签")
                        .debug_selector(move || format!("secondary-close-tab-{ix}"))
                        .on_click(move |_, window, cx| {
                            // Closing must not also select the tab.
                            cx.stop_propagation();
                            if let Some(workspace) = workspace.upgrade() {
                                workspace.update(cx, |this, cx| {
                                    this.request_close_document(id, window, cx)
                                });
                            }
                        }),
                );
            // The tab lifts for a drag toward the left group, like its
            // counterpart in the primary strip.
            bar = bar.child(super::tab_drag::draggable_tab(
                tab,
                doc.id,
                label,
                PaneFocus::Secondary,
                cx,
            ));
        }
        h_flex()
            .flex_none()
            .min_w_0()
            // Same surface the tab strip itself paints, so the strip and the
            // collapse button read as one bar.
            .bg(theme.tokens.tab_bar)
            .child(bar.flex_1().min_w_0())
            .child(
                Button::new("close-secondary-pane")
                    .ghost()
                    .xsmall()
                    .debug_selector(|| "close-secondary-pane".to_string())
                    .icon(crate::assets::Lucide::X)
                    .tooltip("收起分屏")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.set_split_open(false, window, cx)),
                    ),
            )
    }
}
