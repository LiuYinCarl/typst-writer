//! Unified title bar: the document title on the left and the window toolbar
//! on the right, painted into the transparent system title bar the way a
//! native `NSToolbar` sits in a full-height content view.
//!
//! The window's drag area covers only the document-title stretch, never the
//! toolbar. On Windows the drag area is handed to the platform as a caption
//! hit-test region (`WindowControlArea::Drag`); anything nested inside it is
//! treated as window chrome and the system starts moving the window instead
//! of delivering the click to the control. Keeping the toolbar and the
//! caption buttons as siblings of the drag area is what keeps them clickable
//! there while the empty title stretch still drags the window on every
//! platform.

use std::path::{Path, PathBuf};

use gpui::{
    Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    WindowControlArea, div, prelude::FluentBuilder as _, px,
};
use gpui_component::badge::Badge;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme, InteractiveElementExt as _, Selectable, Sizable, h_flex};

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

/// Width of one caption button on platforms where the app paints the
/// minimise / maximise / close controls itself (Windows and Linux).
const WINDOW_CONTROL_WIDTH: f32 = 34.0;

/// Platform window action of one caption button.
#[derive(Clone, Copy)]
enum WindowControlKind {
    Minimize,
    Maximize,
    Close,
}

impl WorkspaceView {
    pub(crate) fn render_title_bar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title = document_title(self.active_doc().file_path.as_deref());
        let folder = self
            .active_doc()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .map(abbreviate_home);
        let is_macos = cfg!(target_os = "macos");

        h_flex()
            .id("title-bar")
            .debug_selector(|| "title-bar".into())
            .flex_none()
            .items_center()
            .w_full()
            .h(px(TITLE_BAR_HEIGHT))
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.border)
            .text_color(theme.foreground)
            // Leave room for the macOS traffic lights; elsewhere the title
            // starts at the window's normal inset.
            .when(is_macos, |this| this.pl(px(80.0)))
            .when(!is_macos, |this| this.pl(px(12.0)))
            .child(
                h_flex()
                    .id("title-bar-drag")
                    .debug_selector(|| "title-bar-drag".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap_2()
                    .pr_2()
                    // The only platform hit-test drag area. On Windows this
                    // becomes HTCAPTION; on macOS the app moves the window
                    // itself because `app_owns_titlebar_drag` opts out of
                    // AppKit's titlebar drag.
                    .window_control_area(WindowControlArea::Drag)
                    .on_double_click(cx.listener(|_, _, window, _| {
                        if cfg!(target_os = "macos") {
                            window.titlebar_double_click();
                        } else if cfg!(target_os = "linux") {
                            window.zoom_window();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.titlebar_drag_ready = !window.default_prevented();
                            gpui_component::GlobalState::suppress_text_selection(cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.titlebar_drag_ready = false),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.titlebar_drag_ready = false),
                    )
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                        if event.pressed_button != Some(MouseButton::Left) {
                            this.titlebar_drag_ready = false;
                            return;
                        }
                        if this.titlebar_drag_ready {
                            this.titlebar_drag_ready = false;
                            gpui_base::TextSelection::end(window, cx);
                            cx.stop_active_drag(window);
                            window.start_window_move();
                        }
                    }))
                    .child(
                        h_flex()
                            .debug_selector(|| "doc-title".into())
                            .min_w_0()
                            .items_center()
                            .gap_2()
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
                    ),
            )
            .child(self.render_toolbar(cx))
            .when(!is_macos, |this| {
                this.child(self.render_window_controls(window, cx))
            })
    }

    /// The caption buttons on Windows and Linux. On Windows the buttons are
    /// OS hit-test areas (`WindowControlArea::Min/Max/Close`): the system
    /// draws no frame but delivers the non-client press and release for
    /// those areas back to the window, which minimises, zooms or closes it.
    /// Elsewhere they are ordinary buttons only because no system path
    /// exists for them. macOS leaves these to the native traffic lights.
    fn render_window_controls(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let maximized = window.is_maximized();
        h_flex()
            .id("window-controls")
            .debug_selector(|| "window-controls".into())
            .flex_none()
            .items_center()
            .h_full()
            .child(window_control_button(
                "titlebar-minimize",
                Lucide::WindowMinimize,
                "最小化",
                WindowControlArea::Min,
                WindowControlKind::Minimize,
                false,
                &theme,
            ))
            .child(window_control_button(
                "titlebar-maximize",
                if maximized {
                    Lucide::WindowRestore
                } else {
                    Lucide::WindowMaximize
                },
                if maximized { "还原" } else { "最大化" },
                WindowControlArea::Max,
                WindowControlKind::Maximize,
                false,
                &theme,
            ))
            .child(window_control_button(
                "titlebar-close",
                Lucide::WindowClose,
                "关闭",
                WindowControlArea::Close,
                WindowControlKind::Close,
                true,
                &theme,
            ))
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
            .id("title-toolbar")
            .debug_selector(|| "title-toolbar".into())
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

/// One caption button. `close` picks the danger palette the way the system
/// close button does; the other buttons use the secondary hover palette.
fn window_control_button(
    id: &'static str,
    icon: Lucide,
    label: &'static str,
    area: WindowControlArea,
    kind: WindowControlKind,
    close: bool,
    theme: &gpui_component::theme::Theme,
) -> impl IntoElement {
    let hover_bg = if close {
        theme.danger
    } else {
        theme.secondary_hover
    };
    let hover_fg = if close {
        theme.danger_foreground
    } else {
        theme.secondary_foreground
    };
    let active_bg = if close {
        theme.danger_active
    } else {
        theme.secondary_active
    };
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(WINDOW_CONTROL_WIDTH))
        .h_full()
        // Only Windows consumes this hit-test area; on Linux the clicks are
        // ordinary button events.
        .when(cfg!(target_os = "windows"), |this| {
            this.window_control_area(area)
        })
        .hover(move |style| style.bg(hover_bg).text_color(hover_fg))
        .active(move |style| style.bg(active_bg).text_color(hover_fg))
        .when(!cfg!(target_os = "windows"), |this| {
            this.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                match kind {
                    WindowControlKind::Minimize => window.minimize_window(),
                    WindowControlKind::Maximize => window.zoom_window(),
                    WindowControlKind::Close => window.remove_window(),
                }
            })
        })
        .child(icon.svg().flex_none().size(px(14.0)))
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
        let home_var = if cfg!(target_os = "windows") {
            "USERPROFILE"
        } else {
            "HOME"
        };
        let home = std::env::var_os(home_var).expect("the home variable is set in tests");
        let home = Path::new(&home);
        let abbreviated = format!("~{}Documents", std::path::MAIN_SEPARATOR);
        assert_eq!(abbreviate_home(&home.join("Documents")), abbreviated);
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
        let documents = format!("~{}Documents", std::path::MAIN_SEPARATOR);
        assert_eq!(
            abbreviate_home_with(Path::new("/Users/me/Documents"), Some(home)),
            documents
        );
        assert_eq!(abbreviate_home_with(home, Some(home)), "~");
        assert_eq!(
            abbreviate_home_with(Path::new("/Users/me-backup"), Some(home)),
            "/Users/me-backup"
        );
    }
}
