//! typst-writer application library: exposes the UI modules and app setup
//! so integration tests (and the binary) share one implementation.

pub mod agent;
pub mod assets;
pub mod bridge;
pub mod color_palette;
pub mod controls;
pub mod diagnostics_panel;
pub mod export;
pub mod font_picker;
pub mod goto_dialog;
pub mod link_dialog;
pub mod logger;
pub mod preview;
pub mod providers;
pub mod ribbon;
pub mod semantic_tokens;
pub mod settings;
pub mod status_bar;
pub mod symbols_panel;
pub mod table_dialog;
pub mod template_dialog;
pub mod templates;
pub mod theme;
pub mod title_bar;
pub mod tree_panel;
pub mod workspace;

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Bounds, KeyBinding, Menu, MenuItem, Pixels, TitlebarOptions,
    WindowBounds, WindowOptions, actions, point, px, size,
};
use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_component::input::set_language_config;
use gpui_platform::application;

use crate::settings::{Settings, ThemeModeSetting};
pub use workspace::WorkspaceView;

/// Smallest window that keeps both panes usable.
const MIN_WINDOW_SIZE: gpui::Size<Pixels> = size::<Pixels>(px(760.0), px(520.0));

actions!(
    typst_writer,
    [
        // App and file menu.
        Quit,
        New,
        Open,
        Close,
        Save,
        SaveAs,
        RevealInFinder,
        ClearRecentFiles,
        ExportPdf,
        // Real: silent write-back of the open document after a short idle
        // (see workspace.rs).
        ToggleAutoSave,
        // Real: fix the preview compile entry to a document (see workspace.rs).
        PinPreviewEntry,
        UnpinPreviewEntry,
        // Real: start a document from the template gallery (see
        // workspace/dialogs.rs).
        NewFromTemplate,
        // Real: export formats besides PDF (see workspace/export.rs).
        ExportPng,
        // View and preview commands.
        TogglePreviewSide,
        // Real: independent visibility of the editor and preview panes, with
        // the「至少一个面板可见」invariant (see
        // workspace/pane_visibility.rs).
        ToggleEditorPane,
        TogglePreviewPane,
        // Real: split the editor into two groups over one document pool
        // (see workspace.rs).
        ToggleSplit,
        // Real: shape the split's two groups as side-by-side or stacked
        // (see workspace.rs).
        SplitHorizontal,
        SplitVertical,
        ToggleSymbols,
        ToggleTree,
        // Real: fix the directory tree root to a chosen folder (see
        // tree_panel.rs).
        PinTreeRoot,
        UnpinTreeRoot,
        ToggleDiagnostics,
        RefreshPreview,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        // View toggles backed by settings (see workspace.rs).
        ToggleLivePreview,
        // Real: preview follows the cursor across pages (see workspace.rs).
        ToggleScrollSync,
        ToggleLineNumbers,
        ToggleSoftWrap,
        // Real: appearance in the bundled warm pair (see theme.rs).
        SetThemeSystem,
        SetThemeLight,
        SetThemeDark,
        // Real: the editor's built-in search overlay, in its find and its
        // replace shape (see workspace.rs).
        Find,
        Replace,
        // Real: character formatting as tw-markup edit plans (see
        // workspace.rs and workspace/actions_assembly.rs).
        ToggleBold,
        ToggleItalic,
        ToggleUnderline,
        ToggleStrike,
        ToggleHighlight,
        ClearFormatting,
        // Real: paragraph structure, by the same edit-plan channel.
        Heading1,
        Heading2,
        Heading3,
        // Real: shift heading levels (see workspace.rs).
        HeadingPromote,
        HeadingDemote,
        BulletList,
        OrderedList,
        Blockquote,
        CodeBlock,
        AlignCenter,
        AlignLeft,
        AlignRight,
        // Real: the text color palette (see workspace/dialogs.rs and
        // color_palette.rs).
        TextColor,
        // Real: the font family picker over the engine's available fonts
        // (see workspace/dialogs.rs and font_picker.rs).
        FontFamily,
        // Real: insert commands; the table and link ones open dialogs first
        // (see workspace/dialogs.rs).
        InlineMath,
        BlockMath,
        InsertTable,
        InsertImage,
        InsertLink,
        InsertOutline,
        InsertHorizontalRule,
        // Real: navigation (see workspace.rs).
        GotoLine,
        GotoOutline,
        // Real: cursor history (see workspace.rs).
        CursorBack,
        CursorForward,
        // Help menu.
        OpenTypstDocs,
        About,
        // Real: Tab confirms an open completion menu (see workspace.rs).
        AcceptCompletion,
    ]
);

/// Opens one document from the「打开最近」submenu. Parameterized action
/// because gpui menu items carry actions only -- there is no handler
/// closure variant to attach per-item data to -- so each recent file gets
/// its own action instance dispatched through the regular action pipeline.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = typst_writer, no_json)]
pub struct OpenRecent {
    /// Absolute path of the document to open.
    pub path: PathBuf,
}

/// Register the tree-sitter grammars and their queries so the editor
/// highlights both kinds of source: `.typ` (Typst) and `.md` (Markdown).
///
/// The Markdown queries are vendored from gpui-component
/// (Apache-2.0, which itself takes them from nvim-treesitter) because the
/// crate keeps them behind `include_str!` and exports no constants. The
/// injection query routes fenced code blocks to the language named in
/// their info string, so a ```typst fence is highlighted by the Typst
/// grammar registered here; the `html` / `yaml` / `toml` injections the
/// upstream query also names simply stay plain, their grammars being
/// absent from this build.
pub fn register_editor_languages(cx: &mut App) {
    let typst = LanguageConfig::new(
        "typst",
        tree_sitter_typst::LANGUAGE.into(),
        vec![],
        tree_sitter_typst::HIGHLIGHTS_QUERY,
        tree_sitter_typst::INJECTIONS_QUERY,
        tree_sitter_typst::LOCALS_QUERY,
    );
    LanguageRegistry::singleton().register("typst", &typst);
    set_language_config("typst", Default::default(), cx);

    let markdown = LanguageConfig::new(
        "markdown",
        tree_sitter_md::LANGUAGE.into(),
        vec!["markdown_inline".into()],
        include_str!("../assets/queries/markdown/highlights.scm"),
        include_str!("../assets/queries/markdown/injections.scm"),
        "",
    );
    LanguageRegistry::singleton().register("markdown", &markdown);
    let markdown_inline = LanguageConfig::new(
        "markdown_inline",
        tree_sitter_md::INLINE_LANGUAGE.into(),
        vec![],
        include_str!("../assets/queries/markdown_inline/highlights.scm"),
        "",
        "",
    );
    LanguageRegistry::singleton().register("markdown_inline", &markdown_inline);
    set_language_config("markdown", Default::default(), cx);
}

/// Build the binding table from `"keystroke" => Action` pairs.
/// Build the binding table from bare `keystroke => Action` pairs. The
/// platform modifier prefix (`cmd` on macOS, `ctrl` elsewhere) is
/// concatenated at compile time, so the table is written once and cannot
/// drift between platforms.
macro_rules! bindings {
    ($($keys:literal => $action:expr),* $(,)?) => {
        vec![$({
            #[cfg(target_os = "macos")]
            let keystroke = concat!("cmd-", $keys);
            #[cfg(not(target_os = "macos"))]
            let keystroke = concat!("ctrl-", $keys);
            KeyBinding::new(keystroke, $action, None)
        }),*]
    };
}

/// Application-wide key bindings. They are global rather than scoped to the
/// workspace because they are window commands: each one must work whether
/// the editor, a toolbar control or nothing at all has focus.
pub fn key_bindings() -> Vec<KeyBinding> {
    // Note on precedence: the gpui keymap ranks a binding by the deepest
    // context it matches, and among equal depths the binding registered
    // later wins. An unscoped binding is treated as matching at the deepest
    // active context, so it does not outrank editor-scoped bindings; because
    // these entries are registered after the framework's built-in editor
    // bindings, an unscoped app binding can still shadow an editor key. The
    // editing commands below therefore reuse the very action types the
    // editor binds (gpui-base input), so shadowing them changes nothing;
    // keys the editor binds to other actions (cmd-f search, ctrl-k
    // kill-to-line-end) are scoped to "Workspace" and added at the end, so
    // the editor's deeper context wins while an input has focus.
    let mut keys = bindings!(
        "n" => New,
        "shift-n" => NewFromTemplate,
        "o" => Open,
        "shift-o" => PinTreeRoot,
        "w" => Close,
        "s" => Save,
        "shift-s" => SaveAs,
        "shift-e" => ExportPdf,
        "shift-r" => TogglePreviewSide,
        "\\" => ToggleSplit,
        "shift-y" => ToggleSymbols,
        "shift-t" => ToggleTree,
        "shift-m" => ToggleDiagnostics,
        "alt-r" => RefreshPreview,
        // `+` is `shift-=`, so zoom-in answers to either spelling.
        "=" => ZoomIn,
        "shift-=" => ZoomIn,
        "-" => ZoomOut,
        "0" => ZoomReset,
        "alt-f" => Replace,
        "b" => ToggleBold,
        "i" => ToggleItalic,
        "u" => ToggleUnderline,
        "alt-1" => Heading1,
        "alt-2" => Heading2,
        "alt-3" => Heading3,
        "l" => GotoLine,
        "[" => CursorBack,
        "]" => CursorForward,
        "z" => gpui_base::input::Undo,
        "shift-z" => gpui_base::input::Redo,
        "x" => gpui_base::input::Cut,
        "c" => gpui_base::input::Copy,
        "v" => gpui_base::input::Paste,
        "a" => gpui_base::input::SelectAll,
    );
    // Scoped to the workspace so the editor's own context bindings keep
    // winning while an input has focus; the workspace context sits on the
    // workspace root element.
    let find_keystroke = if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-f"
    };
    let link_keystroke = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    };
    keys.push(KeyBinding::new(find_keystroke, Find, Some("Workspace")));
    keys.push(KeyBinding::new(
        link_keystroke,
        InsertLink,
        Some("Workspace"),
    ));
    // Completion keys scope to the editor-mode context so they never
    // shadow Tab or Ctrl+Space in other text fields (search, dialogs).
    // Tab confirms an open completion menu; with the menu closed the
    // action re-dispatches the editor's own inline indent, preserving its
    // behavior. Ctrl+Space summons the menu by hand (the editor registers
    // the ShowCompletions handler).
    keys.push(KeyBinding::new(
        "tab",
        AcceptCompletion,
        Some("Input && mode == editor"),
    ));
    keys.push(KeyBinding::new(
        "ctrl-space",
        gpui_component::input::ShowCompletions,
        Some("Input && mode == editor"),
    ));
    keys
}

/// The per-tab view switches the menu checkmarks report. They follow the
/// active document; the persisted settings only seed newly opened tabs,
/// so a tab can be switched off while the default stays on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewSwitches {
    pub line_numbers: bool,
    pub soft_wrap: bool,
}

impl Default for ViewSwitches {
    fn default() -> Self {
        Self {
            line_numbers: true,
            soft_wrap: true,
        }
    }
}

impl From<&Settings> for ViewSwitches {
    fn from(settings: &Settings) -> Self {
        Self {
            line_numbers: settings.line_numbers,
            soft_wrap: settings.soft_wrap,
        }
    }
}

/// The complete top-level menu bar. The「打开最近」submenu is built from
/// `settings.recent_files` (empty before the workspace loads its settings)
/// and the checkable items report the current switch states: the view
/// switches come from `view` (the focused tab), `split_open` and
/// `split_vertical` report the split view, the rest from `settings`.
pub fn app_menus(
    settings: &Settings,
    view: ViewSwitches,
    split_open: bool,
    split_vertical: bool,
) -> Vec<Menu> {
    let reveal_label = reveal_menu_label();
    vec![
        Menu {
            name: "typst-writer".into(),
            disabled: false,
            items: vec![
                // The standard English title lets the system localize it.
                MenuItem::action("Quit", Quit),
            ],
        },
        Menu {
            name: "文件".into(),
            disabled: false,
            items: {
                let items = vec![
                    MenuItem::action("新建", New),
                    MenuItem::action("新建自模板…", NewFromTemplate),
                    MenuItem::action("打开…", Open),
                    MenuItem::action("打开目录…", PinTreeRoot),
                    MenuItem::action("关闭目录", UnpinTreeRoot),
                    MenuItem::submenu(recent_files_menu(&settings.recent_files)),
                    MenuItem::action("关闭标签", Close),
                    MenuItem::separator(),
                    MenuItem::action("存储", Save),
                    MenuItem::action("存储为…", SaveAs),
                    MenuItem::action("自动保存", ToggleAutoSave).checked(settings.auto_save),
                    MenuItem::action(reveal_label, RevealInFinder),
                    MenuItem::separator(),
                    MenuItem::action("设为预览入口", PinPreviewEntry),
                    MenuItem::action("取消固定预览入口", UnpinPreviewEntry),
                    MenuItem::separator(),
                    MenuItem::action("导出 PDF…", ExportPdf),
                    MenuItem::action("导出 PNG…", ExportPng),
                ];
                items
            },
        },
        Menu {
            name: "编辑".into(),
            disabled: false,
            // Undo/redo/clipboard/select reuse the editor's own action
            // types, so menu and keystrokes stay on one channel. They
            // require the editor to hold focus; otherwise they are no-ops.
            items: vec![
                MenuItem::action("撤销", gpui_base::input::Undo),
                MenuItem::action("重做", gpui_base::input::Redo),
                MenuItem::separator(),
                MenuItem::action("剪切", gpui_base::input::Cut),
                MenuItem::action("拷贝", gpui_base::input::Copy),
                MenuItem::action("粘贴", gpui_base::input::Paste),
                MenuItem::separator(),
                MenuItem::action("全选", gpui_base::input::SelectAll),
                MenuItem::separator(),
                MenuItem::action("查找…", Find),
                MenuItem::action("替换…", Replace),
                MenuItem::separator(),
                // Completion: Tab confirms while the menu is open (and
                // indents as before when it is not), Ctrl+Space summons it.
                MenuItem::action("确认补全", AcceptCompletion),
                MenuItem::action("唤起补全", gpui_component::input::ShowCompletions),
            ],
        },
        Menu {
            name: "格式".into(),
            disabled: false,
            items: vec![
                MenuItem::submenu(Menu {
                    name: "字符样式".into(),
                    disabled: false,
                    items: vec![
                        MenuItem::action("粗体", ToggleBold),
                        MenuItem::action("斜体", ToggleItalic),
                        MenuItem::action("下划线", ToggleUnderline),
                        MenuItem::action("删除线", ToggleStrike),
                        MenuItem::action("高亮", ToggleHighlight),
                        MenuItem::separator(),
                        MenuItem::action("清除格式", ClearFormatting),
                    ],
                }),
                MenuItem::submenu(Menu {
                    name: "段落结构".into(),
                    disabled: false,
                    items: vec![
                        MenuItem::action("标题 1", Heading1),
                        MenuItem::action("标题 2", Heading2),
                        MenuItem::action("标题 3", Heading3),
                        // No default shortcuts: alt-shift arrow chords carry
                        // system-wide semantics on macOS.
                        MenuItem::action("提升标题", HeadingPromote),
                        MenuItem::action("降级标题", HeadingDemote),
                        MenuItem::separator(),
                        MenuItem::action("无序列表", BulletList),
                        MenuItem::action("有序列表", OrderedList),
                        MenuItem::action("引用块", Blockquote),
                        MenuItem::action("代码块", CodeBlock),
                        MenuItem::separator(),
                        MenuItem::action("居中", AlignCenter),
                        MenuItem::action("左对齐", AlignLeft),
                        MenuItem::action("右对齐", AlignRight),
                    ],
                }),
                MenuItem::action("字体…", FontFamily),
                MenuItem::action("文字颜色…", TextColor),
            ],
        },
        Menu {
            name: "插入".into(),
            disabled: false,
            items: vec![
                MenuItem::action("行内公式", InlineMath),
                MenuItem::action("独立公式", BlockMath),
                MenuItem::separator(),
                MenuItem::action("表格…", InsertTable),
                MenuItem::action("图片…", InsertImage),
                MenuItem::action("链接…", InsertLink),
                MenuItem::separator(),
                MenuItem::action("大纲", InsertOutline),
                MenuItem::action("分隔线", InsertHorizontalRule),
            ],
        },
        Menu {
            name: "视图".into(),
            disabled: false,
            items: vec![
                MenuItem::action("切换预览位置", TogglePreviewSide),
                MenuItem::action("显示编辑器", ToggleEditorPane).checked(settings.editor_visible),
                MenuItem::action("显示预览", TogglePreviewPane).checked(settings.preview_visible),
                MenuItem::action("分屏", ToggleSplit).checked(split_open),
                MenuItem::submenu(Menu {
                    name: "分屏方向".into(),
                    disabled: false,
                    items: vec![
                        MenuItem::action("水平", SplitHorizontal).checked(!split_vertical),
                        MenuItem::action("垂直", SplitVertical).checked(split_vertical),
                    ],
                }),
                MenuItem::separator(),
                MenuItem::action("符号面板", ToggleSymbols).checked(settings.symbols_visible),
                MenuItem::action("目录树", ToggleTree).checked(settings.tree_visible),
                MenuItem::action("诊断面板", ToggleDiagnostics)
                    .checked(settings.diagnostics_visible),
                MenuItem::action("重新编译", RefreshPreview),
                MenuItem::separator(),
                MenuItem::submenu(Menu {
                    name: "外观".into(),
                    disabled: false,
                    items: vec![
                        MenuItem::action("跟随系统", SetThemeSystem)
                            .checked(settings.theme_mode == ThemeModeSetting::System),
                        MenuItem::action("浅色", SetThemeLight)
                            .checked(settings.theme_mode == ThemeModeSetting::Light),
                        MenuItem::action("深色", SetThemeDark)
                            .checked(settings.theme_mode == ThemeModeSetting::Dark),
                    ],
                }),
                MenuItem::separator(),
                MenuItem::action("实时预览", ToggleLivePreview).checked(settings.live_preview),
                MenuItem::action("滚动联动", ToggleScrollSync).checked(settings.scroll_sync),
                MenuItem::action("行号", ToggleLineNumbers).checked(view.line_numbers),
                MenuItem::action("软换行", ToggleSoftWrap).checked(view.soft_wrap),
                MenuItem::separator(),
                MenuItem::action("放大", ZoomIn),
                MenuItem::action("缩小", ZoomOut),
                MenuItem::action("实际大小", ZoomReset),
            ],
        },
        Menu {
            name: "前往".into(),
            disabled: false,
            items: vec![
                MenuItem::action("跳转到行…", GotoLine),
                MenuItem::action("大纲…", GotoOutline),
                MenuItem::separator(),
                MenuItem::action("后退", CursorBack),
                MenuItem::action("前进", CursorForward),
            ],
        },
        Menu {
            name: "帮助".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Typst 文档", OpenTypstDocs),
                MenuItem::separator(),
                MenuItem::action("关于 typst-writer", About),
            ],
        },
    ]
}

/// Menu label for the reveal command. The file manager's name follows the
/// platform, unlike the rest of the Chinese labels.
pub fn reveal_menu_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "在 Finder 中显示"
    } else if cfg!(target_os = "windows") {
        "在资源管理器中显示"
    } else {
        "在文件管理器中显示"
    }
}

/// The「打开最近」submenu: one item per recent document plus the trailing
/// clear entry. The submenu stays visible with an empty list -- the clear
/// entry is disabled then, the way platform Open Recent menus behave.
fn recent_files_menu(recent: &[PathBuf]) -> Menu {
    let current_dir = std::env::current_dir().ok();
    let mut items: Vec<MenuItem> = recent
        .iter()
        .map(|path| {
            MenuItem::action(
                recent_item_label(path, current_dir.as_deref()),
                OpenRecent { path: path.clone() },
            )
        })
        .collect();
    if !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::action("清除最近列表", ClearRecentFiles).disabled(recent.is_empty()));
    Menu {
        name: "打开最近".into(),
        disabled: false,
        items,
    }
}

/// Menu label for one recent file: the file name, suffixed with the
/// abbreviated parent directory unless the document sits in the current
/// directory (or it cannot be determined, in which case the suffix
/// disambiguates).
pub fn recent_item_label(path: &Path, current_dir: Option<&Path>) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match path.parent() {
        Some(parent) if Some(parent) != current_dir => {
            format!("{name} — {}", title_bar::abbreviate_home(parent))
        }
        _ => name,
    }
}

/// Options for the main window: the system title bar is hidden and the
/// workspace paints its own, with the toolbar in it, the way a window with a
/// full-size content view and a unified toolbar does.
pub fn window_options() -> WindowOptions {
    let titlebar = TitlebarOptions {
        title: None,
        appears_transparent: true,
        // Centers the traffic lights on the 38pt bar's controls.
        traffic_light_position: Some(point(px(12.0), px(13.0))),
    };
    WindowOptions {
        window_min_size: Some(MIN_WINDOW_SIZE),
        titlebar: Some(titlebar),
        // The title bar moves the window itself; see `TitleBar::window_options`.
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}

/// Boot the application: assets, theme, language, menus and the main window.
pub fn run(on_started: impl FnOnce(&mut App) + 'static) {
    application()
        .with_assets(assets::Assets)
        .run(|cx: &mut App| {
            gpui_component::init(cx);
            // The bundled warm pair is the theme in both modes. `TW_THEME`
            // overrides the starting appearance for screenshots and theme
            // debugging; without it the appearance the user picked in the
            // view menu wins (the workspace persists it into settings).
            let saved = settings::settings_path()
                .map(|path| settings::load(&path).theme_mode)
                .unwrap_or_default();
            let env_theme = std::env::var("TW_THEME").ok();
            theme::init(env_theme.as_deref(), saved, cx);
            register_editor_languages(cx);

            cx.bind_keys(key_bindings());
            // The workspace rebuilds this from the persisted settings (recent
            // list and switch states) and the active tab once its window is
            // up; these defaults only cover the moments before that.
            let defaults = Settings::default();
            cx.set_menus(app_menus(
                &defaults,
                ViewSwitches::from(&defaults),
                false,
                defaults.split_vertical,
            ));
            cx.on_action(|_: &Quit, cx| cx.quit());
            on_started(cx);

            // `typst-writer [file.typ]`: open the given document on start.
            let initial_file = std::env::args().nth(1).map(std::path::PathBuf::from);

            let bounds = Bounds::centered(None, size(px(1280.0), px(860.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..window_options()
            };
            let workspace_slot = std::sync::Arc::new(std::sync::Mutex::new(None));
            let slot = std::sync::Arc::clone(&workspace_slot);
            let window_task = cx.open_window(options, move |window, cx| {
                let workspace =
                    cx.new(|cx| workspace::WorkspaceView::new(window, cx, initial_file.clone()));
                workspace.update(cx, |view, cx| view.focus_editor(window, cx));
                // The agent server needs the workspace entity; the window's
                // root is the component `Root` wrapper, so hand the entity
                // out through the slot as the window builds.
                *slot.lock().expect("agent workspace slot") = Some(workspace.clone());
                cx.new(|cx| gpui_component::Root::new(workspace.clone(), window, cx))
            });
            cx.spawn(async move |cx| {
                // The task ends with the window handle; agent server setup
                // rides on it so the endpoint only exists once the window
                // does. A failed window build logs here instead of the
                // detached-log path this spawn replaces.
                let window = match window_task.await {
                    Ok(window) => window,
                    Err(error) => {
                        log::warn!("tw-app: 主窗口创建失败：{error}");
                        return;
                    }
                };
                let Some(workspace) = workspace_slot.lock().expect("agent workspace slot").clone()
                else {
                    return;
                };
                agent::server::spawn(workspace, window, cx);
            })
            .detach();
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (action type, keystroke count) pairs, to check the table without
    /// depending on keystroke display details.
    fn bindings() -> Vec<(std::any::TypeId, usize)> {
        key_bindings()
            .into_iter()
            .map(|binding| {
                (
                    binding.action().as_any().type_id(),
                    binding.keystrokes().len(),
                )
            })
            .collect()
    }

    /// Every action exposed anywhere in the menu tree, submenus included.
    fn menu_action_ids(menus: &[Menu]) -> std::collections::HashSet<std::any::TypeId> {
        fn walk<'a>(
            items: impl IntoIterator<Item = &'a MenuItem>,
            ids: &mut std::collections::HashSet<std::any::TypeId>,
        ) {
            for item in items {
                match item {
                    MenuItem::Action { action, .. } => {
                        ids.insert(action.type_id());
                    }
                    MenuItem::Submenu(menu) => walk(&menu.items, ids),
                    _ => {}
                }
            }
        }
        let mut ids = std::collections::HashSet::new();
        walk(menus.iter().flat_map(|menu| &menu.items), &mut ids);
        ids
    }

    /// Every label in the menu tree, submenus included.
    fn menu_labels(menus: &[Menu]) -> Vec<String> {
        fn walk<'a>(items: impl IntoIterator<Item = &'a MenuItem>, labels: &mut Vec<String>) {
            for item in items {
                match item {
                    MenuItem::Action { name, .. } => labels.push(name.to_string()),
                    MenuItem::Submenu(menu) => {
                        labels.push(menu.name.to_string());
                        walk(&menu.items, labels);
                    }
                    _ => {}
                }
            }
        }
        let mut labels = Vec::new();
        walk(menus.iter().flat_map(|menu| &menu.items), &mut labels);
        labels
    }

    /// The checked state of the first action with `label`, submenus included.
    fn menu_item_checked(menus: &[Menu], label: &str) -> Option<bool> {
        fn walk<'a>(items: impl IntoIterator<Item = &'a MenuItem>, label: &str) -> Option<bool> {
            for item in items {
                match item {
                    MenuItem::Action { name, checked, .. } if name.as_ref() == label => {
                        return Some(*checked);
                    }
                    MenuItem::Submenu(menu) => {
                        if let Some(checked) = walk(&menu.items, label) {
                            return Some(checked);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        walk(menus.iter().flat_map(|menu| &menu.items), label)
    }

    #[test]
    fn every_action_has_a_menu_entry_and_a_shortcut() {
        let shortcuts = bindings();
        let action_shortcuts: std::collections::HashMap<std::any::TypeId, usize> = shortcuts
            .iter()
            .fold(Default::default(), |mut acc, (id, _)| {
                *acc.entry(*id).or_default() += 1;
                acc
            });

        let menu_actions = menu_action_ids(&app_menus(
            &Settings::default(),
            ViewSwitches::default(),
            false,
            false,
        ));

        for (id, keys) in &shortcuts {
            assert!(
                menu_actions.contains(id),
                "{keys} is bound to an action that no menu item exposes"
            );
        }
        // ZoomIn legitimately has two spellings; everything else has one.
        assert_eq!(
            action_shortcuts
                .values()
                .filter(|count| **count > 1)
                .count(),
            1,
            "only zoom-in carries two shortcuts"
        );
        let zoom_in_id = std::any::TypeId::of::<ZoomIn>();
        assert_eq!(
            action_shortcuts.get(&zoom_in_id),
            Some(&2),
            "zoom-in carries both = and shift-= spellings"
        );
    }

    #[test]
    fn menus_cover_the_top_level_skeleton() {
        let menus = app_menus(&Settings::default(), ViewSwitches::default(), false, false);
        let names: Vec<_> = menus.iter().map(|menu| menu.name.to_string()).collect();
        assert_eq!(
            names,
            vec![
                "typst-writer",
                "文件",
                "编辑",
                "格式",
                "插入",
                "视图",
                "前往",
                "帮助",
            ]
        );
        let labels = menu_labels(&menus);
        for expected in [
            "新建",
            "新建自模板…",
            "打开…",
            "打开目录…",
            "关闭目录",
            "打开最近",
            "关闭标签",
            "清除最近列表",
            "存储",
            "存储为…",
            "自动保存",
            reveal_menu_label(),
            "设为预览入口",
            "取消固定预览入口",
            "导出 PDF…",
            "导出 PNG…",
            "撤销",
            "重做",
            "剪切",
            "拷贝",
            "粘贴",
            "全选",
            "查找…",
            "替换…",
            "字符样式",
            "粗体",
            "斜体",
            "下划线",
            "删除线",
            "高亮",
            "清除格式",
            "段落结构",
            "标题 1",
            "标题 2",
            "标题 3",
            "提升标题",
            "降级标题",
            "无序列表",
            "有序列表",
            "引用块",
            "代码块",
            "居中",
            "左对齐",
            "右对齐",
            "字体…",
            "文字颜色…",
            "行内公式",
            "独立公式",
            "表格…",
            "图片…",
            "链接…",
            "大纲",
            "分隔线",
            "切换预览位置",
            "显示编辑器",
            "显示预览",
            "分屏",
            "分屏方向",
            "水平",
            "垂直",
            "符号面板",
            "目录树",
            "诊断面板",
            "重新编译",
            "外观",
            "跟随系统",
            "浅色",
            "深色",
            "实时预览",
            "滚动联动",
            "行号",
            "软换行",
            "放大",
            "缩小",
            "实际大小",
            "跳转到行…",
            "大纲…",
            "Typst 文档",
            "关于 typst-writer",
            "Quit",
        ] {
            assert!(labels.iter().any(|label| label == expected), "{expected}");
        }
    }

    #[test]
    fn view_and_appearance_menus_report_the_current_state() {
        let settings = Settings {
            symbols_visible: true,
            diagnostics_visible: true,
            tree_visible: false,
            theme_mode: ThemeModeSetting::Dark,
            ..Default::default()
        };
        let menus = app_menus(&settings, ViewSwitches::default(), false, false);
        assert_eq!(menu_item_checked(&menus, "符号面板"), Some(true));
        assert_eq!(menu_item_checked(&menus, "诊断面板"), Some(true));
        assert_eq!(menu_item_checked(&menus, "目录树"), Some(false));
        assert_eq!(menu_item_checked(&menus, "跟随系统"), Some(false));
        assert_eq!(menu_item_checked(&menus, "浅色"), Some(false));
        assert_eq!(menu_item_checked(&menus, "深色"), Some(true));

        let settings = Settings {
            theme_mode: ThemeModeSetting::Light,
            ..Default::default()
        };
        let menus = app_menus(&settings, ViewSwitches::default(), false, false);
        assert_eq!(menu_item_checked(&menus, "符号面板"), Some(false));
        assert_eq!(menu_item_checked(&menus, "诊断面板"), Some(false));
        assert_eq!(menu_item_checked(&menus, "跟随系统"), Some(false));
        assert_eq!(menu_item_checked(&menus, "浅色"), Some(true));
        assert_eq!(menu_item_checked(&menus, "深色"), Some(false));

        let settings = Settings::default();
        let menus = app_menus(&settings, ViewSwitches::default(), false, false);
        assert_eq!(menu_item_checked(&menus, "跟随系统"), Some(true));
        assert_eq!(menu_item_checked(&menus, "浅色"), Some(false));
        assert_eq!(menu_item_checked(&menus, "深色"), Some(false));
    }

    #[test]
    fn switch_menu_items_carry_the_current_checkmarks() {
        // Defaults: every switch reports checked.
        let menus = app_menus(&Settings::default(), ViewSwitches::default(), false, false);
        let item_checked = |menus: &[Menu], menu_name: &str, label: &str| {
            menus
                .iter()
                .find(|menu| menu.name == menu_name)
                .expect("menu")
                .items
                .iter()
                .find_map(|item| match item {
                    MenuItem::Action { name, .. } if name == label => Some(item.is_checked()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} menu item missing"))
        };
        assert!(item_checked(&menus, "文件", "自动保存"));
        assert!(item_checked(&menus, "视图", "实时预览"));
        assert!(item_checked(&menus, "视图", "滚动联动"));
        assert!(item_checked(&menus, "视图", "行号"));
        assert!(item_checked(&menus, "视图", "软换行"));
        // Both panes ship visible, so the pane switches report checked.
        assert!(item_checked(&menus, "视图", "显示编辑器"));
        assert!(item_checked(&menus, "视图", "显示预览"));
        // The directory tree ships open; the other panels start closed.
        assert!(item_checked(&menus, "视图", "目录树"));
        // The split starts closed too.
        assert!(!item_checked(&menus, "视图", "分屏"));
        // The direction submenu reports the horizontal default.
        let submenu_checked = |menus: &[Menu], submenu_name: &str, label: &str| {
            menus
                .iter()
                .find(|menu| menu.name == "视图")
                .expect("view menu")
                .items
                .iter()
                .find_map(|item| match item {
                    MenuItem::Submenu(menu) if menu.name == submenu_name => Some(menu),
                    _ => None,
                })
                .expect("submenu")
                .items
                .iter()
                .find_map(|item| match item {
                    MenuItem::Action { name, .. } if name == label => Some(item.is_checked()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{label} menu item missing"))
        };
        assert!(submenu_checked(&menus, "分屏方向", "水平"));
        assert!(!submenu_checked(&menus, "分屏方向", "垂直"));

        // The persisted switches (auto-save, live preview, scroll sync)
        // come back unchecked, while the per-tab view switches follow the
        // active tab the caller reports, independent of the settings. The
        // split checkmark follows the split state the caller reports, and
        // the direction submenu follows the split direction.
        let settings = Settings {
            auto_save: false,
            live_preview: false,
            scroll_sync: false,
            tree_visible: true,
            split_vertical: true,
            editor_visible: true,
            preview_visible: false,
            ..Settings::default()
        };
        let view = ViewSwitches {
            line_numbers: false,
            soft_wrap: true,
        };
        let menus = app_menus(&settings, view, true, settings.split_vertical);
        assert!(!item_checked(&menus, "文件", "自动保存"));
        assert!(!item_checked(&menus, "视图", "实时预览"));
        assert!(!item_checked(&menus, "视图", "滚动联动"));
        assert!(!item_checked(&menus, "视图", "行号"));
        assert!(item_checked(&menus, "视图", "软换行"));
        assert!(item_checked(&menus, "视图", "目录树"));
        // The pane switches report exactly the visibility they were given.
        assert!(item_checked(&menus, "视图", "显示编辑器"));
        assert!(!item_checked(&menus, "视图", "显示预览"));
        assert!(item_checked(&menus, "视图", "分屏"));
        assert!(!submenu_checked(&menus, "分屏方向", "水平"));
        assert!(submenu_checked(&menus, "分屏方向", "垂直"));
    }

    #[test]
    fn recent_files_shape_the_open_recent_submenu() {
        let recents = vec![
            PathBuf::from("/tmp/paper/main.typ"),
            PathBuf::from("/tmp/笔记.typ"),
        ];
        let menus = app_menus(
            &Settings {
                recent_files: recents.clone(),
                ..Settings::default()
            },
            ViewSwitches::default(),
            false,
            false,
        );
        let file_menu = menus
            .iter()
            .find(|menu| menu.name == "文件")
            .expect("file menu");
        let item = file_menu
            .items
            .iter()
            .find(|item| matches!(item, MenuItem::Submenu(menu) if menu.name == "打开最近"))
            .expect("打开最近 submenu");
        let MenuItem::Submenu(submenu) = item else {
            unreachable!("matched above");
        };

        // One action item per recent file, in order, each carrying its own
        // parameterized action; then the trailing clear entry. Downcasting
        // through `as_any` checks the payloads the items dispatch with.
        let items: Vec<(String, Option<PathBuf>)> = submenu
            .items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Action { name, action, .. } => Some((
                    name.to_string(),
                    action
                        .as_any()
                        .downcast_ref::<OpenRecent>()
                        .map(|open| open.path.clone()),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            vec![
                (
                    "main.typ — /tmp/paper".to_string(),
                    Some(PathBuf::from("/tmp/paper/main.typ"))
                ),
                (
                    "笔记.typ — /tmp".to_string(),
                    Some(PathBuf::from("/tmp/笔记.typ"))
                ),
                ("清除最近列表".to_string(), None),
            ],
            "newest first, path payloads intact, clear entry at the tail"
        );

        // The clear entry sits behind a separator at the tail.
        assert!(matches!(
            submenu.items[submenu.items.len() - 2],
            MenuItem::Separator
        ));
    }

    #[test]
    fn empty_recent_list_keeps_the_submenu_with_a_disabled_clear_entry() {
        let menus = app_menus(&Settings::default(), ViewSwitches::default(), false, false);
        let file_menu = menus
            .iter()
            .find(|menu| menu.name == "文件")
            .expect("file menu");
        let MenuItem::Submenu(submenu) = file_menu
            .items
            .iter()
            .find(|item| matches!(item, MenuItem::Submenu(menu) if menu.name == "打开最近"))
            .expect("打开最近 submenu")
        else {
            unreachable!("matched above");
        };
        assert_eq!(submenu.items.len(), 1, "only the clear entry remains");
        assert!(
            submenu.items[0].is_disabled(),
            "clearing an empty list is disabled"
        );
    }

    #[test]
    fn recent_item_labels_name_the_file_and_disambiguate_the_folder() {
        // Documents in the current directory need no suffix.
        assert_eq!(
            recent_item_label(
                Path::new("/tmp/paper/main.typ"),
                Some(Path::new("/tmp/paper"))
            ),
            "main.typ"
        );
        // Otherwise the parent directory is appended (unabbreviated here; the
        // HOME abbreviation itself is covered by the title_bar tests).
        assert_eq!(
            recent_item_label(
                Path::new("/tmp/paper/main.typ"),
                Some(Path::new("/elsewhere"))
            ),
            "main.typ — /tmp/paper"
        );
        assert_eq!(
            recent_item_label(Path::new("/tmp/paper/main.typ"), None),
            "main.typ — /tmp/paper"
        );
        // Paths without a file name fall back to the full path.
        assert_eq!(recent_item_label(Path::new("/"), None), "/");
    }

    #[test]
    fn edit_menu_reuses_the_editor_action_types() {
        // Menu and editor keystrokes must share one channel: the items bind
        // the very types gpui-base's input registered.
        let edit = app_menus(&Settings::default(), ViewSwitches::default(), false, false)
            .into_iter()
            .find(|menu| menu.name == "编辑")
            .expect("edit menu");
        let mut ids = std::collections::HashSet::new();
        for item in &edit.items {
            if let MenuItem::Action { action, .. } = item {
                ids.insert(action.type_id());
            }
        }
        for expected in [
            std::any::TypeId::of::<gpui_base::input::Undo>(),
            std::any::TypeId::of::<gpui_base::input::Redo>(),
            std::any::TypeId::of::<gpui_base::input::Cut>(),
            std::any::TypeId::of::<gpui_base::input::Copy>(),
            std::any::TypeId::of::<gpui_base::input::Paste>(),
            std::any::TypeId::of::<gpui_base::input::SelectAll>(),
        ] {
            assert!(
                ids.contains(&expected),
                "missing editor action {expected:?}"
            );
        }
    }

    #[test]
    fn main_window_uses_the_transparent_title_bar() {
        let options = window_options();
        let titlebar = options.titlebar.expect("title bar options");
        assert!(titlebar.appears_transparent);
        assert!(titlebar.traffic_light_position.is_some());
        assert!(options.app_owns_titlebar_drag);
        assert_eq!(options.window_min_size, Some(MIN_WINDOW_SIZE));
        // The title bar clears its own title: the workspace draws it.
        assert!(titlebar.title.is_none());
    }
}
