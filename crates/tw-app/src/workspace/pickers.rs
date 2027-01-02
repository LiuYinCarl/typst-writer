//! Constructors of the workspace overlays: the「新建自模板」template picker,
//! the「字体」picker and the「文字颜色」palette, wired back into the
//! workspace with their confirm/cancel callbacks. The openers live in
//! `dialogs.rs`.

use super::*;

/// Build the「新建自模板」picker wired back into the workspace: picking a
/// template opens it in a new tab; cancelling just closes.
pub(crate) fn build_template_picker(
    workspace: gpui::WeakEntity<WorkspaceView>,
    thumbnails: HashMap<&'static str, Arc<gpui::RenderImage>>,
    cx: &mut App,
) -> Entity<crate::template_dialog::TemplatePicker> {
    let ws_pick = workspace.clone();
    let ws_cancel = workspace;
    cx.new(|picker_cx| {
        crate::template_dialog::TemplatePicker::new(picker_cx, move |id, window, cx| {
            if let Some(workspace) = ws_pick.upgrade() {
                workspace.update(cx, |this, cx| {
                    this.template_picker = None;
                    let content = crate::templates::content(id).to_string();
                    this.open_document_tab(content, None, window, cx);
                });
            }
        })
        .with_on_cancel(move |window, cx| {
            if let Some(workspace) = ws_cancel.upgrade() {
                workspace.update(cx, |this, cx| {
                    this.template_picker = None;
                    this.focus_editor(window, cx);
                    cx.notify();
                });
            }
        })
        .with_thumbnails(thumbnails)
    })
}

/// Build the「文字颜色」palette wired back into the workspace: applying a
/// choice wraps or unwraps the selection through the format primitives,
/// records the color as recently used, closes the palette and reports the
/// change; cancelling just closes.
pub(crate) fn build_color_palette(
    workspace: gpui::WeakEntity<WorkspaceView>,
    recent: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<crate::color_palette::ColorPaletteOverlay> {
    let ws_apply = workspace.clone();
    let ws_cancel = workspace;
    cx.new(|palette_cx| {
        crate::color_palette::ColorPaletteOverlay::new(
            palette_cx,
            recent,
            window,
            move |choice, window, cx| {
                if let Some(workspace) = ws_apply.upgrade() {
                    workspace.update(cx, |this, cx| {
                        // Close the palette first: `apply_format` refuses to
                        // run while a modal is mounted, so the old palette
                        // would swallow the choice. This mirrors the font
                        // picker, which clears its overlay before applying.
                        this.color_palette = None;
                        let recent_hex: Option<String> = match &choice {
                            crate::color_palette::ColorChoice::Named(name) => {
                                crate::color_palette::named_hex(name).map(str::to_string)
                            }
                            crate::color_palette::ColorChoice::Hex(hex) => {
                                crate::color_palette::normalize_hex(hex)
                            }
                            crate::color_palette::ColorChoice::Clear => None,
                        };
                        let label = match &choice {
                            crate::color_palette::ColorChoice::Named(name) => {
                                format!("文字颜色：{name}")
                            }
                            crate::color_palette::ColorChoice::Hex(hex) => {
                                let normalized = crate::color_palette::normalize_hex(hex)
                                    .unwrap_or_else(|| hex.clone());
                                format!("文字颜色：{normalized}")
                            }
                            crate::color_palette::ColorChoice::Clear => {
                                "已清除文字颜色".to_string()
                            }
                        };
                        match choice {
                            crate::color_palette::ColorChoice::Named(name) => {
                                this.apply_format(
                                    |t, r| {
                                        tw_markup::format::wrap_color_plan(
                                            t,
                                            r,
                                            tw_markup::format::ColorValue::Named(name),
                                        )
                                    },
                                    window,
                                    cx,
                                );
                            }
                            crate::color_palette::ColorChoice::Hex(hex) => {
                                let normalized =
                                    crate::color_palette::normalize_hex(&hex).unwrap_or(hex);
                                this.apply_format(
                                    move |t, r| {
                                        tw_markup::format::wrap_color_plan(
                                            t,
                                            r,
                                            tw_markup::format::ColorValue::Hex(&normalized),
                                        )
                                    },
                                    window,
                                    cx,
                                );
                            }
                            crate::color_palette::ColorChoice::Clear => {
                                this.apply_format(tw_markup::format::unwrap_color_plan, window, cx);
                            }
                        }
                        if let Some(hex) = recent_hex {
                            this.settings.push_recent_color(&hex);
                            this.save_settings();
                        }
                        window.push_notification(
                            gpui_component::notification::Notification::info(label),
                            cx,
                        );
                        this.focus_editor(window, cx);
                    });
                }
            },
        )
        .with_on_cancel(move |window, cx| {
            if let Some(workspace) = ws_cancel.upgrade() {
                workspace.update(cx, |this, cx| {
                    this.color_palette = None;
                    this.focus_editor(window, cx);
                    cx.notify();
                });
            }
        })
    })
}

/// Build the「字体」picker wired back into the workspace: choosing a family
/// applies it to the focused document through the format primitives, closes
/// the picker, reports the change and returns focus to the editor;
/// cancelling just closes and refocuses the editor.
pub(crate) fn build_font_picker(
    workspace: gpui::WeakEntity<WorkspaceView>,
    fonts: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<crate::font_picker::FontPickerOverlay> {
    let ws_apply = workspace.clone();
    let ws_cancel = workspace;
    cx.new(|picker_cx| {
        crate::font_picker::FontPickerOverlay::new(
            picker_cx,
            window,
            fonts,
            move |family, window, cx| {
                if let Some(workspace) = ws_apply.upgrade() {
                    workspace.update(cx, |this, cx| {
                        this.font_picker = None;
                        this.apply_font_family(&family, window, cx);
                        this.show_command_notice(
                            format!("已设置字体：{family}"),
                            NoticeKind::Info,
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
                    this.font_picker = None;
                    this.focus_editor(window, cx);
                    cx.notify();
                });
            }
        })
    })
}
