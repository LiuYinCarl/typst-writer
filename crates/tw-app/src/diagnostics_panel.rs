//! Bottom diagnostics list.

use std::path::PathBuf;

use gpui::{
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    rems,
};
use lsp_types::Range;
use tw_text::Utf16Pos;

use gpui_component::ActiveTheme;

use crate::workspace::WorkspaceView;

/// One diagnostics row, normalized across the engine and tinymist sources.
#[derive(Debug, Clone)]
pub struct DiagEntry {
    /// 1 = error, 2 = warning, 3/4 = info/hint.
    pub severity: u8,
    pub message: String,
    pub range: Range,
    pub line_label: String,
    /// Set for diagnostics that belong to another source file (for example a
    /// failed `#include`). Those rows are informative only because the editor
    /// currently edits a single main file.
    pub file: Option<PathBuf>,
}

pub fn render(
    this: &mut WorkspaceView,
    _window: &mut Window,
    cx: &mut gpui::Context<WorkspaceView>,
) -> gpui::Div {
    let theme = cx.theme().clone();
    let entries = this.effective_diagnostics(cx);
    let rows: Vec<gpui::AnyElement> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let (chip_text, chip_color) = match entry.severity {
                1 => ("E", theme.danger),
                2 => ("W", theme.warning),
                _ => ("I", theme.accent),
            };
            let line = entry.range.start.line;
            let character = entry.range.start.character;
            let location = match &entry.file {
                Some(path) if entry.line_label.is_empty() => path.display().to_string(),
                Some(path) => format!("{}:{}", path.display(), entry.line_label),
                None => format!("行 {}", entry.line_label),
            };
            let external = entry.file.is_some();
            div()
                .id(gpui::ElementId::Name(format!("diag-{index}").into()))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_0p5()
                .text_size(rems(0.75))
                .hover(|el| el.bg(theme.secondary_hover))
                .when(!external, |el| el.cursor_pointer())
                .on_mouse_down(MouseButton::Left, {
                    let file = entry.file.clone();
                    cx.listener(move |this, _, window, cx| {
                        if file.is_some() {
                            return;
                        }
                        let text = this.editor_text(cx);
                        if let Some(byte) =
                            tw_text::utf16_pos_to_byte(&text, Utf16Pos { line, character })
                        {
                            this.jump_to_byte(byte, window, cx);
                        }
                    })
                })
                .child(
                    div()
                        .px_1()
                        .rounded_xs()
                        .bg(chip_color)
                        .text_color(theme.background)
                        .child(chip_text.to_string()),
                )
                .child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(gpui::SharedString::from(location)),
                )
                .child(
                    div()
                        .text_color(theme.foreground)
                        .child(gpui::SharedString::from(entry.message.clone())),
                )
                .into_any_element()
        })
        .collect();

    let count = rows.len();
    div()
        .w_full()
        .h(px(160.))
        .flex()
        .flex_col()
        .bg(theme.background)
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .px_3()
                .py_1()
                .text_size(rems(0.7))
                .text_color(theme.muted_foreground)
                .border_b_1()
                .border_color(theme.border)
                .child(gpui::SharedString::from(format!("诊断（{count}）"))),
        )
        .child(
            div()
                .id("diag-list")
                .flex_1()
                .overflow_y_scroll()
                .when(count == 0, |el| {
                    el.child(
                        div()
                            .p_3()
                            .text_color(theme.muted_foreground)
                            .child("没有诊断信息"),
                    )
                })
                .children(rows),
        )
}
