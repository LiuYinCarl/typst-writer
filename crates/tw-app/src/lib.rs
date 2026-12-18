//! typst-writer application library: exposes the UI modules and app setup
//! so integration tests (and the binary) share one implementation.

pub mod assets;
pub mod bridge;
pub mod controls;
pub mod diagnostics_panel;
pub mod preview;
pub mod providers;
pub mod settings;
pub mod status_bar;
pub mod symbols_panel;
pub mod template_dialog;
pub mod templates;
pub mod title_bar;
pub mod workspace;

use gpui::{
    App, AppContext as _, Bounds, KeyBinding, Menu, MenuItem, Pixels, TaskExt as _,
    TitlebarOptions, WindowBounds, WindowOptions, actions, point, px, size,
};
use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_component::input::set_language_config;
use gpui_platform::application;

pub use workspace::WorkspaceView;

/// Smallest window that keeps both panes usable.
const MIN_WINDOW_SIZE: gpui::Size<Pixels> = size::<Pixels>(px(760.0), px(520.0));

actions!(
    typst_writer,
    [
        Quit,
        New,
        Open,
        Save,
        SaveAs,
        ExportPdf,
        TogglePreviewSide,
        ToggleSymbols,
        ToggleDiagnostics,
        RefreshPreview,
        ZoomIn,
        ZoomOut,
        ZoomReset,
    ]
);

/// Register the Typst tree-sitter grammar and its queries so the editor
/// highlights `.typ` sources.
pub fn register_typst_language(cx: &mut App) {
    let language = tree_sitter_typst::LANGUAGE.into();
    let grammar = LanguageConfig::new(
        "typst",
        language,
        vec![],
        tree_sitter_typst::HIGHLIGHTS_QUERY,
        tree_sitter_typst::INJECTIONS_QUERY,
        tree_sitter_typst::LOCALS_QUERY,
    );
    LanguageRegistry::singleton().register("typst", &grammar);
    set_language_config("typst", Default::default(), cx);
}

/// Build the binding table from `"keystroke" => Action` pairs.
macro_rules! bindings {
    ($($keys:literal => $action:expr),* $(,)?) => {
        vec![$(KeyBinding::new($keys, $action, None)),*]
    };
}

/// Application-wide key bindings. They are global rather than scoped to the
/// workspace because they are window commands: each one must work whether
/// the editor, a toolbar control or nothing at all has focus.
pub fn key_bindings() -> Vec<KeyBinding> {
    #[cfg(target_os = "macos")]
    let keys = bindings!(
        "cmd-n" => New,
        "cmd-o" => Open,
        "cmd-s" => Save,
        "cmd-shift-s" => SaveAs,
        "cmd-shift-e" => ExportPdf,
        "cmd-shift-r" => TogglePreviewSide,
        "cmd-shift-y" => ToggleSymbols,
        "cmd-shift-m" => ToggleDiagnostics,
        "cmd-alt-r" => RefreshPreview,
        // `+` is `shift-=`, so zoom-in answers to either spelling.
        "cmd-=" => ZoomIn,
        "cmd-shift-=" => ZoomIn,
        "cmd--" => ZoomOut,
        "cmd-0" => ZoomReset,
    );
    #[cfg(not(target_os = "macos"))]
    let keys = bindings!(
        "ctrl-n" => New,
        "ctrl-o" => Open,
        "ctrl-s" => Save,
        "ctrl-shift-s" => SaveAs,
        "ctrl-shift-e" => ExportPdf,
        "ctrl-shift-r" => TogglePreviewSide,
        "ctrl-shift-y" => ToggleSymbols,
        "ctrl-shift-m" => ToggleDiagnostics,
        "ctrl-alt-r" => RefreshPreview,
        "ctrl-=" => ZoomIn,
        "ctrl-shift-=" => ZoomIn,
        "ctrl--" => ZoomOut,
        "ctrl-0" => ZoomReset,
    );
    keys
}

pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "typst-writer".into(),
            disabled: false,
            items: vec![
                MenuItem::action("新建", New),
                MenuItem::action("打开…", Open),
                MenuItem::separator(),
                MenuItem::action("存储", Save),
                MenuItem::action("存储为…", SaveAs),
                MenuItem::separator(),
                MenuItem::action("导出 PDF…", ExportPdf),
                MenuItem::separator(),
                // The standard English title lets the system localize it.
                MenuItem::action("Quit", Quit),
            ],
        },
        Menu {
            name: "显示".into(),
            disabled: false,
            items: vec![
                MenuItem::action("切换预览位置", TogglePreviewSide),
                MenuItem::separator(),
                MenuItem::action("符号面板", ToggleSymbols),
                MenuItem::action("诊断面板", ToggleDiagnostics),
                MenuItem::separator(),
                MenuItem::action("重新编译", RefreshPreview),
                MenuItem::separator(),
                MenuItem::action("放大", ZoomIn),
                MenuItem::action("缩小", ZoomOut),
                MenuItem::action("实际大小", ZoomReset),
            ],
        },
    ]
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
            // Follow the system light/dark appearance so every gpui-component
            // control (editor included) paints with one consistent palette.
            // Follow the system light/dark appearance; `TW_THEME=dark|light`
            // overrides it for screenshots and theme debugging.
            gpui_component::theme::Theme::sync_system_appearance(None, cx);
            match std::env::var("TW_THEME").as_deref() {
                Ok("dark") => {
                    gpui_component::theme::Theme::change(gpui_component::ThemeMode::Dark, None, cx)
                }
                Ok("light") => {
                    gpui_component::theme::Theme::change(gpui_component::ThemeMode::Light, None, cx)
                }
                _ => {}
            }
            register_typst_language(cx);

            cx.bind_keys(key_bindings());
            cx.set_menus(app_menus());
            cx.on_action(|_: &Quit, cx| cx.quit());
            on_started(cx);

            // `typst-writer [file.typ]`: open the given document on start.
            let initial_file = std::env::args().nth(1).map(std::path::PathBuf::from);

            let bounds = Bounds::centered(None, size(px(1280.0), px(860.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..window_options()
            };
            cx.open_window(options, move |window, cx| {
                let workspace =
                    cx.new(|cx| workspace::WorkspaceView::new(window, cx, initial_file.clone()));
                workspace.update(cx, |view, cx| view.focus_editor(window, cx));
                cx.new(|cx| gpui_component::Root::new(workspace.clone(), window, cx))
            })
            .detach_and_log_err(cx);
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

    #[test]
    fn every_action_has_a_menu_entry_and_a_shortcut() {
        let shortcuts = bindings();
        let action_shortcuts: std::collections::HashMap<std::any::TypeId, usize> = shortcuts
            .iter()
            .fold(Default::default(), |mut acc, (id, _)| {
                *acc.entry(*id).or_default() += 1;
                acc
            });

        let menu_actions = app_menus()
            .into_iter()
            .flat_map(|menu| menu.items)
            .filter_map(|item| match item {
                MenuItem::Action { action, .. } => Some(action.type_id()),
                _ => None,
            })
            .collect::<std::collections::HashSet<_>>();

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
    fn menus_are_titled_and_list_the_document_commands() {
        let menus = app_menus();
        assert_eq!(menus.len(), 2);
        assert_eq!(menus[0].name, "typst-writer");
        assert!(!menus[0].disabled);
        let labels: Vec<_> = menus
            .iter()
            .flat_map(|menu| &menu.items)
            .filter_map(|item| match item {
                MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect();
        for expected in [
            "新建",
            "打开…",
            "存储",
            "导出 PDF…",
            "切换预览位置",
            "符号面板",
            "诊断面板",
        ] {
            assert!(labels.iter().any(|label| label == expected), "{expected}");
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
