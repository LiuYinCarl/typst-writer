//! Bottom diagnostics list, laid out like an issue navigator: a heading with
//! the error and warning counts, then one row per diagnostic with a severity
//! icon, the message and, on the right, where it points.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};
use lsp_types::Range;
use tw_text::Utf16Pos;

use crate::workspace::PaneFocus;

use crate::ToggleDiagnostics;
use crate::assets::Lucide;
use crate::controls::SMALL_TEXT;
use crate::workspace::WorkspaceView;

/// Height of the diagnostics panel.
pub const PANEL_HEIGHT: f32 = 176.0;
/// Upper bound on diagnostics rows painted in one frame. Matches the
/// browse/search bounds of the symbol panel: a project with hundreds of
/// cross-file diagnostics must not pay for every row on every repaint. The
/// footer note reports what was omitted.
const MAX_RENDERED_ROWS: usize = 100;

/// Number of diagnostic rows one frame paints: the smaller of the available
/// entries and the per-frame budget.
fn rendered_row_count(total: usize) -> usize {
    total.min(MAX_RENDERED_ROWS)
}

/// One diagnostics row, normalized across the engine and tinymist sources.
#[derive(Debug, Clone)]
pub struct DiagEntry {
    /// The protocol severity (error / warning / information / hint).
    pub severity: lsp_types::DiagnosticSeverity,
    pub message: String,
    pub range: Range,
    pub line_label: String,
    /// Set for diagnostics that belong to another source file (for example
    /// a failed `#include`); the row opens that file and jumps to the
    /// position. `range` is expressed against that file's content.
    pub file: Option<PathBuf>,
}

impl DiagEntry {
    /// Whether the row marks a compile-breaking problem.
    pub fn is_error(&self) -> bool {
        self.severity == lsp_types::DiagnosticSeverity::ERROR
    }

    /// Whether the row is only a warning.
    pub fn is_warning(&self) -> bool {
        self.severity == lsp_types::DiagnosticSeverity::WARNING
    }

    /// Where the diagnostic points, as shown at the end of its row.
    pub fn location(&self) -> String {
        match &self.file {
            Some(path) if self.line_label.is_empty() => display_name(path),
            Some(path) => format!("{}:{}", display_name(path), self.line_label),
            None if self.line_label.is_empty() => String::new(),
            None => format!("行 {}", self.line_label),
        }
    }
}

/// A path shortened to its file name; long external paths would otherwise
/// push the message out of the row.
fn display_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

impl WorkspaceView {
    pub(crate) fn render_diagnostics_panel(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let entries = self.effective_diagnostics(cx);
        let errors = entries.iter().filter(|entry| entry.is_error()).count();
        let warnings = entries.iter().filter(|entry| entry.is_warning()).count();
        let total_entries = entries.len();
        let heading_color = if errors > 0 {
            theme.danger
        } else if warnings > 0 {
            theme.warning
        } else {
            theme.muted_foreground
        };

        let rows: Vec<AnyElement> = entries
            .iter()
            .take(rendered_row_count(total_entries))
            .enumerate()
            .map(|(index, entry)| {
                let (icon, color) = severity_icon(entry, &theme);
                let location = entry.location();
                let line = entry.range.start.line;
                let character = entry.range.start.character;
                let lines: Vec<&str> = entry
                    .message
                    .lines()
                    .map(str::trim_end)
                    .filter(|line| !line.is_empty())
                    .collect();
                div()
                    .id(ElementId::Name(format!("diag-{index}").into()))
                    .role(Role::ListItem)
                    .debug_selector(move || format!("diag-{index}"))
                    .flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .min_h(px(24.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.list_hover))
                    .on_click({
                        let file = entry.file.clone();
                        cx.listener(move |this, _, window, cx| {
                            // Another file's diagnostic: open it (reusing
                            // its tab when one exists) and jump inside it.
                            if let Some(file) = &file {
                                this.open_path(file.clone(), window, cx);
                                // `open_path` reports failures through a
                                // command notice and leaves the current tab
                                // alone. Jumping in that state would land
                                // on the wrong document with another file's
                                // line/column, so require the target to be
                                // the focused document before jumping.
                                let opened =
                                    this.focus_doc().file_path.as_deref().is_some_and(|active| {
                                        crate::workspace::paths_equal(active, file)
                                    });
                                if !opened {
                                    return;
                                }
                                this.set_focused_pane(PaneFocus::Primary, window, cx);
                            }
                            // The row's position as the text stands now: a
                            // position that no longer fits -- from before
                            // the latest edit -- lands on the nearest place
                            // that does, so the click always goes somewhere
                            // instead of doing nothing.
                            let text = this.editor_text(cx);
                            let byte = tw_text::utf16_pos_to_byte_clamped(
                                &text,
                                Utf16Pos { line, character },
                            );
                            this.jump_to_byte(byte, window, cx);
                        })
                    })
                    .child(
                        icon.svg()
                            .flex_none()
                            .mt(px(3.0))
                            .size(px(14.0))
                            .text_color(color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(theme.foreground)
                            .children(lines.into_iter().enumerate().map(|(ix, line)| {
                                div()
                                    .when(ix > 0, |this| {
                                        this.text_size(px(SMALL_TEXT))
                                            .text_color(theme.muted_foreground)
                                    })
                                    .child(line.to_string())
                            })),
                    )
                    .children((!location.is_empty()).then(|| {
                        div()
                            .flex_none()
                            .mt(px(2.0))
                            .text_size(px(SMALL_TEXT))
                            .text_color(theme.muted_foreground)
                            .child(location)
                    }))
                    .into_any_element()
            })
            .collect();

        v_flex()
            .flex_none()
            .w_full()
            .h(px(PANEL_HEIGHT))
            .bg(theme.background)
            .border_t_1()
            .border_color(theme.border)
            .debug_selector(|| "diagnostics-panel".into())
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(34.0))
                    .px_3()
                    .text_color(theme.muted_foreground)
                    .child(
                        Lucide::TriangleAlert
                            .svg()
                            .flex_none()
                            .size(px(14.0))
                            .text_color(heading_color),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("诊断"),
                    )
                    .child(summary(errors, warnings, &theme))
                    .child(div().flex_1())
                    .child(
                        Button::new("diag-close")
                            .ghost()
                            .xsmall()
                            .debug_selector(|| "diag-close".to_string())
                            .icon(Lucide::X)
                            .tooltip_with_action("关闭诊断面板", &ToggleDiagnostics, None)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_diagnostics(cx))),
                    ),
            )
            .child(
                div()
                    .id("diag-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(rows.is_empty(), |this| this.child(empty_state(&theme)))
                    .when(total_entries > MAX_RENDERED_ROWS, |this| {
                        this.child(
                            div()
                                .debug_selector(|| "diagnostics-truncated".into())
                                .px_3()
                                .py_1()
                                .text_size(px(SMALL_TEXT))
                                .text_color(theme.muted_foreground)
                                .child(format!(
                                    "仅显示前 {MAX_RENDERED_ROWS} 条（共 {total_entries} 条）"
                                )),
                        )
                    })
                    .children(rows),
            )
    }
}

/// The icon and color of a row's severity.
fn severity_icon(entry: &DiagEntry, theme: &gpui_component::Theme) -> (Lucide, gpui::Hsla) {
    if entry.is_error() {
        (Lucide::CircleX, theme.danger)
    } else if entry.is_warning() {
        (Lucide::TriangleAlert, theme.warning)
    } else {
        (Lucide::CircleAlert, theme.info)
    }
}

/// "2 个错误 · 1 个警告", with each count in its severity color. Only the
/// kinds that are present are named.
fn summary(errors: usize, warnings: usize, theme: &gpui_component::Theme) -> AnyElement {
    let mut parts: Vec<AnyElement> = Vec::new();
    let mut push = |count: usize, label: &str, color: gpui::Hsla| {
        if count > 0 {
            parts.push(
                div()
                    .text_color(color)
                    .child(format!("{count} 个{label}"))
                    .into_any_element(),
            );
        }
    };
    push(errors, "错误", theme.danger);
    push(warnings, "警告", theme.warning);
    h_flex()
        .items_center()
        .gap_1p5()
        .text_size(px(SMALL_TEXT))
        .when(parts.is_empty(), |this| this.child("无问题"))
        .children(parts)
        .into_any_element()
}

fn empty_state(theme: &gpui_component::Theme) -> AnyElement {
    v_flex()
        .debug_selector(|| "diagnostics-empty".into())
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_size(px(SMALL_TEXT))
        .text_color(theme.muted_foreground)
        .child(
            Lucide::CircleCheck
                .svg()
                .size(px(20.0))
                .text_color(theme.success),
        )
        .child("没有诊断信息")
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    use lsp_types::DiagnosticSeverity as Sev;

    fn entry(severity: Sev, line: &str, file: Option<&str>) -> DiagEntry {
        DiagEntry {
            severity,
            message: "unknown variable".into(),
            range: Range::default(),
            line_label: line.to_string(),
            file: file.map(PathBuf::from),
        }
    }

    #[test]
    fn severity_predicates_split_errors_from_warnings() {
        assert!(entry(Sev::ERROR, "3", None).is_error());
        assert!(!entry(Sev::ERROR, "3", None).is_warning());
        assert!(entry(Sev::WARNING, "3", None).is_warning());
        assert!(!entry(Sev::HINT, "3", None).is_error());
    }

    #[test]
    fn location_names_the_line_or_the_file() {
        assert_eq!(entry(Sev::ERROR, "12", None).location(), "行 12");
        assert_eq!(entry(Sev::ERROR, "", None).location(), "");
        assert_eq!(
            entry(Sev::ERROR, "7", Some("/tmp/chapter.typ")).location(),
            "chapter.typ:7"
        );
        assert_eq!(
            entry(Sev::ERROR, "", Some("/tmp/chapter.typ")).location(),
            "chapter.typ"
        );
    }

    #[test]
    fn the_painted_row_count_is_bounded() {
        assert_eq!(rendered_row_count(0), 0);
        assert_eq!(rendered_row_count(5), 5);
        assert_eq!(rendered_row_count(MAX_RENDERED_ROWS), MAX_RENDERED_ROWS);
        assert_eq!(
            rendered_row_count(MAX_RENDERED_ROWS + 25),
            MAX_RENDERED_ROWS
        );
    }
}
