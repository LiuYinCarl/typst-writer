//! Unified title bar: the document title on the left and the window toolbar
//! on the right, painted into the transparent system title bar the way a
//! native `NSToolbar` sits in a full-height content view.

use std::path::{Path, PathBuf};

use gpui::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::badge::Badge;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, Selectable, Sizable, TitleBar, h_flex};

use crate::assets::Lucide;
use crate::controls::SMALL_TEXT;
use crate::workspace::WorkspaceView;
use crate::{
    BlockMath, ExportPdf, ToggleDiagnostics, ToggleEditorPane, TogglePreviewPane,
    TogglePreviewSide, ToggleSymbols, ToggleTree,
};

/// Height of the unified title bar.
pub const TITLE_BAR_HEIGHT: f32 = 38.0;

/// File name shown for a document that has never been saved.
pub const UNTITLED_NAME: &str = "未命名.typ";

impl WorkspaceView {
    pub(crate) fn render_title_bar(&self, cx: &Context<Self>) -> TitleBar {
        let theme = cx.theme().clone();
        let title = document_title(self.active_doc().file_path.as_deref());
        let folder = self
            .active_doc()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .map(abbreviate_home);

        TitleBar::new()
            .h(px(TITLE_BAR_HEIGHT))
            .bg(theme.title_bar)
            .border_color(theme.border)
            .child(
                h_flex()
                    .debug_selector(|| "doc-title".into())
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .pr_2()
                    .child(
                        Lucide::FileText
                            .svg()
                            .flex_none()
                            .size(px(14.0))
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(title),
                    )
                    .children(folder.map(|folder| {
                        div()
                            .min_w_0()
                            .text_size(px(SMALL_TEXT))
                            .text_color(theme.muted_foreground)
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(folder)
                    }))
                    // The unsaved-changes mark document windows carry.
                    .when(self.active_doc().dirty, |this| {
                        this.child(
                            div()
                                .id("dirty-marker")
                                .flex_none()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(theme.muted_foreground)
                                .tooltip(|window, cx| {
                                    Tooltip::new("已编辑，尚未存储").build(window, cx)
                                }),
                        )
                    })
                    // The pinned-entry mark: shown while any document is
                    // pinned as the preview compile entry. The title bar
                    // names the active document, which is not necessarily
                    // the pinned one, so the tooltip carries the pinned
                    // file's name.
                    .when_some(self.pinned_entry.clone(), |this, pinned| {
                        let label: SharedString =
                            format!("预览入口：{}", document_title(Some(&pinned))).into();
                        this.child(
                            div()
                                .id("pin-marker")
                                .flex_none()
                                .child(
                                    Lucide::Pin
                                        .svg()
                                        .flex_none()
                                        .size(px(14.0))
                                        .text_color(theme.muted_foreground),
                                )
                                .tooltip(move |window, cx| {
                                    Tooltip::new(label.clone()).build(window, cx)
                                }),
                        )
                    }),
            )
            .child(self.render_toolbar(cx))
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let preview_side = match self.settings.preview_side {
            crate::settings::PreviewSide::Right => Lucide::PanelRightOpen,
            crate::settings::PreviewSide::Left => Lucide::PanelLeftOpen,
        };
        let diagnostics = self.diagnostic_counts();
        let badge_color = if diagnostics.errors > 0 {
            theme.danger
        } else {
            theme.warning
        };
        // The pane switches' icons follow both the visibility (close marks
        // a pane that can be folded away, open one that can come back) and
        // the side that pane occupies: the preview takes the preview_side
        // side, the editor the opposite one.
        let editor_icon = match (self.settings.editor_visible, self.settings.preview_side) {
            (true, crate::settings::PreviewSide::Right) => Lucide::PanelLeftClose,
            (true, crate::settings::PreviewSide::Left) => Lucide::PanelRightClose,
            (false, crate::settings::PreviewSide::Right) => Lucide::PanelLeftOpen,
            (false, crate::settings::PreviewSide::Left) => Lucide::PanelRightOpen,
        };
        let preview_icon = match (self.settings.preview_visible, self.settings.preview_side) {
            (true, crate::settings::PreviewSide::Right) => Lucide::PanelRightClose,
            (true, crate::settings::PreviewSide::Left) => Lucide::PanelLeftClose,
            (false, crate::settings::PreviewSide::Right) => Lucide::PanelRightOpen,
            (false, crate::settings::PreviewSide::Left) => Lucide::PanelLeftOpen,
        };

        h_flex()
            .flex_none()
            .items_center()
            .gap_0p5()
            .pr_2p5()
            .child(
                Self::toolbar_button(
                    "btn-side",
                    preview_side,
                    "切换预览位置",
                    &TogglePreviewSide,
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_side(cx))),
            )
            .child(
                Self::toolbar_button(
                    "btn-symbols",
                    Lucide::Sigma,
                    "符号面板",
                    &ToggleSymbols,
                    Some(self.settings.symbols_visible),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_symbols(window, cx))),
            )
            .child(
                Self::toolbar_button(
                    "btn-editor-toggle",
                    editor_icon,
                    "显示/隐藏编辑器",
                    &ToggleEditorPane,
                    Some(self.settings.editor_visible),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_editor_pane(window, cx))),
            )
            .child(
                Self::toolbar_button(
                    "btn-preview-toggle",
                    preview_icon,
                    "显示/隐藏预览",
                    &TogglePreviewPane,
                    Some(self.settings.preview_visible),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_preview_pane(window, cx))),
            )
            .child(
                Self::toolbar_button(
                    "btn-tree",
                    Lucide::FolderTree,
                    "目录树",
                    &ToggleTree,
                    Some(self.settings.tree_visible),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_tree(window, cx))),
            )
            .child(
                Self::toolbar_button(
                    "btn-math",
                    Lucide::SquareRadical,
                    "插入独立公式",
                    &BlockMath,
                    None,
                )
                .on_click(cx.listener(|_this, _, window, cx| {
                    window.dispatch_action(Box::new(BlockMath), cx);
                })),
            )
            .child(
                Badge::new()
                    .count(diagnostics.total())
                    .max(99)
                    .color(badge_color)
                    .child(
                        Self::toolbar_button(
                            "btn-diag",
                            Lucide::TriangleAlert,
                            "诊断面板",
                            &ToggleDiagnostics,
                            Some(self.settings.diagnostics_visible),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_diagnostics(cx))),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .mx_1()
                    .w(px(1.0))
                    .h(px(16.0))
                    .bg(theme.border),
            )
            .child(
                Self::toolbar_button("btn-pdf", Lucide::FileDown, "导出 PDF…", &ExportPdf, None)
                    .on_click(cx.listener(|this, _, _, cx| this.handle_export_pdf(cx))),
            )
    }

    /// An icon-only toolbar command. The tooltip doubles as the accessible
    /// name and shows the command's menu shortcut. A toggle button reports
    /// its state through `toggled`.
    fn toolbar_button(
        id: &'static str,
        icon: Lucide,
        tooltip: &'static str,
        action: &'static dyn gpui::Action,
        toggled: Option<bool>,
    ) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .debug_selector(move || id.to_string())
            .icon(icon)
            .selected(toggled == Some(true))
            .tooltip_with_action(tooltip, action, None)
            .when_some(toggled, |button, toggled| button.toggled(toggled))
    }
}

/// Title of the document window: the file name, or [`UNTITLED_NAME`].
pub fn document_title(path: Option<&Path>) -> String {
    path.and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(UNTITLED_NAME)
        .to_string()
}

/// Show a directory the way the title bar of a document window does, with
/// the home folder collapsed to `~`.
pub fn abbreviate_home(dir: &Path) -> String {
    let home_var = if cfg!(target_os = "windows") {
        "USERPROFILE"
    } else {
        "HOME"
    };
    let home = std::env::var_os(home_var).map(PathBuf::from);
    abbreviate_home_with(dir, home.as_deref())
}

fn abbreviate_home_with(dir: &Path, home: Option<&Path>) -> String {
    let Some(home) = home else {
        return dir.display().to_string();
    };
    match dir.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        Err(_) => dir.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn document_title_falls_back_to_untitled() {
        assert_eq!(document_title(None), UNTITLED_NAME);
        assert_eq!(document_title(Some(Path::new(""))), UNTITLED_NAME);
        assert_eq!(
            document_title(Some(Path::new("/tmp/paper/main.typ"))),
            "main.typ"
        );
        assert_eq!(document_title(Some(Path::new("论文.typ"))), "论文.typ");
    }

    #[test]
    fn home_directory_is_abbreviated() {
        let home = std::env::var_os("HOME").expect("HOME is set in tests");
        let home = Path::new(&home);
        assert_eq!(abbreviate_home(&home.join("Documents")), "~/Documents");
        assert_eq!(abbreviate_home(home), "~");
        // A sibling that merely starts with the home path stays absolute.
        let lookalike = format!("{}-backup", home.display());
        let lookalike = Path::new(&lookalike);
        assert_eq!(abbreviate_home(lookalike), lookalike.display().to_string());
        assert_eq!(abbreviate_home(Path::new("/usr/bin")), "/usr/bin");
    }

    #[test]
    fn explicit_home_abbreviation_is_component_based() {
        let home = Path::new("/Users/me");
        assert_eq!(
            abbreviate_home_with(Path::new("/Users/me/Documents"), Some(home)),
            "~/Documents"
        );
        assert_eq!(abbreviate_home_with(home, Some(home)), "~");
        assert_eq!(
            abbreviate_home_with(Path::new("/Users/me-backup"), Some(home)),
            "/Users/me-backup"
        );
    }
}
