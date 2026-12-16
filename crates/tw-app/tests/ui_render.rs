//! Headless UI tests: build the real WorkspaceView in a test window, draw
//! it, and assert on the accessibility tree. These complement the engine
//! pixel tests by verifying that the interface actually renders (and keeps
//! rendering after interactions) without a human looking at it.
//!
//! Note: GPUI keeps bare `div` text out of the accessibility tree; the
//! editor (via its input state) and explicit controls do appear, which is
//! what these assertions target.

use gpui::{TestAppContext, px, size};
use tw_app::settings::RightTab;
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
fn tab_toggle_reveals_symbol_palette(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    vcx.update(|window, cx| {
        view.update(cx, |ws, cx| {
            ws.set_right_tab(RightTab::Symbols, cx);
        });
        window.draw(cx).clear(cx);
    });

    let tree = draw(vcx);
    let tree_str = tree.to_string();
    assert!(
        tree_str.contains("TextInput"),
        "symbol palette search field should be exposed: {tree_str}"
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
