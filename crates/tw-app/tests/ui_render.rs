//! Headless UI tests: build the real WorkspaceView in a test window, draw
//! it, and assert on the accessibility tree. These complement the engine
//! pixel tests by verifying that the interface actually renders (and keeps
//! rendering after interactions) without a human looking at it.
//!
//! Note: GPUI keeps bare `div` text out of the accessibility tree; the
//! editor (via its input state) and explicit controls do appear, which is
//! what these assertions target.

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Focusable as _, Modifiers, MouseButton, TestAppContext, point, px, size,
};
use tw_app::workspace::WorkspaceView;

/// Settings and symbol-usage storage: `None` keeps the tests from reading or
/// writing the user's real application data.
const NO_STORAGE: (Option<std::path::PathBuf>, Option<std::path::PathBuf>) = (None, None);

fn setup(cx: &mut TestAppContext) -> (gpui::Entity<WorkspaceView>, &mut gpui::VisualTestContext) {
    // WorkspaceView owns real background threads (compiler and tinymist event
    // pumps), so this test intentionally mixes GPUI's test scheduler with
    // external-thread wakeups.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
        // The real app registers these in `run`; the tests need them for the
        // shortcut assertions.
        cx.bind_keys(tw_app::key_bindings());
        // Headless has no animation frames; panels then rest in their final
        // position at once, which also matches the Reduce Motion contract.
        cx.set_reduce_motion(true);
    });
    let (settings, usage) = NO_STORAGE;
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, settings.clone(), usage.clone())
    });
    // The real app focuses the document right after opening the window
    // (`run`); window commands need a focused element inside the workspace
    // subtree to dispatch, so the tests start from the same state.
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    (view, vcx)
}

fn setup_with_root(
    cx: &mut TestAppContext,
) -> (gpui::Entity<WorkspaceView>, &mut gpui::VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
        cx.bind_keys(tw_app::key_bindings());
        cx.set_reduce_motion(true);
    });
    let workspace = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = workspace.clone();
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| WorkspaceView::with_storage(window, cx, None, None, None));
        *slot.borrow_mut() = Some(workspace.clone());
        gpui_component::Root::new(workspace, window, cx)
    });
    let view = workspace.borrow_mut().take().expect("workspace entity");
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    (view, vcx)
}

fn draw(vcx: &mut gpui::VisualTestContext) -> serde_json::Value {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_accessibility_activation();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let json = vcx.update(|window, _| {
        window
            .debug_a11y_tree_json()
            .expect("accessibility tree json")
    });
    serde_json::from_str(&json).expect("valid a11y tree json")
}

fn aria_facts(
    tree: &serde_json::Value,
) -> (
    usize,
    Vec<String>,
    std::collections::BTreeMap<String, usize>,
) {
    let nodes = tree["nodes"].as_object().expect("nodes map");
    let mut roles = std::collections::BTreeMap::new();
    let mut texts = Vec::new();
    let mut buttons = 0usize;
    for v in nodes.values() {
        let Some(aria) = v.get("aria") else { continue };
        let role = aria["role"].as_str().unwrap_or("").to_string();
        *roles.entry(role.clone()).or_insert(0) += 1;
        if role == "Button" {
            buttons += 1;
        }
        if let Some(label) = aria["label"].as_str() {
            texts.push(label.to_string());
        }
        if let Some(value) = aria["value"].as_str() {
            texts.push(value.to_string());
        }
    }
    (buttons, texts, roles)
}

fn wait_for_bounds(
    vcx: &mut gpui::VisualTestContext,
    selector: &'static str,
) -> gpui::Bounds<gpui::Pixels> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let _ = draw(vcx);
        if let Some(bounds) = vcx.debug_bounds(selector) {
            return bounds;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for bounds of {selector}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Draw repeatedly until `at(selector)` stops moving or the deadline passes.
/// Panels that slide in keep their bounds in motion for a few frames; the
/// fake clock advances through `run_until_parked`.
fn wait_until_stable(
    vcx: &mut gpui::VisualTestContext,
    selector: &'static str,
) -> gpui::Bounds<gpui::Pixels> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut previous = None;
    loop {
        vcx.run_until_parked();
        let _ = draw(vcx);
        let current = vcx.debug_bounds(selector);
        if let Some(bounds) = current.filter(|bounds| Some(*bounds) == previous) {
            return bounds;
        }
        previous = current;
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {selector} to settle"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The shortcut that toggles a window command, per platform.
fn toggle_shortcut(key: char) -> String {
    if cfg!(target_os = "macos") {
        format!("cmd-shift-{key}")
    } else {
        format!("ctrl-shift-{key}")
    }
}

#[gpui::test]
fn workspace_renders_editor_with_demo_document(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    let tree = draw(vcx);
    let (buttons, texts, _roles) = aria_facts(&tree);
    let joined = texts.join("\n");

    // The editor exposes its buffer line by line.
    assert!(
        joined.contains("你好，typst-writer"),
        "editor lines should be exposed: {joined}"
    );
    assert!(
        joined.contains("#set page"),
        "editor lines should include the demo source"
    );
    // The toolbar exposes its four actions as buttons, plus the footer zoom
    // steppers and the panel close buttons.
    assert!(
        buttons >= 4,
        "expected at least 4 buttons (toolbar), got {buttons}"
    );
    // A multiline text input role for the editor itself.
    assert!(
        tree.to_string().contains("MultilineTextInput"),
        "editor should expose a multiline input role"
    );
}

#[gpui::test]
fn symbol_drawer_overlays_editor_without_replacing_preview(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("symbols-drawer").is_none());
    let preview_before = vcx.debug_bounds("preview-pane").expect("preview pane");

    let symbols_toggle = vcx.debug_bounds("btn-symbols").expect("symbols toggle");
    vcx.simulate_click(symbols_toggle.center(), Modifiers::none());

    let tree = draw(vcx);
    let (_buttons, texts, _roles) = aria_facts(&tree);
    let joined = texts.join("\n");
    let tree_str = tree.to_string();
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane");
    let preview_after = vcx.debug_bounds("preview-pane").expect("preview pane");
    // The panel slides in; wait until it has settled before checking where
    // it ended up.
    let drawer = wait_until_stable(vcx, "symbols-drawer");

    assert!(
        tree_str.contains("TextInput"),
        "symbol drawer search field should be exposed: {tree_str}"
    );
    assert!(
        joined.contains("关闭符号面板"),
        "symbol drawer must expose a labeled close action: {joined}"
    );
    assert_eq!(
        preview_after, preview_before,
        "opening symbols must not replace or resize the preview pane"
    );
    assert!(
        drawer.origin.x >= editor.origin.x
            && drawer.origin.x + drawer.size.width <= editor.origin.x + editor.size.width,
        "symbol drawer must stay inside the editor pane: editor={editor:?}, drawer={drawer:?}"
    );
    assert!(
        drawer.origin.y >= editor.origin.y - px(0.5)
            && drawer.origin.y + drawer.size.height
                <= editor.origin.y + editor.size.height + px(0.5)
            && drawer.size.height > px(200.0),
        "symbol drawer must fill the editor pane: editor={editor:?}, drawer={drawer:?}"
    );
    assert!(
        drawer.size.width <= px(300.5),
        "symbol drawer should stay a compact side panel: {drawer:?}"
    );

    let close = vcx.debug_bounds("symbols-close").expect("close button");
    vcx.simulate_click(close.center(), Modifiers::none());
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("symbols-drawer").is_none(),
        "close action should dismiss the symbol drawer"
    );
    assert!(vcx.debug_bounds("preview-pane").is_some());
}

#[gpui::test]
fn symbol_drawer_does_not_click_through_and_keeps_latest_insert_mark(cx: &mut TestAppContext) {
    use tw_symbols::{SymbolCatalog, unicode_form};

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let long_document = (0..30)
        .map(|index| format!("line {index} with enough text to cover the pane width"))
        .collect::<Vec<_>>()
        .join("\n");
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(long_document, window, cx);
                editor.set_selections(vec![(0..0, false)], cx);
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::ToggleSymbols);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let drawer = vcx.debug_bounds("symbols-drawer").expect("symbols drawer");
    let blank_header = point(drawer.origin.x + px(180.0), drawer.origin.y + px(15.0));
    vcx.simulate_click(blank_header, Modifiers::none());
    vcx.run_until_parked();
    let cursor = vcx.update(|_, cx| view.read(cx).editor_entity().read(cx).cursor());
    assert_eq!(cursor, 0, "symbol panel clicks must not move the editor");

    let catalog = SymbolCatalog::build();
    let first = &catalog.entries()[0];
    let symbol = unicode_form(first);
    let tile = vcx
        .debug_bounds("symbol-first-tile")
        .expect("first symbol tile");
    vcx.simulate_click(tile.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    let (text, cursor) = vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            (view.editor_text(cx), view.editor_entity().read(cx).cursor())
        })
    });
    assert!(text.starts_with(&symbol), "tile should insert {symbol}");
    assert_eq!(cursor, symbol.len());

    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    let _ = draw(vcx);
    let tile = vcx
        .debug_bounds("symbol-first-tile")
        .expect("first symbol tile after redraw");
    vcx.simulate_click(tile.center(), Modifiers::none());
    vcx.run_until_parked();

    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    let active = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.active_inserted_symbol(cx)));
    assert_eq!(
        active.as_deref(),
        Some(first.path.as_str()),
        "an older confirmation timer must not clear the newer insert mark"
    );
}

#[gpui::test]
fn pane_zoom_controls_adjust_editor_and_preview_independently(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let page_before = wait_for_bounds(vcx, "page-0");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels())),
        (1.0, 1.0)
    );

    let editor_in = vcx
        .debug_bounds("editor-zoom-in")
        .expect("editor zoom-in control");
    let preview_out = vcx
        .debug_bounds("preview-zoom-out")
        .expect("preview zoom-out control");
    vcx.simulate_click(editor_in.center(), Modifiers::none());
    vcx.simulate_click(preview_out.center(), Modifiers::none());
    let _ = draw(vcx);

    let (editor_zoom, preview_zoom) =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels()));
    assert!(
        (editor_zoom - 1.1).abs() < 0.001,
        "editor zoom={editor_zoom}"
    );
    assert!(
        (preview_zoom - 0.9).abs() < 0.001,
        "preview zoom={preview_zoom}"
    );
    let tree = draw(vcx);
    let (_, texts, _) = aria_facts(&tree);
    let labels = texts.join("\n");
    assert!(
        labels.contains("输入区缩放 110%"),
        "editor zoom label missing: {labels}"
    );
    assert!(
        labels.contains("渲染区缩放 90%"),
        "preview zoom label missing: {labels}"
    );
    let page_after = vcx.debug_bounds("page-0").expect("first rendered page");
    assert!(
        page_after.size.width < page_before.size.width,
        "preview zoom-out must shrink rendered output: before={page_before:?}, after={page_after:?}"
    );
}

#[gpui::test]
fn zoom_settings_are_debounced_and_persisted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
        cx.bind_keys(tw_app::key_bindings());
        cx.set_reduce_motion(true);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, Some(settings_path.clone()), None)
    });
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::ZoomIn);
    vcx.dispatch_action(tw_app::ZoomIn);
    vcx.run_until_parked();
    assert!(
        !settings_path.exists(),
        "continuous zoom gestures must not write settings synchronously"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels()))
            .0,
        1.2
    );

    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let saved = tw_app::settings::load(&settings_path);
    assert_eq!(saved.editor_zoom, 1.2);
    assert_eq!(saved.zoom, 1.0);
}

#[gpui::test]
fn preview_pane_exposes_toolbar_actions(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    let tree = draw(vcx);
    let (buttons, _texts, roles) = aria_facts(&tree);
    assert!(buttons >= 4, "toolbar buttons missing: {buttons}");
    assert!(
        roles.contains_key("Window"),
        "window root should be exposed, roles: {roles:?}"
    );
}

#[gpui::test]
fn main_split_divider_resizes_editor_and_preview(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let editor_before = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    let preview_before = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    let divider = editor_before.origin.x + editor_before.size.width - px(1.0);
    let y = editor_before.origin.y + editor_before.size.height / 2.0;

    vcx.simulate_mouse_down(point(divider, y), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(
        point(divider + px(20.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_move(
        point(divider + px(100.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_up(
        point(divider + px(100.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let _ = draw(vcx);

    let editor_after = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    let preview_after = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    assert!(
        editor_after.size.width > editor_before.size.width + px(50.0),
        "editor did not grow: before={editor_before:?}, after={editor_after:?}"
    );
    assert!(
        preview_after.size.width + px(50.0) < preview_before.size.width,
        "preview did not shrink: before={preview_before:?}, after={preview_after:?}"
    );
}

#[gpui::test]
fn diagnostics_panel_toggles_from_the_toolbar_button(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("diagnostics-panel").is_none());

    let diag_toggle = vcx.debug_bounds("btn-diag").expect("diagnostics toggle");
    vcx.simulate_click(diag_toggle.center(), Modifiers::none());
    let _ = draw(vcx);
    let panel = vcx
        .debug_bounds("diagnostics-panel")
        .expect("diagnostics panel after toolbar click");
    let window = size(px(1200.), px(800.));
    assert!(
        panel.size.width >= window.width - px(1.0),
        "diagnostics panel spans the window width: {panel:?}"
    );
    assert!(
        panel.size.height <= px(180.0),
        "diagnostics panel stays compact: {panel:?}"
    );

    vcx.simulate_click(diag_toggle.center(), Modifiers::none());
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("diagnostics-panel").is_none(),
        "second click should hide the diagnostics panel"
    );
}

#[gpui::test]
fn diagnostics_panel_toggles_from_the_menu_shortcut(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("diagnostics-panel").is_none());

    vcx.simulate_keystrokes(&toggle_shortcut('m'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("diagnostics-panel").is_some(),
        "{} should open the diagnostics panel",
        toggle_shortcut('m')
    );

    vcx.simulate_keystrokes(&toggle_shortcut('m'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("diagnostics-panel").is_none(),
        "{} should close the diagnostics panel",
        toggle_shortcut('m')
    );
}

#[gpui::test]
fn symbol_panel_toggles_from_the_menu_shortcut(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("symbols-drawer").is_none());

    vcx.simulate_keystrokes(&toggle_shortcut('y'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("symbols-drawer").is_some(),
        "{} should open the symbol panel",
        toggle_shortcut('y')
    );
}

#[gpui::test]
fn window_shortcuts_open_and_export_without_panicking(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // These commands open native dialogs or spawn background work; the
    // assertion is that the bindings resolve and the app stays alive.
    for keys in [
        toggle_shortcut('r'), // toggle preview side
        toggle_shortcut('y'), // symbol panel
        toggle_shortcut('m'), // diagnostics
    ] {
        vcx.simulate_keystrokes(&keys);
        let _ = draw(vcx);
    }
    assert!(vcx.debug_bounds("preview-pane").is_some());
    assert!(vcx.debug_bounds("editor-pane").is_some());
}

#[gpui::test]
fn menu_actions_dispatch_without_panicking(cx: &mut TestAppContext) {
    use tw_app::{
        AlignCenter, ClearRecentFiles, CodeBlock, ExportHtml, ExportPng, Find, GotoLine, Heading1,
        HeadingDemote, HeadingPromote, InlineMath, InsertLink, NewFromTemplate, Replace,
        RevealInFinder, SetThemeDark, SetThemeLight, SetThemeSystem, TextColor, ToggleAutoSave,
        ToggleBold, ToggleLineNumbers, ToggleLivePreview, ToggleSoftWrap,
    };
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Formatting actions (ToggleBold, Heading1, HeadingPromote/Demote,
    // CodeBlock) edit the document; dispatching the menu commands must
    // neither panic nor disturb the layout. The reveal and clear-recent
    // commands are no-ops with no document and an empty list, and belong to
    // the same contract.
    vcx.dispatch_action(NewFromTemplate);
    vcx.dispatch_action(ExportPng);
    vcx.dispatch_action(ExportHtml);
    vcx.dispatch_action(Find);
    vcx.dispatch_action(Replace);
    vcx.dispatch_action(ToggleBold);
    vcx.dispatch_action(Heading1);
    vcx.dispatch_action(HeadingPromote);
    vcx.dispatch_action(HeadingDemote);
    vcx.dispatch_action(CodeBlock);
    vcx.dispatch_action(AlignCenter);
    vcx.dispatch_action(TextColor);
    vcx.dispatch_action(InlineMath);
    vcx.dispatch_action(InsertLink);
    vcx.dispatch_action(GotoLine);
    vcx.dispatch_action(RevealInFinder);
    vcx.dispatch_action(ClearRecentFiles);
    vcx.run_until_parked();
    let _ = draw(vcx);
    // The modal guard intentionally leaves the template picker open while
    // background commands are dispatched. Close it before testing view
    // switches, which are also blocked while a modal is active.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);

    // Appearance commands are real: the preference flips and persists in
    // the workspace settings (tests run without touching real storage).
    vcx.dispatch_action(SetThemeDark);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.theme_mode())),
        tw_app::settings::ThemeModeSetting::Dark
    );
    vcx.dispatch_action(SetThemeLight);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.theme_mode())),
        tw_app::settings::ThemeModeSetting::Light
    );
    vcx.dispatch_action(SetThemeSystem);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.theme_mode())),
        tw_app::settings::ThemeModeSetting::System
    );

    // The view / file switches are real too: each command flips the
    // active tab's (or the workspace's) switch, and a second dispatch
    // restores it.
    let switch_of = |view: &gpui::Entity<WorkspaceView>,
                     vcx: &mut gpui::VisualTestContext,
                     read: fn(&WorkspaceView) -> bool| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| read(view)))
    };

    vcx.dispatch_action(ToggleLivePreview);
    vcx.run_until_parked();
    assert!(
        !switch_of(&view, vcx, WorkspaceView::live_preview_enabled),
        "实时预览 should flip off"
    );
    vcx.dispatch_action(ToggleLivePreview);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::live_preview_enabled));

    vcx.dispatch_action(ToggleLineNumbers);
    vcx.run_until_parked();
    assert!(!switch_of(&view, vcx, WorkspaceView::line_numbers_enabled));
    vcx.dispatch_action(ToggleLineNumbers);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::line_numbers_enabled));

    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    assert!(!switch_of(&view, vcx, WorkspaceView::soft_wrap_enabled));
    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::soft_wrap_enabled));

    vcx.dispatch_action(ToggleAutoSave);
    vcx.run_until_parked();
    assert!(!switch_of(&view, vcx, WorkspaceView::auto_save_enabled));
    vcx.dispatch_action(ToggleAutoSave);
    vcx.run_until_parked();
    assert!(switch_of(&view, vcx, WorkspaceView::auto_save_enabled));

    // The edit menu dispatches the editor's own action types; the editor
    // has focus, so they are handled by the editor itself.
    vcx.dispatch_action(gpui_base::input::Undo);
    vcx.dispatch_action(gpui_base::input::SelectAll);
    vcx.run_until_parked();

    assert!(vcx.debug_bounds("preview-pane").is_some());
    assert!(vcx.debug_bounds("editor-pane").is_some());
}

/// Snapshot of the editor's search session: (query, "current/total" label,
/// matched byte ranges, current match index, panel open, replace mode).
#[allow(clippy::type_complexity)]
fn search_snapshot(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> (
    String,
    String,
    Vec<std::ops::Range<usize>>,
    usize,
    bool,
    bool,
) {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            let session = view.editor_entity().read(cx).search_session();
            (
                session.query.clone(),
                session.matcher.label(),
                session.matcher.matched_ranges().as_ref().clone(),
                session.matcher.current_match_index(),
                session.open,
                session.replace_mode,
            )
        })
    })
}

/// Number of single-line text inputs exposed in the accessibility tree.
/// The document editor is a multiline input and does not count, so this
/// counts the search overlay's fields.
fn single_line_inputs(vcx: &mut gpui::VisualTestContext) -> usize {
    let tree = draw(vcx);
    let (_, _, roles) = aria_facts(&tree);
    roles.get("TextInput").copied().unwrap_or(0)
}

/// Whether the document editor currently holds the window's keyboard focus.
fn editor_focused(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> bool {
    vcx.update(|window, cx| {
        view.read_with(cx, |view, cx| {
            view.editor_entity()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        })
    })
}

fn assert_escape_closes_and_refocuses_editor(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    action: impl gpui::Action,
    overlay_selector: &'static str,
) {
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.focus_editor(window, cx));
    });
    assert!(editor_focused(view, vcx));
    vcx.dispatch_action(action);
    let _ = draw(vcx);
    assert!(vcx.debug_bounds(overlay_selector).is_some());
    assert!(!editor_focused(view, vcx));

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds(overlay_selector).is_none(),
        "{overlay_selector} should close on escape"
    );
    assert!(
        editor_focused(view, vcx),
        "closing {overlay_selector} must restore editor focus"
    );
}

#[gpui::test]
fn closing_every_modal_restores_editor_focus(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    assert_escape_closes_and_refocuses_editor(&view, vcx, tw_app::GotoLine, "goto-line-overlay");
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::InsertLink,
        "link-dialog-overlay",
    );
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::InsertTable,
        "table-dialog-overlay",
    );
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::TextColor,
        "color-palette-overlay",
    );
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::NewFromTemplate,
        "template-picker-overlay",
    );
}

#[gpui::test]
fn find_and_replace_commands_open_the_builtin_search(cx: &mut TestAppContext) {
    use tw_app::{Find, Replace};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "search starts closed"
    );
    assert_eq!(single_line_inputs(vcx), 0, "no search field before find");

    // The editor holds focus, so its context-scoped search binding wins over
    // the workspace-scoped find binding (deeper context takes precedence in
    // the keymap). Both land on the same built-in overlay.
    vcx.simulate_keystrokes("cmd-f");
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "cmd-f with the editor focused opens the built-in search"
    );
    assert_eq!(single_line_inputs(vcx), 1, "find shows the query field");
    assert!(
        !editor_focused(&view, vcx),
        "the overlay's query field takes focus from the editor"
    );

    // Escape closes the overlay and hands focus back to the editor.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "escape closes the built-in search"
    );
    assert!(editor_focused(&view, vcx), "escape refocuses the editor");

    // The workspace Find handler (the menu item's channel) opens the same
    // overlay from outside the editor's own key context.
    vcx.dispatch_action(Find);
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "the find command opens the built-in search"
    );

    // The replace command adds the replacement row.
    vcx.dispatch_action(Replace);
    vcx.run_until_parked();
    let (_, _, _, _, open, replace_mode) = search_snapshot(&view, vcx);
    assert!(
        open && replace_mode,
        "the replace command enters replace mode"
    );
    assert_eq!(single_line_inputs(vcx), 2, "replace mode shows two fields");

    // Escape closes replace mode as well.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "escape closes replace mode"
    );
    assert!(editor_focused(&view, vcx));

    // The unscoped alt-cmd-f binding rides the Replace action to the same
    // handler.
    vcx.simulate_keystrokes("alt-cmd-f");
    vcx.run_until_parked();
    let (_, _, _, _, open, replace_mode) = search_snapshot(&view, vcx);
    assert!(
        open && replace_mode,
        "alt-cmd-f opens the overlay in replace mode"
    );
    // Paint so the reopened overlay mounts; escape then closes it through
    // the panel's own handler.
    let _ = draw(vcx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
}

#[gpui::test]
fn find_panel_focuses_the_query_field_and_navigates_matches(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let doc = "alpha beta alpha gamma alpha";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(doc.to_string(), window, cx)
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::Find);
    vcx.run_until_parked();
    // Paint once so the overlay mounts and its query field takes focus;
    // keystrokes before this frame would land in the document.
    let _ = draw(vcx);
    assert!(!editor_focused(&view, vcx), "the query field holds focus");

    // Typing goes into the overlay's query field, not the document.
    vcx.simulate_input("alpha");
    vcx.run_until_parked();
    let (query, label, ranges, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!(query, "alpha", "typed characters land in the query field");
    assert_eq!(&ranges, &[0..5, 11..16, 23..28], "all occurrences found");
    assert_eq!((label.as_str(), index), ("1/3", 0), "starts at the first");
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "the document is untouched while searching");

    // Enter walks forward, wrapping at the end; shift-enter walks back.
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let (_, label, ranges, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!((label.as_str(), index), ("2/3", 1), "enter advances");
    assert_eq!(ranges[index].start, 11, "the second occurrence is active");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let (_, label, _, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!((label.as_str(), index), ("3/3", 2));
    vcx.simulate_keystrokes("shift-enter");
    vcx.run_until_parked();
    let (_, label, _, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!(
        (label.as_str(), index),
        ("2/3", 1),
        "shift-enter steps back"
    );

    // Escape closes the overlay and returns focus to the editor.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let (_, _, _, _, open, _) = search_snapshot(&view, vcx);
    assert!(!open, "escape closes the overlay");
    assert!(editor_focused(&view, vcx), "escape refocuses the editor");
}

#[gpui::test]
fn replace_actions_edit_the_document_and_undo_in_one_step(cx: &mut TestAppContext) {
    use gpui_component::input::{ReplaceAll, ReplaceNext};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let doc = "foo bar foo\nfoo";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(doc.to_string(), window, cx)
            });
        });
    });
    let _ = draw(vcx);

    // Replace mode: the query field keeps focus, Tab reaches the replacement
    // field. Paint first so the overlay mounts, focuses its query field and
    // registers the replace actions.
    vcx.dispatch_action(tw_app::Replace);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(!editor_focused(&view, vcx), "the query field holds focus");
    vcx.simulate_input("foo");
    vcx.simulate_keystrokes("tab");
    vcx.simulate_input("baz");
    vcx.run_until_parked();
    let (query, _, ranges, _, _, replace_mode) = search_snapshot(&view, vcx);
    assert_eq!(query, "foo");
    assert_eq!(&ranges, &[0..3, 8..11, 12..15]);
    assert!(replace_mode, "the overlay is in replace mode");

    // Replace every match: the whole edit lands as one undoable transaction.
    vcx.dispatch_action(ReplaceAll);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "baz bar baz\nbaz", "replace all rewrites every match");

    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes("cmd-z");
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "replace all undoes as one step");

    // Replace-next rewrites a single occurrence per invocation; the session
    // survived the undo, so the current match is the first "foo" again.
    vcx.dispatch_action(ReplaceNext);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "baz bar foo\nfoo", "replace next rewrites one match");
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes("cmd-z");
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "replace next undoes as one step");
}

#[gpui::test]
fn search_and_replace_handle_cjk_and_case_sensitive_queries(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let doc = "你好 世界 你好\nIs is IS";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(doc.to_string(), window, cx)
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::Find);
    vcx.run_until_parked();
    // Case-sensitive query through the public search API: only exact-case
    // occurrences match, and CJK ranges cut on character boundaries.
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_search_query("你好", false, cx);
            });
        });
    });
    vcx.run_until_parked();
    let (query, label, ranges, _, _, _) = search_snapshot(&view, vcx);
    assert_eq!(query, "你好");
    assert_eq!(&ranges, &[0..6, 14..20], "CJK matches are 6 bytes each");
    assert_eq!(label, "1/2");

    // Replacing the current match moves the caret right after the inserted
    // text (0-based UTF-16 column 2 = after the two chars of 再见).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                assert!(editor.replace_current_search_match("再见", window, cx));
            });
        });
    });
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "再见 世界 你好\nIs is IS");
    let (line, character) = vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            let position = view.editor_entity().read(cx).cursor_position();
            (position.line, position.character)
        })
    });
    assert_eq!(
        (line, character),
        (0, 2),
        "the caret follows the replacement"
    );

    // One undo restores the pre-replacement text.
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes("cmd-z");
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "a single replace undoes as one step");

    // Replace all across the CJK occurrences.
    let replaced = vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.replace_all_search_matches("再见", window, cx)
            })
        })
    });
    assert_eq!(replaced, 2);
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "再见 世界 再见\nIs is IS");
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes("cmd-z");
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "replace all undoes as one step");

    // Case mode: case-sensitive matching finds only the exact-case "is",
    // case-insensitive matching finds all three spellings.
    let sensitive = vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_search_query("is", false, cx);
                editor
                    .search_session()
                    .matcher
                    .matched_ranges()
                    .as_ref()
                    .clone()
            })
        })
    });
    assert_eq!(sensitive.len(), 1, "case-sensitive query finds one match");
    assert_eq!(sensitive[0], 24..26, "case-sensitive skips Is and IS");
    let insensitive = vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_search_query("is", true, cx);
                editor
                    .search_session()
                    .matcher
                    .matched_ranges()
                    .as_ref()
                    .clone()
            })
        })
    });
    assert_eq!(
        &insensitive,
        &[21..23, 24..26, 27..29],
        "case-insensitive query finds every spelling"
    );
}

#[gpui::test]
fn template_picker_opens_from_the_menu_action_and_picks(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("template-picker-overlay").is_none());

    vcx.dispatch_action(tw_app::NewFromTemplate);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("template-picker-overlay")
        .expect("template picker overlay after NewFromTemplate");

    // Picking the first template loads it as the document and closes the
    // picker; the editor keeps the template content.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let first = &tw_app::templates::all()[0];
            let text = tw_app::templates::content(first.id).to_string();
            view.load_document(text, None, window, cx);
            view.close_template_picker_for_testing();
        });
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("template-picker-overlay").is_none(),
        "picker should close after picking"
    );
    let _ = overlay;
}

#[gpui::test]
fn template_picker_preserves_selection_after_thumbnails_arrive(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::NewFromTemplate);
    let _ = draw(vcx);
    // Move away from the first template before the background thumbnails land.
    vcx.simulate_keystrokes("down");
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    let _ = draw(vcx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    let expected = tw_app::templates::content(tw_app::templates::all()[2].id);
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        text, expected,
        "thumbnail updates must not reset the selected template"
    );
}

#[gpui::test]
fn template_picker_keyboard_navigation_keeps_selection_visible(cx: &mut TestAppContext) {
    let (_, vcx) = setup(cx);
    vcx.simulate_resize(size(px(800.), px(520.)));
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::NewFromTemplate);
    let _ = draw(vcx);
    for _ in 0..6 {
        vcx.simulate_keystrokes("down");
    }
    vcx.run_until_parked();
    let _ = draw(vcx);

    let list = vcx
        .debug_bounds("template-dialog-list")
        .expect("template list bounds");
    let row = vcx
        .debug_bounds("template-row-slides")
        .expect("selected template row bounds");
    let epsilon = px(0.5);
    assert!(
        row.origin.y >= list.origin.y - epsilon
            && row.origin.y + row.size.height <= list.origin.y + list.size.height + epsilon,
        "selected row must be scrolled into view: list={list:?}, row={row:?}"
    );
}

#[gpui::test]
fn text_color_opens_the_palette_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("color-palette-overlay").is_none());

    // The 文字颜色 command mounts the palette overlay over the workspace.
    vcx.dispatch_action(tw_app::TextColor);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("color-palette-overlay")
        .expect("color palette overlay after TextColor");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "overlay must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the palette UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_color_palette_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("color-palette-overlay").is_none(),
        "palette should close via the test hook"
    );
}

#[gpui::test]
fn toggle_bold_wraps_the_selection(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // Type a word, select it, then toggle bold through the real keybinding.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.replace("你好 world".to_string(), window, cx);
                editor.set_selections(vec![(0..6, false)], cx); // 你好 = 6 bytes
            });
        });
    });

    vcx.simulate_keystrokes("cmd-b");
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.contains("*你好* world"),
        "cmd-b should wrap the CJK selection: {text}"
    );

    // Second toggle unwraps instead of nesting.
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                // Select the inner 你好 (bytes 1..7) inside `*你好*`.
                editor.set_selections(vec![(1..7, false)], cx);
            });
        });
    });
    vcx.simulate_keystrokes("cmd-b");
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("你好 world"),
        "second cmd-b should unwrap: {text}"
    );
}

#[gpui::test]
fn heading_promote_demote_and_code_block_edit_the_document(cx: &mut TestAppContext) {
    use tw_app::{CodeBlock, HeadingDemote, HeadingPromote};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // A two-line document with the heading line selected (== 二级标题 is
    // 15 bytes).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("== 二级标题\n正文段落".to_string(), window, cx);
                editor.set_selections(vec![(0..15, false)], cx);
            });
        });
    });

    // Demote deepens the heading by one level: == becomes ===.
    vcx.dispatch_action(HeadingDemote);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("=== 二级标题\n正文段落"),
        "demote should deepen the heading: {text}"
    );

    // Promote flattens it back, one level per call.
    vcx.dispatch_action(HeadingPromote);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("== 二级标题\n正文段落"),
        "promote should flatten the heading: {text}"
    );

    // The code block command fences the covered line verbatim.
    vcx.dispatch_action(CodeBlock);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("```\n== 二级标题\n```\n正文段落"),
        "code block should fence the covered lines: {text}"
    );

    // Fences do not nest: with a fence line covered the command is a no-op.
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_selections(vec![(0..3, false)], cx); // the opening fence
            });
        });
    });
    vcx.dispatch_action(CodeBlock);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("```\n== 二级标题\n```\n正文段落"),
        "a fence-covered selection must not nest fences: {text}"
    );
}

/// Open one document through the parameterized「打开最近」action.
fn open_recent(vcx: &mut gpui::VisualTestContext, path: std::path::PathBuf) {
    vcx.dispatch_action(tw_app::OpenRecent { path });
    vcx.run_until_parked();
}

/// The workspace's recent list, read through the live entity.
fn recent_list(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> Vec<std::path::PathBuf> {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.recent_files().to_vec()))
}

/// The「打开最近」submenu as currently registered with the platform.
fn recent_submenu(menus: &[gpui::OwnedMenu]) -> gpui::OwnedMenu {
    let file_menu = menus
        .iter()
        .find(|menu| menu.name == "文件")
        .expect("file menu");
    match file_menu
        .items
        .iter()
        .find(|item| matches!(item, gpui::OwnedMenuItem::Submenu(menu) if menu.name == "打开最近"))
        .expect("打开最近 submenu")
    {
        gpui::OwnedMenuItem::Submenu(menu) => menu.clone(),
        _ => unreachable!("matched above"),
    }
}

#[gpui::test]
fn recent_files_flow_from_menu_dispatch_to_clear(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n第一个\n").unwrap();
    std::fs::write(&beta, "= beta\n第二个\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Reveal with no document and clearing an empty list are both no-ops.
    vcx.dispatch_action(tw_app::RevealInFinder);
    vcx.dispatch_action(tw_app::ClearRecentFiles);
    vcx.run_until_parked();
    assert!(
        recent_list(&view, vcx).is_empty(),
        "a fresh workspace records nothing"
    );

    // Opening a document records it in the menu's「打开最近」submenu.
    open_recent(vcx, alpha.clone());
    assert_eq!(recent_list(&view, vcx), vec![alpha.clone()]);
    let menus = vcx.update(|_, cx| cx.get_menus().expect("app menus"));
    let submenu = recent_submenu(&menus);
    let items: Vec<String> = submenu
        .items
        .iter()
        .filter_map(|item| match item {
            gpui::OwnedMenuItem::Action { name, .. } => Some(name.to_string()),
            _ => None,
        })
        .collect();
    assert!(
        items.iter().any(|name| name.contains("alpha.typ")),
        "recent submenu should list alpha.typ: {items:?}"
    );

    // Reopening the other file moves it to the top without dropping the first.
    open_recent(vcx, beta.clone());
    assert_eq!(
        recent_list(&view, vcx),
        vec![beta.clone(), alpha.clone()],
        "most recent first, deduplicated"
    );

    // Clear empties the list and the submenu keeps only the disabled clear
    // item, matching platform conventions.
    vcx.dispatch_action(tw_app::ClearRecentFiles);
    vcx.run_until_parked();
    assert!(recent_list(&view, vcx).is_empty());
}

#[gpui::test]
fn startup_prunes_missing_recent_files_and_persists(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("exists.typ");
    std::fs::write(&existing, "= 保留\n").unwrap();
    let stale = dir.path().join("prune-me-stale.typ");
    let settings_path = dir.path().join("settings.json");
    tw_app::settings::save(
        &settings_path,
        &tw_app::settings::Settings {
            recent_files: vec![stale.clone(), existing.clone()],
            ..tw_app::settings::Settings::default()
        },
    )
    .unwrap();

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
        cx.set_reduce_motion(true);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, Some(settings_path.clone()), None)
    });
    vcx.run_until_parked();

    // The stale entry is gone from the in-memory list...
    let recents = vcx.update(|_, cx| view.read_with(cx, |view, _| view.recent_files().to_vec()));
    assert_eq!(recents, vec![existing.clone()]);
    // ...and the pruned list was persisted back to disk.
    let saved = std::fs::read_to_string(&settings_path).unwrap();
    assert!(!saved.contains("prune-me-stale"), "{saved}");
    assert!(saved.contains("exists.typ"), "{saved}");
}

/// Compile output version read through the live entity, advanced once per
/// engine compile.
fn compiled_version(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> u64 {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.compiled_version()))
}

/// Draw until the compile output version reaches `at_least` (the engine
/// compiles on a real thread, so the result lands a few frames late).
fn wait_for_version(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    at_least: u64,
) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        vcx.run_until_parked();
        let version = compiled_version(view, vcx);
        if version >= at_least {
            return version;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for compile version >= {at_least}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn live_preview_pause_skips_compiles_until_refresh(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    wait_for_bounds(vcx, "page-0");
    let baseline = wait_for_version(&view, vcx, 1);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.live_preview_enabled())),
        "live preview starts on"
    );

    // Pausing keeps the status bar note up and the engine quiet while the
    // document is edited.
    vcx.dispatch_action(tw_app::ToggleLivePreview);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.live_preview_enabled())),
        "the toggle should pause live preview"
    );
    assert!(
        vcx.debug_bounds("preview-paused").is_some(),
        "a paused preview shows the status note"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        compiled_version(&view, vcx),
        baseline,
        "edits made while paused must not reach the engine"
    );

    //「重新编译」still forces one compile while the preview is paused.
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_version(&view, vcx, baseline + 1);

    // Re-enabling catches the preview up with the current text.
    vcx.dispatch_action(tw_app::ToggleLivePreview);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("preview-paused").is_none());
    wait_for_version(&view, vcx, baseline + 2);
}

#[gpui::test]
fn command_errors_use_a_notice_without_changing_compile_status(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    wait_for_bounds(vcx, "page-0");
    wait_for_version(&view, vcx, 1);
    let compile_before =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.compile_status_for_testing()));
    assert!(matches!(
        compile_before,
        tw_app::workspace::CompileStatus::Ok(_)
    ));

    vcx.dispatch_action(tw_app::ExportHtml);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.compile_status_for_testing())),
        compile_before,
        "an export error must not overwrite compile status"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((true, "HTML 导出暂未支持".to_string()))
    );
    assert!(vcx.debug_bounds("command-notice").is_some());

    vcx.executor().advance_clock(Duration::from_secs(5));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx)))
            .is_none()
    );
    assert!(vcx.debug_bounds("command-notice").is_none());
}

#[gpui::test]
fn auto_save_writes_back_the_open_document(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= alpha\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());

    // One edit, then the idle wait elapses: the file carries the edit, the
    // workspace is clean again, and the status bar notes the save.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "the edit marks the document dirty"
    );
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    let saved = std::fs::read_to_string(&doc).unwrap();
    assert!(
        saved.contains('x'),
        "auto-save should write the edit: {saved}"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "auto-save clears the dirty mark"
    );
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("auto-saved-note").is_some(),
        "the status bar notes the auto-save while it is fresh"
    );

    // With the switch off, edits stay dirty and never reach the file.
    vcx.dispatch_action(tw_app::ToggleAutoSave);
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.auto_save_enabled())),
        "the toggle should turn auto-save off"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("y".to_string(), window, cx));
        });
    });
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    let saved = std::fs::read_to_string(&doc).unwrap();
    assert!(
        !saved.contains('y'),
        "auto-save off must not write: {saved}"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
}

#[gpui::test]
fn auto_save_skips_untitled_documents(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "a document without a file is never auto-saved"
    );
}

#[gpui::test]
fn unsaved_changes_guard_close_and_quit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= original\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    // The workspace starts with one demo tab; opening goes to a second one.
    open_recent(vcx, doc.clone());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "opening a file adds a tab"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("x".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    let dirty_text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));

    // New and Open open their own tab and cannot lose the active edits, so
    // they must not ask.
    vcx.dispatch_action(tw_app::New);
    vcx.run_until_parked();
    assert!(
        !vcx.has_pending_prompt(),
        "a new tab cannot lose the active document: no prompt"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.document_text_for_testing(2, cx))),
        Some(String::new()),
        "New lands in a fresh empty tab"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        dirty_text,
        "switching back restores the dirty document untouched"
    );

    // Closing the dirty tab asks; cancel keeps it open.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.request_close_document_for_testing(1, window, cx)
        });
    });
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt(), "dirty close must ask first");
    vcx.simulate_prompt_answer("取消");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        3,
        "cancel keeps the tab open"
    );
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), "= original\n");

    // Discarding closes without writing.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.request_close_document_for_testing(1, window, cx)
        });
    });
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("不存储");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "discard closes the tab"
    );
    assert_eq!(
        std::fs::read_to_string(&doc).unwrap(),
        "= original\n",
        "discard must not write the file"
    );

    // Saving through the close prompt writes the file, then closes.
    open_recent(vcx, doc.clone());
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("y".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    let text_to_save = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.request_close_document_for_testing(2, window, cx)
        });
    });
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("存储");
    vcx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), text_to_save);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "save closes the tab after writing"
    );

    // A dirty quit asks; cancelling keeps the app and the document open.
    open_recent(vcx, doc.clone());
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("z".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::Quit);
    assert!(vcx.has_pending_prompt(), "dirty quit must ask first");
    vcx.simulate_prompt_answer("取消");
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
            .contains('z'),
        "cancelling quit must leave the app and document open"
    );
}

#[gpui::test]
fn persisted_switches_apply_at_startup(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let settings_path = dir.path().join("settings.json");
    tw_app::settings::save(
        &settings_path,
        &tw_app::settings::Settings {
            live_preview: false,
            line_numbers: false,
            soft_wrap: false,
            auto_save: false,
            ..tw_app::settings::Settings::default()
        },
    )
    .unwrap();

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
        cx.set_reduce_motion(true);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, Some(settings_path.clone()), None)
    });
    vcx.run_until_parked();
    assert!(!vcx.update(|_, cx| view.read_with(cx, |v, _| v.live_preview_enabled())));
    assert!(!vcx.update(|_, cx| view.read_with(cx, |v, _| v.line_numbers_enabled())));
    assert!(!vcx.update(|_, cx| view.read_with(cx, |v, _| v.soft_wrap_enabled())));
    assert!(!vcx.update(|_, cx| view.read_with(cx, |v, _| v.auto_save_enabled())));

    // The workspace renders normally with every switch off.
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let tree = draw(vcx);
    let (_, texts, _) = aria_facts(&tree);
    assert!(
        texts.join("\n").contains("你好，typst-writer"),
        "the editor should expose the demo document: {texts:?}"
    );
}

/// `(line_numbers, soft_wrap)` of tab `ix`, through the workspace hook.
fn view_switches(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    ix: usize,
) -> Option<(bool, bool)> {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_view_switches_for_testing(ix)))
}

/// The line-number gutter width the active editor laid out with. A code
/// editor reserves a fixed hitbox column even with the numbers hidden, so
/// the assertions compare widths: showing the numbers makes it wider.
fn active_gutter_width(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> gpui::Pixels {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            view.editor_entity().read(cx).line_number_width()
        })
    })
}

#[gpui::test]
fn view_switches_stay_per_tab(cx: &mut TestAppContext) {
    use tw_app::{ToggleLineNumbers, ToggleSoftWrap};

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Defaults: the demo tab shows the gutter and wraps.
    assert_eq!(view_switches(&view, vcx, 0), Some((true, true)));
    let _ = draw(vcx);
    let gutter_shown = active_gutter_width(&view, vcx);

    // The first toggle moves only the active tab; the persisted switches
    // that seed future tabs stay untouched.
    vcx.dispatch_action(ToggleLineNumbers);
    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    assert_eq!(view_switches(&view, vcx, 0), Some((false, false)));

    // A second tab seeds from the persisted default (still on), while the
    // first tab keeps its switched-off state.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_document_tab_for_testing("= 第二个标签\n".to_string(), None, window, cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        1
    );
    assert_eq!(view_switches(&view, vcx, 1), Some((true, true)));
    assert_eq!(view_switches(&view, vcx, 0), Some((false, false)));

    // Switching tabs brings the view state back: the demo tab's editor
    // hides the gutter again after the switch re-applies its state.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(0, window, cx));
    });
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.line_numbers_enabled())),
        "the demo tab keeps its gutter switched off"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.soft_wrap_enabled())),
        "the demo tab keeps wrap switched off"
    );
    let _ = draw(vcx);
    let gutter_hidden = active_gutter_width(&view, vcx);
    assert!(
        gutter_hidden < gutter_shown,
        "the demo tab's editor lays out without the numbers: {gutter_hidden} < {gutter_shown}"
    );

    // And the second tab shows the gutter again.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.run_until_parked();
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.line_numbers_enabled())));
    let _ = draw(vcx);
    let gutter_shown_again = active_gutter_width(&view, vcx);
    assert!(
        gutter_shown_again > gutter_hidden,
        "the second tab's editor lays out with the numbers: {gutter_shown_again} > {gutter_hidden}"
    );

    // The global shortcut only moves the active tab: toggling wrap on the
    // second tab leaves the demo tab's switches alone.
    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    assert_eq!(view_switches(&view, vcx, 1), Some((true, false)));
    assert_eq!(view_switches(&view, vcx, 0), Some((false, false)));
}

#[gpui::test]
fn view_overrides_seed_new_tabs_by_path(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();
    let settings_path = dir.path().join("settings.json");
    // alpha carries remembered switches; beta has no entry and follows the
    // global defaults.
    tw_app::settings::save(
        &settings_path,
        &tw_app::settings::Settings {
            document_view_overrides: vec![tw_app::settings::DocumentViewOverride {
                path: alpha.clone(),
                line_numbers: false,
                soft_wrap: false,
            }],
            ..tw_app::settings::Settings::default()
        },
    )
    .unwrap();

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
        cx.set_reduce_motion(true);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, Some(settings_path.clone()), None)
    });
    // Window commands need a focused element inside the workspace subtree,
    // exactly what the real app sets up after opening its window.
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.run_until_parked();

    // The stored path seeds from its override, not from the globals.
    open_recent(vcx, alpha.clone());
    assert_eq!(view_switches(&view, vcx, 1), Some((false, false)));

    // A path without an entry falls back to the global defaults.
    open_recent(vcx, beta.clone());
    assert_eq!(view_switches(&view, vcx, 2), Some((true, true)));
}

#[gpui::test]
fn toggling_a_stored_document_writes_its_view_override(cx: &mut TestAppContext) {
    use tw_app::{ToggleLineNumbers, ToggleSoftWrap};

    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= doc\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let overrides = |view: &gpui::Entity<WorkspaceView>,
                     vcx: &mut gpui::VisualTestContext|
     -> Vec<tw_app::settings::DocumentViewOverride> {
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.view_overrides_for_testing().to_vec()))
    };

    // An untitled document has no path: toggling records nothing.
    vcx.dispatch_action(ToggleLineNumbers);
    vcx.run_until_parked();
    assert!(overrides(&view, vcx).is_empty());

    // Toggling a stored document writes both switches back at the front of
    // the override list, matching the tab's new state.
    open_recent(vcx, doc.clone());
    vcx.dispatch_action(ToggleLineNumbers);
    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    assert_eq!(view_switches(&view, vcx, 1), Some((false, false)));
    let stored = overrides(&view, vcx);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].path, doc);
    assert_eq!(
        (stored[0].line_numbers, stored[0].soft_wrap),
        (false, false)
    );

    // Toggling again refreshes the entry in place instead of duplicating it.
    vcx.dispatch_action(ToggleSoftWrap);
    vcx.run_until_parked();
    let stored = overrides(&view, vcx);
    assert_eq!(stored.len(), 1);
    assert_eq!((stored[0].line_numbers, stored[0].soft_wrap), (false, true));
}

/// The editor cursor's 0-based line, read through the live entity.
fn cursor_line(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> u32 {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            view.editor_entity().read(cx).cursor_position().line
        })
    })
}

#[test]
fn outline_parses_two_levels_with_titles_and_offsets() {
    // Pure-function level: one entry per heading with its level, trimmed
    // title and the byte offset of the heading line.
    let entries = tw_app::outline::outline("= 一级标题\n正文段落\n== 二级标题\n");
    assert_eq!(entries.len(), 2, "one entry per heading: {entries:?}");
    assert_eq!(entries[0].level, 1);
    assert_eq!(entries[0].title, "一级标题");
    assert_eq!(entries[0].byte, 0);
    assert_eq!(entries[1].level, 2);
    assert_eq!(entries[1].title, "二级标题");
    // "= 一级标题\n" is 2 + 12 + 1 = 15 bytes, "正文段落\n" is 12 + 1 = 13.
    assert_eq!(entries[1].byte, 28);
}

#[gpui::test]
fn goto_line_opens_the_dialog_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("goto-line-overlay").is_none());

    // The 跳转到行 command mounts the dialog over the workspace.
    vcx.dispatch_action(tw_app::GotoLine);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("goto-line-overlay")
        .expect("goto dialog overlay after GotoLine");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "dialog must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the dialog UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_goto_dialog_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("goto-line-overlay").is_none(),
        "dialog should close via the test hook"
    );
}

#[gpui::test]
fn outline_panel_toggles_and_entry_clicks_jump_with_history(cx: &mut TestAppContext) {
    use tw_app::{CursorBack, GotoOutline};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // A two-level document: the second heading starts on line 2.
    let text = "= 一级标题\n正文段落\n== 二级标题\n";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(text.to_string(), window, cx);
                editor.set_selections(vec![(0..0, false)], cx);
            });
        });
    });
    let _ = draw(vcx);
    assert_eq!(cursor_line(&view, vcx), 0, "the cursor starts on line 0");
    assert!(vcx.debug_bounds("outline-panel").is_none());

    // The 大纲 command slides the panel in over the editor.
    vcx.dispatch_action(GotoOutline);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let panel = vcx
        .debug_bounds("outline-panel")
        .expect("outline panel after GotoOutline");
    assert!(
        panel.size.width > px(0.0),
        "panel must be laid out: {panel:?}"
    );

    // Clicking the second outline entry jumps to its heading line and
    // leaves the departure point one `back` step away.
    let entry = vcx.debug_bounds("outline-entry-1").expect("second entry");
    vcx.simulate_click(entry.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        2,
        "clicking the outline entry jumps to the heading line"
    );

    // History: the back command returns to where the jump departed from.
    vcx.dispatch_action(CursorBack);
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        0,
        "cursor back restores the pre-jump position"
    );

    // Forward returns to the heading again, completing the round trip.
    vcx.dispatch_action(tw_app::CursorForward);
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        2,
        "cursor forward re-applies the jump"
    );

    // The panel stays open across navigation and closes on the second toggle.
    assert!(vcx.debug_bounds("outline-panel").is_some());
    vcx.dispatch_action(GotoOutline);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("outline-panel").is_none(),
        "second 大纲 dispatch should hide the outline panel"
    );
}

/// The preview viewport's vertical scroll offset, read through the live
/// entity (negative when scrolled down).
fn preview_scroll_y(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> f32 {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_scroll_y()))
}

/// Move the editor caret to a byte offset of the document.
fn set_cursor_byte(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    byte: usize,
) {
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |ed, cx| {
                ed.set_selections(vec![(byte..byte, false)], cx)
            });
        });
    });
}

#[gpui::test]
fn preview_follows_the_cursor_and_respects_the_toggle(cx: &mut TestAppContext) {
    use tw_app::ToggleScrollSync;

    // Eight short pages; the heading of the last one sits far enough down
    // that following it must scroll the viewport.
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("multi.typ");
    let mut text = String::from("#set page(width: 400pt, height: 300pt, margin: 10pt)\n");
    for i in 1..=8 {
        text.push_str(&format!("= 第 {i} 页\n\n第 {i} 页的正文内容。\n"));
        if i < 8 {
            text.push_str("\n#pagebreak()\n\n");
        }
    }
    std::fs::write(&doc, &text).unwrap();
    // Caret anchors sit on body text: pure markup punctuation (like the
    // `=` that opens a heading) legitimately maps to no on-page content.
    let last_page_text = text.find("第 8 页的正文内容").unwrap();
    let second_page_text = text.find("第 2 页的正文内容").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc);
    wait_for_bounds(vcx, "page-1");
    let _ = draw(vcx);
    let before = preview_scroll_y(&view, vcx);

    // Caret onto the last page's body; once the debounce lapses the
    // preview must have scrolled down to follow it. No edit was made, so
    // the follow only consumed the compile output that was already there.
    set_cursor_byte(&view, vcx, last_page_text);
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    let after = preview_scroll_y(&view, vcx);
    let debug = vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_follow_debug()));
    assert!(
        after < before - 100.0,
        "the preview must scroll to the caret's page: {before} -> {after} (debug {debug:?})"
    );

    // With the switch off, caret moves leave the viewport where it is.
    vcx.dispatch_action(ToggleScrollSync);
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.scroll_sync_enabled())),
        "the toggle should turn scroll sync off"
    );
    set_cursor_byte(&view, vcx, second_page_text);
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        preview_scroll_y(&view, vcx),
        after,
        "scroll sync off must not follow the caret"
    );

    // Re-enabling catches up with the caret right away: it still sits near
    // the top (page 2), so the viewport travels back up.
    vcx.dispatch_action(ToggleScrollSync);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.scroll_sync_enabled())));
    let resumed = preview_scroll_y(&view, vcx);
    assert!(
        resumed > after + 100.0,
        "re-enabling must catch up with the caret near the top: {after} -> {resumed}"
    );
}

#[gpui::test]
fn preview_follow_retries_when_compile_finishes_after_the_cursor_timer(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let mut text = String::from("#set page(width: 400pt, height: 300pt, margin: 10pt)\n");
    for page in 1..=100 {
        text.push_str(&format!("= Page {page}\n\nPage {page} body content.\n"));
        if page < 100 {
            text.push_str("\n#pagebreak()\n\n");
        }
    }
    let last_page_text = text.rfind("Page 100 body content").unwrap();

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.load_document(text, None, window, cx);
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_selections(vec![(last_page_text..last_page_text, false)], cx);
            });
        });
    });

    // Let the cursor-follow timer fire before the large compile has
    // finished. Under parallel load the compile can already land inside
    // this window (then the follow legitimately scrolls), so the
    // timer-alone guard only holds while no output exists yet.
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    if compiled_version(&view, vcx) == 0 {
        assert_eq!(
            preview_scroll_y(&view, vcx),
            0.0,
            "the cursor timer alone must not scroll without compile output"
        );
    }

    wait_for_version(&view, vcx, 1);
    // The compile landing retries the follow; the scroll settles over a
    // few pump cycles under load, so poll instead of reading once.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        vcx.run_until_parked();
        let after = preview_scroll_y(&view, vcx);
        if after < -100.0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "a compile that lands after the cursor timer must still trigger follow: {after}"
        );
        std::thread::sleep(Duration::from_millis(10));
        let _ = draw(vcx);
    }
}

/// The editor viewport's authoritative vertical scroll offset (negative
/// when scrolled down), read through the live entity.
fn editor_scroll_y(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> f64 {
    vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_entity().read(cx).scroll_y_f64()))
}

/// The editor caret's byte offset, read through the live entity.
fn editor_cursor_byte(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> usize {
    vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_entity().read(cx).cursor()))
}

/// Wheel-scroll the preview pane by `dy` pixel units (negative scrolls
/// toward the later pages). The pointer is parked over the pane first so
/// the hit test routes the event there, and the offset is left clamped by
/// the paint pass.
fn wheel_preview(vcx: &mut gpui::VisualTestContext, dy: f32) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};

    let bounds = vcx
        .debug_bounds("preview-scroll")
        .expect("preview pane bounds");
    let position = point(bounds.center().x, bounds.center().y);
    vcx.simulate_mouse_move(position, None, Modifiers::default());
    let _ = draw(vcx);
    vcx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::default(),
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
}

/// An eight-page document whose late pages sit far enough down that both
/// sync directions must actually scroll their viewports. Every page is
/// filled edge to edge with body lines, so the preview viewport's center
/// always lands on rendered text: a center in heading or paragraph spacing
/// would legitimately resolve to no source position.
fn eight_page_document(path: &std::path::Path) -> String {
    const ROWS: [&str; 14] = [
        "甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸", "子", "丑", "寅", "卯",
    ];
    let mut text = String::from("#set page(width: 400pt, height: 300pt, margin: 10pt)\n");
    for i in 1..=8 {
        let last = ROWS.len() - 1;
        for (r, name) in ROWS.iter().enumerate() {
            text.push_str(&format!("第 {i} 页{name}行正文。"));
            if r < last {
                text.push_str("\\\n");
            } else {
                text.push('\n');
            }
        }
        if i < 8 {
            text.push_str("#pagebreak()\n");
        }
    }
    std::fs::write(path, &text).unwrap();
    text
}

#[gpui::test]
fn preview_scroll_reverse_syncs_the_editor_without_moving_the_caret(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("reverse.typ");
    eight_page_document(&doc);

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc);
    // The startup document compiles first with timing-dependent ordering;
    // page-7 bounds exist only once the opened eight-page output landed.
    wait_for_version(&view, vcx, 1);
    wait_for_bounds(vcx, "page-7");
    let _ = draw(vcx);

    let caret_before = editor_cursor_byte(&view, vcx);
    let editor_before = editor_scroll_y(&view, vcx);
    let preview_before = preview_scroll_y(&view, vcx);

    // Wheel the preview toward the last page: the offset must move right
    // away, while the editor stays put until the preview has settled.
    wheel_preview(vcx, -3000.0);
    let preview_after_wheel = preview_scroll_y(&view, vcx);
    assert!(
        preview_after_wheel < preview_before - 100.0,
        "the wheel must scroll the preview: {preview_before} -> {preview_after_wheel}"
    );
    assert_eq!(
        editor_scroll_y(&view, vcx),
        editor_before,
        "the editor must not move before the preview settles"
    );

    // Once the preview settles, the editor scrolls to the source line that
    // rendered at the viewport center -- viewport only, caret byte intact.
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    let editor_after = editor_scroll_y(&view, vcx);
    assert!(
        editor_after < editor_before - 10.0,
        "the settled preview must scroll the editor: {editor_before} -> {editor_after}"
    );
    assert_eq!(
        editor_cursor_byte(&view, vcx),
        caret_before,
        "the reverse follow must never move the caret"
    );

    // Anti-ping-pong guard: the reverse-driven editor scroll must not
    // schedule a forward follow that drags the preview back to the caret's
    // page. One more settle period leaves the preview where the user put it.
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        preview_scroll_y(&view, vcx),
        preview_after_wheel,
        "the reverse follow must not bounce the preview back to the caret page"
    );
}

#[gpui::test]
fn preview_reverse_sync_respects_the_toggle(cx: &mut TestAppContext) {
    use tw_app::ToggleScrollSync;

    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("reverse-toggle.typ");
    eight_page_document(&doc);

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc);
    wait_for_version(&view, vcx, 1);
    wait_for_bounds(vcx, "page-7");
    let _ = draw(vcx);

    // Sync off: wheeling still scrolls the preview, but the editor viewport
    // stays where it is even after the settle debounce lapses.
    vcx.dispatch_action(ToggleScrollSync);
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.scroll_sync_enabled())),
        "the toggle should turn scroll sync off"
    );
    let editor_before = editor_scroll_y(&view, vcx);
    wheel_preview(vcx, -600.0);
    let preview_after_wheel = preview_scroll_y(&view, vcx);
    assert!(
        preview_after_wheel < -100.0,
        "wheeling must still scroll the preview itself: {preview_after_wheel}"
    );
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        editor_scroll_y(&view, vcx),
        editor_before,
        "scroll sync off must not scroll the editor"
    );

    // Sync back on: the next wheel burst scrolls the editor again. The
    // caret keeps its byte throughout, and the preview never bounces back
    // to the caret's page within the settle window.
    vcx.dispatch_action(ToggleScrollSync);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.scroll_sync_enabled())),
        "the toggle should turn scroll sync back on"
    );
    let caret_before = editor_cursor_byte(&view, vcx);
    wheel_preview(vcx, -2400.0);
    let preview_on = preview_scroll_y(&view, vcx);
    assert!(
        preview_on < preview_after_wheel - 100.0,
        "the second burst must move the preview further down: {preview_after_wheel} -> {preview_on}"
    );
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        editor_scroll_y(&view, vcx) < editor_before - 10.0,
        "scroll sync on must scroll the editor to the preview's source"
    );
    assert_eq!(
        editor_cursor_byte(&view, vcx),
        caret_before,
        "the reverse follow must never move the caret"
    );
    vcx.executor().advance_clock(Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        preview_scroll_y(&view, vcx),
        preview_on,
        "no forward follow may bounce the preview back after the reverse scroll"
    );
}

/// End-to-end proof for PNG export, without a window: a real engine compile
/// renders page bitmaps, `export::png_bytes` encodes them, and the files
/// written to a temp directory carry the PNG signature, decode to the exact
/// page geometry, and use the documented names.
#[test]
fn png_export_writes_valid_files() {
    use std::time::Duration;

    use image::GenericImageView as _;
    use tw_typst_engine::{Engine, EngineConfig};

    const SOURCE: &str =
        "#set page(width: 100pt, height: 60pt)\nPage One\n\n#pagebreak()\n\nPage Two";
    const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

    let engine = Engine::new(EngineConfig::default()).unwrap();
    engine.submit(SOURCE.to_string());
    let output = engine.compile_blocking(Duration::from_secs(30)).unwrap();
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|d| d.severity == tw_typst_engine::Severity::Error),
        "source must compile cleanly: {:?}",
        output.diagnostics
    );
    assert_eq!(output.pages.len(), 2);

    let dir = tempfile::tempdir().unwrap();
    let total = output.pages.len();
    let mut first_bytes: Option<Vec<u8>> = None;
    for (index, page) in output.pages.iter().enumerate() {
        let bytes = tw_app::export::png_bytes(page).unwrap();
        assert_eq!(
            &bytes[..8],
            &PNG_SIGNATURE,
            "every exported page starts with the PNG signature"
        );
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!(decoded.dimensions(), (page.width_px, page.height_px));

        let path = dir
            .path()
            .join(tw_app::export::png_file_stem(None, index, total));
        std::fs::write(&path, &bytes).unwrap();
        assert!(path.is_file());
        if index == 0 {
            first_bytes = Some(bytes);
        }
    }
    assert!(dir.path().join("未命名-1.png").is_file());
    assert!(dir.path().join("未命名-2.png").is_file());

    // Optional dump for manual inspection, mirroring the engine's
    // TW_RENDER_DUMP diagnostic hook.
    if let Ok(out) = std::env::var("TW_EXPORT_DUMP")
        && let Some(bytes) = first_bytes
    {
        std::fs::write(out, bytes).unwrap();
    }
}

#[gpui::test]
fn png_export_compiles_the_current_editor_when_live_preview_is_paused(cx: &mut TestAppContext) {
    use std::time::Duration;

    use tw_typst_engine::{Engine, EngineConfig};

    const SOURCE: &str = "#set page(width: 100pt, height: 60pt)\nNew page";

    let dir = tempfile::tempdir().unwrap();
    let (view, vcx) = setup_with_root(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    wait_for_bounds(vcx, "page-0");

    vcx.dispatch_action(tw_app::ToggleLivePreview);
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(SOURCE.to_string(), window, cx)
            });
        });
    });
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.export_png_to_directory_for_testing(dir.path().to_path_buf(), window, cx);
        });
    });

    let exported = dir.path().join("未命名-1.png");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !exported.is_file() {
        vcx.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "timed out waiting for PNG export"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let engine = Engine::new(EngineConfig::default()).unwrap();
    engine.submit(SOURCE.to_string());
    let expected = engine
        .compile_blocking(Duration::from_secs(30))
        .expect("expected compile");
    assert!(
        !expected
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == tw_typst_engine::Severity::Error)
    );
    let expected_bytes = tw_app::export::png_bytes(&expected.pages[0]).unwrap();
    assert_eq!(
        std::fs::read(&exported).unwrap(),
        expected_bytes,
        "PNG export must render the current editor text, not the paused preview"
    );
}

// ---------------------------------------------------------------------------
// Insert menu (issue #7)
// ---------------------------------------------------------------------------

#[test]
fn link_snippet_and_table_skeleton_shape_their_output() {
    // The link call embeds the URL in a string literal and the display
    // text in a content block.
    assert_eq!(
        tw_app::link_dialog::link_snippet("https://typst.app", "官网"),
        "#link(\"https://typst.app\")[官网]"
    );
    // An empty display text falls back to the URL, so the link renders
    // something visible; quotes in the URL must not terminate the literal.
    assert_eq!(
        tw_app::link_dialog::link_snippet("https://typst.app", "  "),
        "#link(\"https://typst.app\")[https://typst.app]"
    );
    assert_eq!(
        tw_app::link_dialog::link_snippet("a\"b", "t"),
        "#link(\"a\\\"b\")[t]"
    );
    assert_eq!(tw_app::link_dialog::parse_link_request("   ", "x"), None);

    // The table skeleton carries the requested shape and a header row.
    let skeleton = tw_app::insert::table_skeleton(3, 2);
    assert_eq!(
        skeleton,
        "#table(\n  columns: 2,\n  rows: 3,\n  [表头 1], [表头 2],\n  [ ], [ ],\n  [ ], [ ],\n)"
    );
    let big = tw_app::insert::table_skeleton(4, 5);
    assert_eq!(
        big.matches("[表头").count(),
        5,
        "one header cell per column"
    );
    assert_eq!(
        big.matches("[ ]").count(),
        15,
        "three data rows times five columns"
    );
}

#[gpui::test]
fn inline_math_inserts_snippet_and_parks_the_cursor_inside(cx: &mut TestAppContext) {
    use tw_app::InlineMath;
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("正文".to_string(), window, cx);
                editor.set_selections(vec![(0..0, false)], cx);
            });
        });
    });

    vcx.dispatch_action(InlineMath);
    vcx.run_until_parked();
    let (text, selection) = vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            let text = view.editor_text(cx);
            let selection = view
                .editor_entity()
                .read(cx)
                .selections()
                .first()
                .map(|(range, _)| range.clone())
                .expect("a selection");
            (text, selection)
        })
    });
    assert!(
        text.starts_with("$$正文"),
        "行内公式 should insert the snippet at the caret: {text}"
    );
    assert_eq!(
        selection,
        1..1,
        "the cursor must sit between the dollars, not after the snippet"
    );
}

#[gpui::test]
fn insert_menu_snippet_actions_edit_the_document(cx: &mut TestAppContext) {
    use tw_app::{BlockMath, InsertHorizontalRule, InsertOutline};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("A".to_string(), window, cx);
                editor.set_selections(vec![(1..1, false)], cx);
            });
        });
    });

    // Each snippet lands at the caret. Block math parks the caret inside
    // the block, so the other two snippets go to the end of the document
    // first, the way a user would place it.
    vcx.dispatch_action(InsertOutline);
    vcx.run_until_parked();
    vcx.dispatch_action(InsertHorizontalRule);
    vcx.run_until_parked();
    let length = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx).len()));
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_selections(vec![(length..length, false)], cx);
            });
        });
    });
    vcx.dispatch_action(BlockMath);
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        text, "A#outline(depth: 3)#line(length: 100%)$ \n \n$",
        "outline, horizontal rule and block math insert at the caret: {text}"
    );
    assert!(
        !text.contains('|'),
        "no cursor marker may leak into the document: {text}"
    );
}

#[gpui::test]
fn toolbar_math_button_dispatches_block_math_at_the_caret(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("A".to_string(), window, cx);
                editor.set_selections(vec![(1..1, false)], cx);
            });
        });
    });

    let math_button = vcx.debug_bounds("btn-math").expect("toolbar math button");
    vcx.simulate_click(math_button.center(), Modifiers::none());
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("A$ \n"),
        "the toolbar button must insert the block math skeleton at the caret: {text}"
    );
}

#[gpui::test]
fn insert_link_opens_the_dialog_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("link-dialog-overlay").is_none());

    // The 链接… command mounts the link dialog over the workspace.
    vcx.dispatch_action(tw_app::InsertLink);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("link-dialog-overlay")
        .expect("link dialog overlay after InsertLink");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "dialog must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the dialog UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_link_dialog_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("link-dialog-overlay").is_none(),
        "dialog should close via the test hook"
    );
}

#[gpui::test]
fn insert_link_uses_the_edited_display_text_for_a_selection(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("旧文字".to_string(), window, cx);
                editor.set_selections(vec![(0..9, false)], cx);
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::InsertLink);
    let _ = draw(vcx);
    vcx.simulate_input("https://example.com");
    let text_input = vcx
        .debug_bounds("link-text-input")
        .expect("link text input");
    vcx.simulate_click(text_input.center(), Modifiers::none());
    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input("新文字");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "#link(\"https://example.com\")[新文字]");
}

#[gpui::test]
fn modal_dialog_blocks_background_actions_and_other_dialogs(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("abc".to_string(), window, cx);
                editor.set_selections(vec![(0..3, false)], cx);
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::InsertLink);
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("link-dialog-overlay").is_some());
    let before = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));

    vcx.dispatch_action(tw_app::ToggleBold);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        before,
        "formatting shortcuts must not edit the document behind a modal"
    );

    vcx.dispatch_action(tw_app::GotoLine);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("goto-line-overlay").is_none(),
        "a second modal must not stack over the first"
    );
    assert!(vcx.debug_bounds("link-dialog-overlay").is_some());

    vcx.dispatch_action(tw_app::New);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        before,
        "file actions must not replace the document behind a modal"
    );
    assert!(vcx.debug_bounds("link-dialog-overlay").is_some());

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("link-dialog-overlay").is_none());
    assert!(editor_focused(&view, vcx));
}

#[gpui::test]
fn stale_image_copy_cannot_modify_a_switched_document(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc_a = dir.path().join("a.typ");
    let doc_b = dir.path().join("b.typ");
    std::fs::write(&doc_a, "= A\n").unwrap();
    std::fs::write(&doc_b, "= B\n").unwrap();
    let destination = dir.path().join("assets/pic.png");

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc_a.clone());
    let old_generation =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_generation_for_testing()));

    open_recent(vcx, doc_b.clone());
    let before = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish_image_insert_for_testing(
                old_generation,
                &doc_a,
                destination.clone(),
                window,
                cx,
            );
        });
    });
    let after_stale = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        after_stale, before,
        "a copy started for an old document must not edit the new one"
    );

    let current_generation =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_generation_for_testing()));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish_image_insert_for_testing(
                current_generation,
                &doc_b,
                destination,
                window,
                cx,
            );
        });
    });
    let after_current = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        after_current.contains("#image(\"assets/pic.png\""),
        "the active document still accepts its completed image copy: {after_current}"
    );
}

#[gpui::test]
fn insert_table_opens_the_dialog_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("table-dialog-overlay").is_none());

    // The 表格… command mounts the table dialog over the workspace.
    vcx.dispatch_action(tw_app::InsertTable);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("table-dialog-overlay")
        .expect("table dialog overlay after InsertTable");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "dialog must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the dialog UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_table_dialog_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("table-dialog-overlay").is_none(),
        "dialog should close via the test hook"
    );
}

/// Poll a view predicate until it holds, so external compile-thread events
/// (which the parked executor cannot flush) still land. Mirrors the polling
/// style of `wait_for_version`.
fn wait_until(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    what: &str,
    predicate: impl Fn(&WorkspaceView) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        vcx.run_until_parked();
        let satisfied = vcx.update(|_, cx| view.read_with(cx, |view, _| predicate(view)));
        if satisfied {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn document_text(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    ix: usize,
) -> String {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            view.document_text_for_testing(ix, cx).unwrap_or_default()
        })
    })
}

/// Two tabs must be fully independent worlds: editing one neither touches
/// the other's buffer nor its dirty mark, and every tab carries its own
/// undo history.
#[gpui::test]
fn two_tabs_keep_buffers_undo_and_dirty_marks_independent(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        3,
        "the demo tab plus the two opened documents"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2
    );
    assert_eq!(document_text(&view, vcx, 1), "= alpha\n");
    assert_eq!(document_text(&view, vcx, 2), "= beta\n");

    // Edit beta: only beta's dirty mark flips.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("X".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(1))),
        Some(false),
        "alpha stays clean while beta is edited"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(2))),
        Some(true)
    );
    assert_eq!(document_text(&view, vcx, 1), "= alpha\n");

    // Undo in beta: its own history reverts it, alpha still untouched.
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes("cmd-z");
    vcx.run_until_parked();
    assert_eq!(
        document_text(&view, vcx, 2),
        "= beta\n",
        "undo reverts beta"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(2))),
        Some(false),
        "undo clears beta's dirty mark again"
    );

    // Edit alpha in its own tab, then return to beta: both keep their state.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("Y".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(2, window, cx));
    });
    vcx.run_until_parked();
    assert_eq!(document_text(&view, vcx, 1), "Y= alpha\n");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(1))),
        Some(true)
    );
    assert_eq!(document_text(&view, vcx, 2), "= beta\n");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(2))),
        Some(false)
    );
}

/// Opening the same path again must not duplicate a tab: the existing one
/// is focused instead.
#[gpui::test]
fn opening_the_same_path_twice_reuses_one_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    let labels = vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_labels_for_testing()));
    assert!(labels.contains(&"alpha.typ".to_string()), "{labels:?}");

    open_recent(vcx, alpha.clone());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "the second open reuses the tab"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        1,
        "the existing tab is focused"
    );
}

/// The tab strip renders one tab per document and its clicks move the whole
/// active-document context: preview pages, compile diagnostics and the
/// status-bar statistics all follow the selected tab.
#[gpui::test]
fn tab_strip_switch_moves_preview_and_status_to_the_active_document(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    // Alpha compiles to a single clean page; beta fails on a missing import.
    std::fs::write(&alpha, "= 单页\n正文内容\n").unwrap();
    std::fs::write(&beta, "#include \"no-such-part.typ\"\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    // The demo tab is there before anything is opened.
    assert!(vcx.debug_bounds("doc-tab-0").is_some(), "demo tab renders");

    open_recent(vcx, alpha.clone());
    wait_until(&view, vcx, "alpha compile", |view| {
        matches!(
            view.compile_status_for_testing(),
            tw_app::workspace::CompileStatus::Ok(_)
        )
    });
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        1,
        "the preview shows the active document's pages"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.engine_error_count_for_testing())),
        0
    );
    let alpha_stats =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_document_stats_for_testing()));

    open_recent(vcx, beta.clone());
    wait_until(&view, vcx, "beta compile failure", |view| {
        view.engine_error_count_for_testing() > 0
    });
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        0,
        "a failed compile leaves the preview empty for this tab"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_document_stats_for_testing()))
            != alpha_stats,
        "the status bar reports the active tab's statistics"
    );

    // Switch back to alpha: pages, errors and stats follow the tab.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    wait_until(&view, vcx, "alpha recompile after the switch", |view| {
        matches!(
            view.compile_status_for_testing(),
            tw_app::workspace::CompileStatus::Ok(_)
        )
    });
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        1
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.engine_error_count_for_testing())),
        0
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_document_stats_for_testing())),
        alpha_stats
    );

    // And forward to beta again: the failure context comes back with it.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(2, window, cx));
    });
    wait_until(&view, vcx, "beta recompile after the switch", |view| {
        view.engine_error_count_for_testing() > 0
    });
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        0
    );

    // Clicking the tab strip itself moves the context like the test hook.
    let _ = draw(vcx);
    let alpha_tab = vcx.debug_bounds("doc-tab-1").expect("alpha tab bounds");
    vcx.simulate_click(alpha_tab.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        1,
        "clicking a tab selects it"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_text(cx))),
        "= 单页\n正文内容\n"
    );

    // The close button on the clean beta tab closes it without a prompt.
    let beta_close = vcx
        .debug_bounds("close-tab-2")
        .expect("close button bounds");
    vcx.simulate_click(beta_close.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(!vcx.has_pending_prompt(), "closing a clean tab never asks");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "the close button removes the tab"
    );
}

/// Pinning the preview entry decouples the preview from the active tab:
/// editing another tab must not drag the preview away from the pinned
/// document, an imported file's edit must reflect through the shadow
/// buffer, and unpinning hands the preview back to the active tab.
#[gpui::test]
fn pinned_entry_keeps_the_preview_on_the_pinned_document(cx: &mut TestAppContext) {
    use tw_app::PinPreviewEntry;
    let dir = tempfile::tempdir().unwrap();
    // The entry renders its own two pages plus whatever the imported file
    // contributes, so the entry's page count tracks the other file's edits.
    // The imported file carries a pagebreak; deleting it on its own tab
    // shrinks the pinned preview by exactly one page.
    let other_src =
        "#set page(width: 400pt, height: 300pt, margin: 10pt)\n一页\n\n#pagebreak()\n\n二页\n";
    let entry = dir.path().join("entry.typ");
    let other = dir.path().join("other.typ");
    std::fs::write(&entry, "#set page(width: 400pt, height: 300pt, margin: 10pt)\n第一页\n\n#pagebreak()\n\n第二页\n\n#include \"other.typ\"\n").unwrap();
    std::fs::write(&other, other_src).unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, entry.clone());
    wait_until(&view, vcx, "the entry compiles to four pages", |view| {
        view.preview_page_count_for_testing() == 4
    });
    open_recent(vcx, other.clone());
    wait_until(&view, vcx, "the other tab compiles to two pages", |view| {
        view.preview_page_count_for_testing() == 2
    });

    // Pin the entry. Tab 0 is the startup untitled document, so the entry
    // opened first lives on tab 1 and the other file on tab 2.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.dispatch_action(PinPreviewEntry);
    wait_until(
        &view,
        vcx,
        "the pinned entry recompiles to four pages",
        |view| view.preview_page_count_for_testing() == 4,
    );

    // Delete the pagebreak on the imported file's own tab through a real
    // keystroke (programmatic set_value suppresses change events): the
    // pinned preview must pick the edit up through the shadow buffer and
    // shrink to three pages, even though the active tab is not the entry.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(2, window, cx));
    });
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                let start = other_src.find("#pagebreak").unwrap();
                let end = start + "#pagebreak()\n\n".len();
                editor.set_selections(vec![(start..end, false)], cx);
            });
        });
    });
    let _ = draw(vcx);
    vcx.simulate_keystrokes("backspace");
    wait_until(
        &view,
        vcx,
        "the pinned preview reflects the import edit",
        |view| view.preview_page_count_for_testing() == 3,
    );

    // Unpin: the preview hands back to the active document (one page now).
    vcx.dispatch_action(tw_app::UnpinPreviewEntry);
    wait_until(
        &view,
        vcx,
        "the preview follows the active tab again",
        |view| view.preview_page_count_for_testing() == 1,
    );
}

/// The 关闭标签 command (cmd-w) closes the active tab through the same
/// guarded path as the close button.
#[gpui::test]
fn close_command_closes_the_active_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        1
    );
    vcx.dispatch_action(tw_app::Close);
    vcx.run_until_parked();
    assert!(
        !vcx.has_pending_prompt(),
        "a clean document closes without asking"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        1,
        "the command closed the active tab"
    );
}

/// The directory tree sidebar: toggling, clicking a file to open it in a
/// tab, lazy folder expansion, and highlight / dirty-dot sync with the
/// active tab.
#[gpui::test]
fn tree_panel_toggles_from_the_menu_shortcut(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("tree-panel").is_none());

    vcx.simulate_keystrokes(&toggle_shortcut('t'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("tree-panel").is_some(),
        "the shortcut opens the directory tree"
    );

    vcx.simulate_keystrokes(&toggle_shortcut('t'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("tree-panel").is_none(),
        "the shortcut closes the directory tree"
    );
}

/// The tree is a real column, not a layer over the editor: opening it
/// pushes the editor pane aside so the gutter and the line starts stay
/// readable instead of being covered.
#[gpui::test]
fn tree_panel_pushes_the_editor_instead_of_covering_it(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let before = vcx.debug_bounds("editor-pane").expect("editor pane bounds");

    open_tree_panel(&view, vcx);

    let column = vcx
        .debug_bounds("tree-column")
        .expect("the tree renders as a column");
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    // The pane starts where the column ends: adjacent, never overlapping.
    assert!(
        (editor.left() - column.right()).abs() < px(2.0),
        "the editor pane must sit beside the tree column: column {:?}, editor {:?}",
        column,
        editor
    );
    assert!(
        editor.left() > before.left() + px(100.0),
        "opening the tree must move the editor aside: {:?} -> {:?}",
        before,
        editor
    );
    assert!(
        editor.size.width < before.size.width,
        "the editor gives up width to the tree column"
    );
}

fn open_tree_panel(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) {
    let toggle = vcx.debug_bounds("btn-tree").expect("tree toolbar button");
    vcx.simulate_click(toggle.center(), Modifiers::none());
    vcx.run_until_parked();
    wait_for_bounds(vcx, "tree-panel");
    let _ = view;
}

#[gpui::test]
fn tree_click_opens_the_file_in_a_tab_and_reuses_existing_tabs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    // Opening alpha roots the tree at the document's folder.
    open_recent(vcx, alpha.clone());
    open_tree_panel(&view, vcx);

    let beta_row = vcx.debug_bounds("tree-item-beta.typ").expect("beta row");
    vcx.simulate_click(beta_row.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "the clicked file opens in a new, active tab"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= beta\n",
        "the new tab shows the clicked file's content"
    );
    let beta_path = beta.to_string_lossy().into_owned();
    assert_eq!(
        vcx.update(|_, cx| {
            view.read_with(cx, |view, cx| view.tree_selected_path_for_testing(cx))
        }),
        Some(beta_path.clone()),
        "the tree highlights the opened file"
    );

    // Clicking the same row again reuses the open tab.
    let beta_row = vcx.debug_bounds("tree-item-beta.typ").expect("beta row");
    vcx.simulate_click(beta_row.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        3,
        "no duplicate tab appears"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "the existing tab is focused"
    );
}

#[gpui::test]
fn tree_lazy_expand_reads_a_folder_only_when_clicked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let nested = dir.path().join("sub/nested.typ");
    std::fs::write(&nested, "= nested\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_tree_panel(&view, vcx);

    let visible =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()));
    assert_eq!(visible.len(), 2, "root level only before expanding");
    assert!(
        !visible.iter().any(|path| path.ends_with("nested.typ")),
        "lazy: nested entries stay unread"
    );

    // Expanding the folder lists its children.
    let sub_row = vcx.debug_bounds("tree-item-sub").expect("sub folder row");
    vcx.simulate_click(sub_row.center(), Modifiers::none());
    vcx.run_until_parked();
    let nested_row = vcx
        .debug_bounds("tree-item-nested.typ")
        .expect("nested row");
    let visible =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()));
    assert!(visible.iter().any(|path| path.ends_with("nested.typ")));

    // Clicking the nested file opens it with its content.
    vcx.simulate_click(nested_row.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= nested\n",
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2
    );
}

#[gpui::test]
fn tree_highlight_and_dirty_dot_follow_the_active_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    open_tree_panel(&view, vcx);

    let selected = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.tree_selected_path_for_testing(cx)))
    };
    assert_eq!(
        selected(&view, vcx),
        Some(beta.to_string_lossy().into_owned()),
        "the tree highlights the active tab"
    );

    // Editing beta marks its row with the unsaved dot; alpha stays clean.
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes("X");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("tree-dirty-beta.typ").is_some());
    assert!(vcx.debug_bounds("tree-dirty-alpha.typ").is_none());

    // Switching tabs moves the highlight, and beta keeps its dot.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx))
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        selected(&view, vcx),
        Some(alpha.to_string_lossy().into_owned()),
        "the highlight follows the tab switch"
    );
    assert!(vcx.debug_bounds("tree-dirty-beta.typ").is_some());
    assert!(vcx.debug_bounds("tree-dirty-alpha.typ").is_none());
}

/// Two documents in different directories: the entry at the project root,
/// a chapter in a subdirectory. Without a pin the tree root follows the
/// active tab; with the entry pinned the root holds at the pinned folder
/// across tab switches, and unpinning hands it back to the active
/// document's folder.
#[gpui::test]
fn tree_root_follows_the_pinned_entry_across_directories(cx: &mut TestAppContext) {
    use tw_app::{PinPreviewEntry, UnpinPreviewEntry};
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.typ");
    std::fs::create_dir(dir.path().join("chapters")).unwrap();
    let chapter = dir.path().join("chapters/ch3.typ");
    std::fs::write(&main, "= main\n正文\n").unwrap();
    std::fs::write(&chapter, "= 第三章\n正文\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, main.clone());
    open_tree_panel(&view, vcx);
    let visible = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
    };
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("main.typ")),
        "without a pin the tree roots at the document's folder"
    );

    // Opening the chapter moves the root into the subdirectory.
    open_recent(vcx, chapter.clone());
    let _ = draw(vcx);
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("ch3.typ")),
        "without a pin the root follows the active document"
    );

    // Pinning main (tab 1; tab 0 is the startup untitled document)
    // re-roots the tree at main's folder and holds it there while the
    // chapter tab is on screen.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.dispatch_action(PinPreviewEntry);
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(2, window, cx));
    });
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    // The chapter lives inside the pinned root, so it shows as a revealed
    // descendant; the root level itself must carry main.typ and the
    // chapters folder, not the chapter file alone.
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the pin holds the tree root at the entry's folder: {shown:?}"
    );
    assert!(
        shown.iter().any(|path| path.ends_with("chapters")),
        "the root level lists the chapter's folder, not its contents alone: {shown:?}"
    );

    // Unpinning hands the root back to the active document's folder.
    vcx.dispatch_action(UnpinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("ch3.typ")),
        "after unpinning the root is the active document's folder: {shown:?}"
    );
    assert!(
        !shown.iter().any(|path| path.ends_with("main.typ")),
        "main.typ only shows while the pin holds the root above it: {shown:?}"
    );
}

/// Closing the pinned document's tab keeps the pin (its compile artifacts
/// move into the workspace slots); the tree root must stay at the pinned
/// folder instead of following the tab the close promoted.
#[gpui::test]
fn tree_root_stays_with_the_pin_after_its_tab_closes(cx: &mut TestAppContext) {
    use tw_app::PinPreviewEntry;
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.typ");
    std::fs::create_dir(dir.path().join("chapters")).unwrap();
    let chapter = dir.path().join("chapters/ch3.typ");
    std::fs::write(&main, "= main\n正文\n").unwrap();
    std::fs::write(&chapter, "= 第三章\n正文\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, main.clone());
    open_recent(vcx, chapter.clone());
    open_tree_panel(&view, vcx);

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.dispatch_action(PinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);

    // Closing the clean pinned tab promotes the chapter tab; the pin
    // survives and the root stays at the pinned folder.
    vcx.dispatch_action(tw_app::Close);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_entry_for_testing())),
        Some(main.clone()),
        "closing the tab must not drop the pin"
    );
    let shown =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()));
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the root stays at the pinned folder after its tab closes: {shown:?}"
    );
    assert!(
        shown.iter().any(|path| path.ends_with("chapters")),
        "the root level still lists the chapter's folder: {shown:?}"
    );
}

/// A hand-pinned tree root (「固定目录树根…」) outranks everything: it
/// holds across tab switches and even while the preview entry is pinned
/// elsewhere. Unpinning hands the root to the pinned entry's folder, and
/// dropping that pin too falls back to the active document's folder.
#[gpui::test]
fn tree_root_holds_the_manual_pin_across_tabs_and_preview_pins(cx: &mut TestAppContext) {
    use tw_app::{PinPreviewEntry, UnpinPreviewEntry, UnpinTreeRoot};
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("entry")).unwrap();
    let main = dir.path().join("entry/main.typ");
    std::fs::write(&main, "= main\n").unwrap();
    std::fs::create_dir(dir.path().join("other")).unwrap();
    let side = dir.path().join("other/side.typ");
    std::fs::write(&side, "= side\n").unwrap();
    let entry_dir = dir.path().join("entry");

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, main.clone());
    open_recent(vcx, side.clone());
    open_tree_panel(&view, vcx);
    let _ = draw(vcx);
    let visible = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
    };
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("side.typ")),
        "without a pin the tree roots at the active document's folder"
    );

    // Pinning the tree root to the entry folder by hand re-roots the tree
    // right away, above the active document.
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.pin_tree_root_for_testing(entry_dir.clone(), cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        Some(entry_dir.clone())
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the manual pin roots the tree at the chosen folder: {shown:?}"
    );
    assert!(
        !shown.iter().any(|path| path.ends_with("side.typ")),
        "the other folder no longer feeds the tree: {shown:?}"
    );
    assert!(
        vcx.debug_bounds("tree-unpin").is_some(),
        "unpin button shows"
    );

    // Switching back to the side tab must not drag the root along: the
    // manual pin outranks the active document.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(2, window, cx))
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the manual pin holds across tab switches: {shown:?}"
    );

    // Even pinning the preview entry to the side document cannot move the
    // root: the manual pin sits above it in the priority chain.
    vcx.dispatch_action(PinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_entry_for_testing())),
        Some(side.clone()),
        "the preview entry pin took hold"
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the manual pin outranks the pinned entry: {shown:?}"
    );

    // Switch to main so the fallback after unpinning is distinguishable:
    // the active document (main) and the pinned entry (side) then root in
    // different folders.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx))
    });
    let _ = draw(vcx);

    // Unpinning the tree root falls back to the pinned entry's folder, not
    // the active document's.
    vcx.dispatch_action(UnpinTreeRoot);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        None
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("side.typ")),
        "after unpinning, the pinned entry's folder roots the tree: {shown:?}"
    );
    assert!(
        !shown.iter().any(|path| path.ends_with("main.typ")),
        "the active document must not win while the entry pin holds: {shown:?}"
    );
    assert!(
        vcx.debug_bounds("tree-unpin").is_none(),
        "unpin button hides"
    );

    // Dropping the entry pin too falls back to the active document.
    vcx.dispatch_action(UnpinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "with no pin left, the active document's folder roots the tree: {shown:?}"
    );
}

/// The「固定目录树根…」command drives a directory chooser: the chosen
/// folder pins the tree (with the unpin button appearing in the header) and
/// canceling leaves everything untouched. The header button unpins.
#[gpui::test]
fn pin_tree_root_command_roots_the_tree_at_the_chosen_folder(cx: &mut TestAppContext) {
    use tw_app::PinTreeRoot;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("entry")).unwrap();
    let main = dir.path().join("entry/main.typ");
    std::fs::write(&main, "= main\n").unwrap();
    std::fs::create_dir(dir.path().join("other")).unwrap();
    let side = dir.path().join("other/side.typ");
    std::fs::write(&side, "= side\n").unwrap();
    let entry_dir = dir.path().join("entry");

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, side.clone());
    open_tree_panel(&view, vcx);
    let _ = draw(vcx);
    let visible = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
    };
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("side.typ")),
        "the tree starts at the active document's folder"
    );

    // The command asks for exactly one directory and pins the choice.
    vcx.dispatch_action(PinTreeRoot);
    vcx.simulate_path_prompt_response(|options| {
        assert!(
            options.directories && !options.files && !options.multiple,
            "the pin command asks for one directory"
        );
        Some(vec![entry_dir.clone()])
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        Some(entry_dir.clone()),
        "the chosen folder is pinned"
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the tree re-roots at the chosen folder: {shown:?}"
    );
    assert!(
        vcx.debug_bounds("tree-unpin").is_some(),
        "unpin button shows"
    );

    // Canceling the chooser changes nothing.
    vcx.dispatch_action(PinTreeRoot);
    vcx.simulate_path_prompt_response(|_| None);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        Some(entry_dir.clone()),
        "a canceled dialog keeps the pin"
    );

    // The header button drops the pin through the same path as the command.
    let unpin = vcx.debug_bounds("tree-unpin").expect("unpin button");
    vcx.simulate_click(unpin.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        None,
        "the header button unpins"
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("side.typ")),
        "the tree falls back to the active document's folder: {shown:?}"
    );
}

/// Draw until the external-change note appears (or the deadline passes):
/// the detection re-stats the disk when a compile lands, so the note shows
/// up one engine round-trip after「重新编译」.
fn wait_for_external_note(vcx: &mut gpui::VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        vcx.run_until_parked();
        let _ = draw(vcx);
        if vcx.debug_bounds("external-change").is_some() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the external-change note"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn external_change_note_appears_and_one_click_reload_restores_disk_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("external-change").is_none(),
        "no note before an outside write"
    );

    // Another program rewrites the file; the next compile landing is the
    // production moment where the disk is re-statted.
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    assert!(
        vcx.debug_bounds("external-keep").is_none(),
        "a clean document offers reload only"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "the note must not dirty a clean document"
    );

    // One click reloads the disk text through the per-document replace
    // path, which also recompiles.
    let baseline = vcx.update(|_, cx| view.read_with(cx, |view, _| view.compiled_version()));
    let reload = vcx.debug_bounds("external-reload").expect("reload button");
    vcx.simulate_click(reload.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= v2 external\n",
        "reload pulls the disk content into the editor"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "a reloaded document is clean"
    );
    assert!(
        vcx.debug_bounds("external-change").is_none(),
        "the note clears once the disk text is loaded"
    );
    wait_for_version(&view, vcx, baseline + 1);

    // The note stays quiet while the disk matches the new snapshot.
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_version(&view, vcx, baseline + 2);
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("external-change").is_none());
}

#[gpui::test]
fn external_change_with_local_edits_confirms_before_discarding(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");

    // A local edit plus an outside rewrite: the conflict case.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    assert!(
        vcx.debug_bounds("external-keep").is_some(),
        "the dirty case offers the keep-my-version escape hatch"
    );

    // Reload asks first; cancelling keeps both the edits and the note.
    let reload = vcx.debug_bounds("external-reload").expect("reload button");
    vcx.simulate_click(reload.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt(), "a dirty reload must confirm");
    vcx.simulate_prompt_answer("取消");
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
            .starts_with("x"),
        "cancel keeps the unsaved edit"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("external-change").is_some(),
        "cancel leaves the note up"
    );

    // Confirming discards the edits and loads the disk text.
    let reload = vcx.debug_bounds("external-reload").expect("reload button");
    vcx.simulate_click(reload.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("重新加载");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= v2 external\n",
        "confirming reload replaces the buffer with the disk text"
    );
    assert!(!vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("external-change").is_none());
}

#[gpui::test]
fn keep_my_version_silences_the_note_and_updates_the_snapshot(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.external_changed_for_testing(1)))
            == Some(true),
        "the active tab carries the notice"
    );

    // Keep mine: the buffer is untouched, the note clears and the snapshot
    // moves to the disk's current state.
    let keep = vcx.debug_bounds("external-keep").expect("keep button");
    vcx.simulate_click(keep.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
            .starts_with("x"),
        "keep-my-version must not touch the buffer"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.external_changed_for_testing(1)))
            == Some(false),
        "keep-my-version clears the notice"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));

    // The same disk content must not re-notify on later compiles.
    let baseline = vcx.update(|_, cx| view.read_with(cx, |view, _| view.compiled_version()));
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_version(&view, vcx, baseline + 1);
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("external-change").is_none());

    // A fresh outside write re-notifies against the new baseline.
    std::fs::write(&doc, "= v3 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
}

#[gpui::test]
fn auto_save_waits_while_an_external_change_is_pending(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");

    // Local edit + outside rewrite: auto-save must not silently decide the
    // conflict while the note is up.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&doc).unwrap(),
        "= v2 external\n",
        "auto-save must not overwrite the external content"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));

    // Keeping my version settles the conflict; auto-save then writes the
    // local text back as usual.
    let keep = vcx.debug_bounds("external-keep").expect("keep button");
    vcx.simulate_click(keep.center(), Modifiers::none());
    vcx.run_until_parked();
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    let saved = std::fs::read_to_string(&doc).unwrap();
    assert!(
        saved.starts_with("x"),
        "auto-save resumes after the decision: {saved}"
    );
    assert!(vcx.debug_bounds("external-change").is_none());
}

/// The「分屏」toggle: the secondary group appears beside the primary one,
/// starts on a document the primary group is not showing, edits in both
/// groups stay independent (buffers, undo and dirty marks), and collapsing
/// via the group's close button restores the single group without losing
/// either document's state.
#[gpui::test]
fn split_view_shows_two_documents_and_edits_independently(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());

    // The split starts closed; the secondary pane does not exist.
    assert!(!vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())));
    assert!(vcx.debug_bounds("editor-pane-secondary").is_none());

    // cmd-\ opens the split through the real keybinding.
    let split_key = if cfg!(target_os = "macos") {
        "cmd-\\"
    } else {
        "ctrl-\\"
    };
    vcx.simulate_keystrokes(split_key);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())),
        "the keybinding opens the split"
    );
    assert!(
        vcx.debug_bounds("editor-pane-secondary").is_some(),
        "the secondary group renders"
    );

    // Tab 2 (beta) is active in the primary group, so the secondary group
    // starts on a different document (the demo tab or alpha).
    let (primary, secondary) = vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            (
                view.active_tab_for_testing(),
                view.secondary_active_for_testing(),
            )
        })
    });
    assert_ne!(
        Some(primary),
        secondary,
        "the two groups never show one document: primary={primary}, secondary={secondary:?}"
    );
    let secondary = secondary.expect("a second document is open");

    // Editing one group never touches the other's buffer or dirty mark.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let editor = view
                .document_editor_for_testing(primary)
                .expect("primary doc");
            editor.update(cx, |ed, cx| ed.insert("P".to_string(), window, cx));
        });
    });
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let editor = view
                .document_editor_for_testing(secondary)
                .expect("secondary doc");
            editor.update(cx, |ed, cx| ed.insert("S".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    let primary_text = document_text(&view, vcx, primary);
    let secondary_text = document_text(&view, vcx, secondary);
    assert!(
        primary_text.starts_with("P"),
        "primary edit landed: {primary_text}"
    );
    assert!(
        secondary_text.starts_with("S"),
        "secondary edit landed independently: {secondary_text}"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(primary)))
            == Some(true),
        "the primary group's document carries its own dirty mark"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(secondary)))
            == Some(true),
        "the secondary group's document carries its own dirty mark"
    );

    // The group's own close button collapses the split; both documents
    // keep their edited buffers.
    let close = vcx
        .debug_bounds("close-secondary-pane")
        .expect("collapse button");
    vcx.simulate_click(close.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())),
        "the collapse button closes the split"
    );
    assert!(
        vcx.debug_bounds("editor-pane-secondary").is_none(),
        "the secondary pane is gone after collapsing"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
            .is_none()
    );
    assert_eq!(document_text(&view, vcx, primary), primary_text);
    assert_eq!(document_text(&view, vcx, secondary), secondary_text);
    assert!(
        vcx.debug_bounds("editor-pane").is_some(),
        "the single group remains usable"
    );
    assert!(vcx.debug_bounds("preview-pane").is_some());

    // Reopening the split works again.
    vcx.simulate_keystrokes(split_key);
    vcx.run_until_parked();
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())));
}

/// Focus drives the entry-following surfaces: clicking into the secondary
/// group moves the preview and the status bar onto its document, and a
/// pinned entry outranks the focus -- the preview stays on the pinned
/// document no matter which group holds the focus.
#[gpui::test]
fn split_focus_switch_drives_preview_and_respects_the_pin(cx: &mut TestAppContext) {
    use tw_app::PinPreviewEntry;

    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= 单页\n正文内容\n").unwrap();
    eight_page_document(&beta);

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    wait_until(&view, vcx, "beta compiles to eight pages", |view| {
        view.preview_page_count_for_testing() == 8
    });

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    let _ = draw(vcx);
    // The primary group holds beta; the secondary group shows another
    // document, and the focus is still with the primary group.
    assert!(!vcx.update(|_, cx| {
        view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
    }));
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        8,
        "with the focus on the primary group the preview follows it"
    );

    // Press into the secondary group's editor: it becomes the focused
    // group, and the preview moves onto its document.
    let secondary_pane = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    vcx.simulate_click(
        point(
            secondary_pane.center().x,
            secondary_pane.origin.y + px(200.0),
        ),
        Modifiers::none(),
    );
    vcx.run_until_parked();
    assert!(
        vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "pressing into the secondary group focuses it"
    );
    // The demo document (one page) sits on tab 0 and starts in the
    // secondary group; its untitled buffer cannot pin, so move the group
    // onto alpha (tab 1) through its own tab strip before pinning.
    let alpha_tab = vcx
        .debug_bounds("secondary-tab-1")
        .expect("alpha tab bounds");
    vcx.simulate_click(alpha_tab.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(1),
        "the secondary group's tab strip switched to alpha"
    );
    wait_until(
        &view,
        vcx,
        "the preview follows the focused group",
        |view| view.preview_page_count_for_testing() == 1,
    );
    let focused_pages =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing()));
    let focused_stats =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_document_stats_for_testing()));
    let secondary = vcx
        .update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
        .expect("the secondary group shows a document");
    let secondary_stats = vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            view.document_stats_for_testing(secondary)
                .expect("secondary document stats")
        })
    });
    assert_eq!(
        focused_stats, secondary_stats,
        "the status bar reports the focused group's document"
    );

    // Pin the focused (secondary) document, then switch focus back to the
    // primary group: the preview must stay on the pinned entry.
    vcx.dispatch_action(PinPreviewEntry);
    wait_until(&view, vcx, "the pin registers", |view| {
        view.pinned_entry_for_testing().is_some()
    });
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        focused_pages,
        "the pinned entry is the document the preview already showed"
    );
    let pinned_pages = focused_pages;

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_primary_pane_for_testing(window, cx)
        });
    });
    vcx.run_until_parked();
    assert!(!vcx.update(|_, cx| {
        view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
    }));
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        pinned_pages,
        "the pinned entry outranks the focused group"
    );

    // Unpinning hands the preview to the focused (primary) group's
    // document again: beta's eight pages.
    vcx.dispatch_action(tw_app::UnpinPreviewEntry);
    wait_until(&view, vcx, "the preview returns to beta", |view| {
        view.preview_page_count_for_testing() == 8
    });
}

/// The two groups draw from one document pool: switching the primary group
/// onto the document the secondary group shows swaps the pointers, closing
/// the focused group's document (cmd-w) closes exactly that one, and the
/// secondary group's tab strip drives its own pointer without resetting
/// the primary group.
#[gpui::test]
fn split_tab_and_close_chains_stay_on_their_group(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    // documents: 0 = demo, 1 = alpha, 2 = beta (active).

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    vcx.run_until_parked();
    let secondary = vcx
        .update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
        .expect("the secondary group starts on a document");
    assert_ne!(secondary, 2);

    // The secondary group's own tab strip moves only its pointer: the
    // primary group's active tab stays put.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.switch_secondary_tab_for_testing(0, window, cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(0),
        "the secondary group switched tabs"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "the primary group was not reset"
    );
    assert!(
        vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "switching the secondary tab focuses it"
    );
    assert_eq!(
        document_text(&view, vcx, 0),
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "the entry surfaces follow the secondary group's document"
    );

    // Clicking the left group's tab that the right group shows swaps the
    // pointers instead of duplicating one editor.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(0, window, cx));
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(2),
        "the previous primary document moved to the secondary group"
    );

    // cmd-w closes the focused group's document only. Hand the focus back
    // to the secondary group (showing beta); the primary group keeps alpha.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_secondary_pane_for_testing(window, cx)
        });
    });
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::Close);
    vcx.run_until_parked();
    assert!(
        !vcx.has_pending_prompt(),
        "a clean document closes without asking"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "the focused group's document is gone"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view
            .document_text_for_testing(1, cx)
            .as_deref()
            == Some("= alpha\n"))),
        "the primary group's document survived"
    );

    // Collapsing the split after the pool shrank still works and leaves a
    // usable single group.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(false, window, cx)
        });
    });
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
            .is_none()
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0,
        "the primary group's context survived the close and collapse"
    );
    assert_eq!(
        document_text(&view, vcx, 1),
        "= alpha\n",
        "no state was lost across the split lifecycle"
    );
}
