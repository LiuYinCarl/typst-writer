//! typst-writer application library: exposes the UI modules and app setup
//! so integration tests (and the binary) share one implementation.

pub mod bridge;
pub mod diagnostics_panel;
pub mod preview;
pub mod providers;
pub mod settings;
pub mod workspace;

use gpui::{
    App, AppContext as _, Bounds, Menu, MenuItem, TaskExt as _, TitlebarOptions, WindowBounds,
    WindowOptions, actions, px, size,
};
use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_component::input::set_language_config;
use gpui_platform::application;

pub use workspace::WorkspaceView;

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

pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "typst-writer".into(),
            disabled: false,
            items: vec![
                MenuItem::action("New", New),
                MenuItem::action("Open...", Open),
                MenuItem::separator(),
                MenuItem::action("Save", Save),
                MenuItem::action("Save As...", SaveAs),
                MenuItem::separator(),
                MenuItem::action("Export PDF...", ExportPdf),
                MenuItem::separator(),
                MenuItem::action("Quit", Quit),
            ],
        },
        Menu {
            name: "View".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Toggle Preview Side", TogglePreviewSide),
                MenuItem::action("Toggle Symbols Panel", ToggleSymbols),
                MenuItem::action("Toggle Diagnostics Panel", ToggleDiagnostics),
                MenuItem::action("Refresh Preview", RefreshPreview),
            ],
        },
    ]
}

/// Boot the application: theme, language, menus and the main window.
pub fn run(on_started: impl FnOnce(&mut App) + 'static) {
    application().run(|cx: &mut App| {
        gpui_component::init(cx);
        // Follow the system light/dark appearance so every gpui-component
        // control (editor included) paints with one consistent palette.
        gpui_component::theme::Theme::sync_system_appearance(None, cx);
        register_typst_language(cx);

        cx.set_menus(app_menus());
        cx.on_action(|_: &Quit, cx| cx.quit());
        on_started(cx);

        // `typst-writer [file.typ]`: open the given document on start.
        let initial_file = std::env::args().nth(1).map(std::path::PathBuf::from);

        let bounds = Bounds::centered(None, size(px(1280.), px(860.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("typst-writer".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            move |window, cx| {
                let workspace =
                    cx.new(|cx| workspace::WorkspaceView::new(window, cx, initial_file.clone()));
                cx.new(|cx| gpui_component::Root::new(workspace, window, cx))
            },
        )
        .detach_and_log_err(cx);
    });
}
