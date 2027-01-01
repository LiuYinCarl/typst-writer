//! Overlay dialogs glued to the workspace: the goto-line jump and its
//! dialog, the insert-link and insert-table dialogs, and the openers of
//! the「新建自模板」picker, the「字体」picker and the「文字颜色」palette.
//! The overlay constructors themselves live in `pickers.rs`.

use super::pickers::{build_color_palette, build_font_picker, build_template_picker};
use super::*;

impl WorkspaceView {
    /// Jump to a 0-based line (clamped into the document), the confirm path
    /// of the goto dialog.
    pub(crate) fn goto_line(
        &mut self,
        line_0based: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.editor_text(cx);
        let starts = tw_text::line_starts(&text);
        // `line_starts` is never empty, so the clamp always lands in range.
        let last = starts.len().saturating_sub(1);
        let byte = starts[line_0based.min(last)];
        self.jump_to_byte(byte, window, cx);
    }

    /// Open the「跳转到行」dialog over the workspace. It clamps against the
    /// current line count; confirming jumps and closes, cancelling closes.
    pub(crate) fn open_goto_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let line_count = tw_text::line_count(&self.editor_text(cx));
        let ws_confirm = workspace.clone();
        let ws_cancel = workspace;
        self.goto_dialog = Some(cx.new(|dialog_cx| {
            crate::goto_dialog::GotoDialog::new(
                window,
                dialog_cx,
                line_count,
                move |line, window, cx| {
                    if let Some(workspace) = ws_confirm.upgrade() {
                        workspace.update(cx, |this, cx| {
                            this.goto_dialog = None;
                            this.goto_line(line, window, cx);
                        });
                    }
                },
            )
            .with_on_cancel(move |window, cx| {
                if let Some(workspace) = ws_cancel.upgrade() {
                    workspace.update(cx, |this, cx| {
                        this.goto_dialog = None;
                        this.focus_editor(window, cx);
                        cx.notify();
                    });
                }
            })
        }));
        cx.notify();
    }

    /// Open the「插入链接」dialog over the workspace. The display-text input
    /// starts as the current selection when one exists; confirming wraps or
    /// replaces it (see `insert_link`), cancelling closes.
    pub(crate) fn open_link_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let text = self.editor_text(cx);
        let initial_text = self
            .focus_doc()
            .editor
            .read(cx)
            .selections()
            .first()
            .map(|(range, _)| range.clone())
            .filter(|range| range.start < range.end)
            .map(|range| text[range].to_string())
            .unwrap_or_default();
        let ws_insert = workspace.clone();
        let ws_cancel = workspace;
        self.link_dialog = Some(cx.new(|dialog_cx| {
            crate::link_dialog::LinkDialog::new(
                window,
                dialog_cx,
                &initial_text,
                move |url, text, window, cx| {
                    if let Some(workspace) = ws_insert.upgrade() {
                        workspace.update(cx, |this, cx| {
                            this.link_dialog = None;
                            this.insert_link(url, text, window, cx);
                        });
                    }
                },
            )
            .with_on_cancel(move |window, cx| {
                if let Some(workspace) = ws_cancel.upgrade() {
                    workspace.update(cx, |this, cx| {
                        this.link_dialog = None;
                        this.focus_editor(window, cx);
                        cx.notify();
                    });
                }
            })
        }));
        cx.notify();
    }

    /// Apply a confirmed link: a non-empty live selection becomes the
    /// display text of a wrapped `#link("url")[...]` call, otherwise the
    /// snippet inserts at the caret as one undoable step.
    pub(crate) fn insert_link(
        &mut self,
        url: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The confirmed display text is authoritative for both an empty caret
        // and an existing selection. An empty label falls back to the URL.
        let snippet = crate::link_dialog::link_snippet(&url, &text);
        self.apply_format(
            |t, r| tw_markup::insert::insert_literal(t, r, &snippet),
            window,
            cx,
        );
        // The dialog held focus; typing belongs back in the document.
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Open the「插入表格」dialog over the workspace; confirming inserts a
    /// `table_skeleton` at the caret as one undoable step, cancelling closes.
    pub(crate) fn open_table_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let ws_insert = workspace.clone();
        let ws_cancel = workspace;
        self.table_dialog = Some(cx.new(|dialog_cx| {
            crate::table_dialog::TableDialog::new(
                window,
                dialog_cx,
                move |rows, cols, window, cx| {
                    if let Some(workspace) = ws_insert.upgrade() {
                        workspace.update(cx, |this, cx| {
                            this.table_dialog = None;
                            let snippet = tw_markup::insert::table_skeleton(rows, cols);
                            this.apply_format(
                                |t, r| tw_markup::insert::insert_literal(t, r, &snippet),
                                window,
                                cx,
                            );
                            this.focus_editor(window, cx);
                            cx.notify();
                        });
                    }
                },
            )
            .with_on_cancel(move |window, cx| {
                if let Some(workspace) = ws_cancel.upgrade() {
                    workspace.update(cx, |this, cx| {
                        this.table_dialog = None;
                        this.focus_editor(window, cx);
                        cx.notify();
                    });
                }
            })
        }));
        cx.notify();
    }

    /// Open the「新建自模板」picker and prefetch its thumbnails off the UI
    /// thread; the existing picker is updated in place once they are ready.
    pub(crate) fn open_template_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        self.template_picker = Some(build_template_picker(workspace.clone(), HashMap::new(), cx));
        let handle = self
            .template_picker
            .as_ref()
            .expect("picker just mounted")
            .read(cx)
            .focus_handle(cx)
            .clone();
        window.focus(&handle, cx);

        let task = cx.background_spawn(async move {
            let mut thumbnails = HashMap::new();
            for meta in crate::templates::all() {
                if let Some(image) = crate::templates::render_thumbnail(meta.id) {
                    thumbnails.insert(meta.id, image);
                }
            }
            thumbnails
        });
        cx.spawn(async move |this, cx| {
            let thumbnails = task.await;
            this.update(cx, |this, cx| {
                if let Some(picker) = this.template_picker.as_ref() {
                    picker.update(cx, |picker, cx| {
                        picker.set_thumbnails(thumbnails);
                        cx.notify();
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Open the「文字颜色」palette over the workspace. Unlike the template
    /// picker there is no background phase: the palette is built and focused
    /// synchronously, seeded with the recently used colors from settings.
    pub(crate) fn open_color_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let recent = self.settings.recent_colors.clone();
        self.color_palette = Some(build_color_palette(workspace, recent, window, cx));
        let handle = self
            .color_palette
            .as_ref()
            .expect("palette just mounted")
            .read(cx)
            .focus_handle(cx)
            .clone();
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Open the「字体」picker over the workspace, listing every font family
    /// the engine can resolve. Choosing one applies it as an edit and closes
    /// the picker; cancelling closes without touching the document.
    pub(crate) fn open_font_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let fonts = self.engine.font_families();
        if fonts.is_empty() {
            self.show_command_notice("没有可用字体", NoticeKind::Error, cx);
            return;
        }
        let workspace = cx.entity().downgrade();
        self.font_picker = Some(build_font_picker(workspace, fonts, window, cx));
        cx.notify();
    }

    /// Apply `family` to the focused document: a non-empty selection is
    /// wrapped as `#text(font: "...")[...]` (an existing simple font wrap
    /// has its family replaced); with no selection the document font rule
    /// `#set text(font: "...")` is inserted at the top or updated in place.
    pub(crate) fn apply_font_family(
        &mut self,
        family: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let family = family.trim().to_string();
        if family.is_empty() {
            return;
        }
        let Some(range) = self
            .focus_doc()
            .editor
            .read(cx)
            .selections()
            .first()
            .map(|(range, _)| range.clone())
        else {
            return;
        };
        if range.start < range.end {
            self.apply_format(
                |text, range| tw_markup::format::wrap_font_plan(text, range, &family),
                window,
                cx,
            );
        } else {
            self.apply_format(
                |text, range| tw_markup::format::set_document_font_plan(text, range.start, &family),
                window,
                cx,
            );
        }
    }
}
