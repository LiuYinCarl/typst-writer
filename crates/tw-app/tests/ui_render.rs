//! Headless UI tests: build the real WorkspaceView in a test window, draw
//! it, and assert on the accessibility tree. These complement the engine
//! pixel tests by verifying that the interface actually renders (and keeps
//! rendering after interactions) without a human looking at it.
//!
//! Note: GPUI keeps bare `div` text out of the accessibility tree; the
//! editor (via its input state) and explicit controls do appear, which is
//! what these assertions target.

use std::time::{Duration, Instant};

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use tw_app::workspace::WorkspaceView;

fn setup(cx: &mut TestAppContext) -> (gpui::Entity<WorkspaceView>, &mut gpui::VisualTestContext) {
    // WorkspaceView owns real background threads (compiler and tinymist event
    // pumps), so this test intentionally mixes GPUI's test scheduler with
    // external-thread wakeups.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
    });
    cx.add_window_view(|window, cx| WorkspaceView::new(window, cx, None))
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
    // The toolbar exposes its four actions as buttons.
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
    let drawer = vcx.debug_bounds("symbols-drawer").expect("symbol drawer");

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
        drawer.origin.y >= editor.origin.y + px(29.0)
            && drawer.origin.y + drawer.size.height
                <= editor.origin.y + editor.size.height + px(0.5)
            && drawer.size.height > px(200.0),
        "symbol drawer must fill the editor content area: editor={editor:?}, drawer={drawer:?}"
    );
    assert!(
        drawer.size.width <= px(360.5),
        "symbol drawer should stay a compact side drawer: {drawer:?}"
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
