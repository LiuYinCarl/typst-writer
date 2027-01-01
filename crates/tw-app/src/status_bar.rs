//! Window status bar: compile state, language server state and document
//! statistics along the bottom edge, each introduced by a state dot.

use gpui::{
    Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme, Sizable, Theme, h_flex};

use crate::controls::{SMALL_TEXT, STATUS_BAR_HEIGHT, status_dot};
use crate::workspace::{CompileStatus, DocumentKind, NoticeKind, WorkspaceView};

impl WorkspaceView {
    pub(crate) fn render_status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        // Compile state reports the preview entry: with a pin it describes
        // the pinned document, not necessarily the tab on screen.
        let entry_status = self.entry_status();
        // A Markdown entry never reaches the compiler: its chip reports the
        // format instead of a compile state that would be fiction (the Ok
        // variant only carries the generation for the version queries).
        let is_markdown = self.entry_kind() == DocumentKind::Markdown;
        let (compile_text, compile_detail) = if is_markdown {
            ("Markdown", None)
        } else {
            status_text(entry_status)
        };
        let compile_color = if is_markdown {
            theme.muted_foreground
        } else {
            status_color(entry_status, &theme)
        };
        let compile_failed = !is_markdown && matches!(entry_status, CompileStatus::Failed(_));
        // Three states the user can tell apart: starting up (with the retry
        // count once reconnects are involved), connected, and out for good
        // with the reason. Readiness for requests is `LspLink::is_ready`;
        // this reports where the server is on that way.
        let (lsp_color, lsp_text) = match self.lsp_link.status() {
            crate::providers::LspStatus::Ready => (theme.success, "tinymist 已连接".to_string()),
            crate::providers::LspStatus::Connecting { attempt } => (
                theme.muted_foreground,
                if *attempt <= 1 {
                    "tinymist 连接中".to_string()
                } else {
                    format!("tinymist 连接中（第 {attempt} 次尝试）")
                },
            ),
            crate::providers::LspStatus::Unavailable { reason } => {
                (theme.danger, format!("tinymist 不可用：{reason}"))
            }
        };
        // A paused preview keeps the last rendered pages on screen; the note
        // tells the two states apart at a glance.
        let preview_paused = !self.settings.live_preview;
        let auto_saved_note = self
            .auto_saved_note_until
            .is_some_and(|until| cx.background_executor().now() < until);
        let command_notice = self
            .command_notice
            .as_ref()
            .filter(|notice| notice.until > cx.background_executor().now())
            .map(|notice| (notice.kind, notice.message.clone()));
        // The external-change note acts on the focused group's document: its
        // reload and keep buttons must never be ambiguous about which file
        // they touch, so a document shown in the other group's tab only
        // carries its note there.
        let focused_doc = self.focus_doc();
        let external_changed = focused_doc.external_changed && focused_doc.file_path.is_some();
        let external_dirty = focused_doc.dirty;

        h_flex()
            .flex_none()
            .debug_selector(|| "status-bar".into())
            .items_center()
            .h(px(STATUS_BAR_HEIGHT))
            .px_3()
            .gap_4()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(SMALL_TEXT))
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .id("compile-status")
                    .debug_selector(|| "compile-status".into())
                    .items_center()
                    .gap_1p5()
                    .child(match (is_markdown, entry_status) {
                        (true, _) => status_dot(compile_color, 7.0),
                        (false, CompileStatus::Compiling) => Spinner::new()
                            .xsmall()
                            .color(compile_color)
                            .into_any_element(),
                        (false, _) => status_dot(compile_color, 7.0),
                    })
                    .child(
                        div()
                            .text_color(theme.foreground)
                            .when(compile_failed, |this| this.text_color(theme.danger))
                            .child(compile_text),
                    )
                    .when_some(compile_detail, |this, detail| {
                        this.child(div().max_w(px(420.)).truncate().child(detail))
                    }),
            )
            .child(
                h_flex()
                    .id("lsp-status")
                    .debug_selector(|| "lsp-status".into())
                    .items_center()
                    .gap_1p5()
                    .child(status_dot(lsp_color, 7.0))
                    .child(lsp_text),
            )
            .when_some(command_notice, |bar, (kind, message)| {
                let error = kind == NoticeKind::Error;
                bar.child(
                    h_flex()
                        .id("command-notice")
                        .debug_selector(|| "command-notice".into())
                        .items_center()
                        .gap_1p5()
                        .child(status_dot(
                            if error { theme.danger } else { theme.success },
                            7.0,
                        ))
                        .child(
                            div()
                                .max_w(px(420.0))
                                .truncate()
                                .text_color(if error {
                                    theme.danger
                                } else {
                                    theme.foreground
                                })
                                .child(message),
                        ),
                )
            })
            .when(external_changed, |bar| {
                bar.child(
                    h_flex()
                        .id("external-change")
                        .debug_selector(|| "external-change".into())
                        .items_center()
                        .gap_1p5()
                        .child(status_dot(theme.warning, 7.0))
                        .child(div().child("文件已在磁盘上修改"))
                        .child(
                            Button::new("external-reload")
                                .debug_selector(|| "external-reload".into())
                                .ghost()
                                .xsmall()
                                .text_size(px(SMALL_TEXT))
                                .label("重新加载")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.handle_external_reload_click(window, cx)
                                })),
                        )
                        .when(external_dirty, |row| {
                            row.child(
                                Button::new("external-keep")
                                    .debug_selector(|| "external-keep".into())
                                    .ghost()
                                    .xsmall()
                                    .text_size(px(SMALL_TEXT))
                                    .label("保留我的版本")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.keep_active_document_version(window, cx)
                                    })),
                            )
                        }),
                )
            })
            .when(preview_paused, |bar| {
                bar.child(
                    h_flex()
                        .id("preview-paused")
                        .debug_selector(|| "preview-paused".into())
                        .items_center()
                        .gap_1p5()
                        .child(status_dot(theme.warning, 7.0))
                        .child("实时预览已关闭"),
                )
            })
            .when(auto_saved_note, |bar| {
                bar.child(
                    h_flex()
                        .id("auto-saved-note")
                        .debug_selector(|| "auto-saved-note".into())
                        .items_center()
                        .gap_1p5()
                        .child(status_dot(theme.success, 7.0))
                        .child("已自动保存"),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .id("doc-stats")
                    .debug_selector(|| "doc-stats".into())
                    .child(SharedString::from(format!(
                        "{} 字 · {} 词 · {} 行",
                        focused_doc.stats.chars, focused_doc.stats.words, focused_doc.stats.lines
                    ))),
            )
    }
}

/// Compile status as the status bar reports it: a short state label and an
/// optional detail (the elapsed time, or what went wrong).
pub fn status_text(status: &CompileStatus) -> (&'static str, Option<String>) {
    match status {
        CompileStatus::Compiling => ("正在编译", None),
        CompileStatus::Ok(ms) => ("已编译", Some(format!("{ms} ms"))),
        CompileStatus::Failed(error) => ("编译失败", Some(error.clone())),
    }
}

/// Color of the state dot that goes with `status`.
pub fn status_color(status: &CompileStatus, theme: &Theme) -> Hsla {
    match status {
        CompileStatus::Compiling => theme.muted_foreground,
        CompileStatus::Ok(_) => theme.success,
        CompileStatus::Failed(_) => theme.danger,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_pairs_a_label_with_its_detail() {
        assert_eq!(status_text(&CompileStatus::Compiling), ("正在编译", None));
        assert_eq!(
            status_text(&CompileStatus::Ok(98)),
            ("已编译", Some("98 ms".to_string()))
        );
        assert_eq!(
            status_text(&CompileStatus::Failed("2 个错误".to_string())),
            ("编译失败", Some("2 个错误".to_string()))
        );
    }

    #[test]
    fn status_color_separates_the_three_states() {
        let theme = Theme::default();
        let colors = [
            status_color(&CompileStatus::Compiling, &theme),
            status_color(&CompileStatus::Ok(1), &theme),
            status_color(&CompileStatus::Failed(String::new()), &theme),
        ];
        assert_eq!(
            colors,
            [theme.muted_foreground, theme.success, theme.danger]
        );
    }
}
