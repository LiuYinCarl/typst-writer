//! Pane visibility switches: the editor and preview panes toggle
//! independently from the toolbar buttons, the pane footers and the view
//! menu, with the「至少一个面板可见」invariant, and the single-pane
//! layouts filling the window width without a divider.

use gpui::{Modifiers, TestAppContext, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

/// `(editor_visible, preview_visible)` through the workspace hook.
fn pane_visibility(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> (bool, bool) {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_visibility_for_testing()))
}

/// Whether the 视图 menu's item `label` currently reports checked.
fn view_menu_item_checked(vcx: &mut gpui::VisualTestContext, label: &str) -> bool {
    vcx.update(|_, cx| {
        let menus = cx.get_menus().expect("app menus");
        let view_menu = menus
            .iter()
            .find(|menu| menu.name == "视图")
            .expect("视图 menu");
        view_menu
            .items
            .iter()
            .find_map(|item| match item {
                gpui::OwnedMenuItem::Action { name, checked, .. } if name == label => {
                    Some(*checked)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{label} menu item missing"))
    })
}

/// Click the toolbar toggle named `selector`.
fn click_button(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = vcx.debug_bounds(selector).unwrap_or_else(|| {
        panic!("{selector} is on screen");
    });
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
fn toolbar_buttons_toggle_their_panes_round_trip(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("editor-pane").is_some());
    assert!(vcx.debug_bounds("preview-pane").is_some());

    // The editor button folds the editor away and brings it back.
    click_button(vcx, "btn-editor-toggle");
    assert!(vcx.debug_bounds("editor-pane").is_none());
    assert!(vcx.debug_bounds("preview-pane").is_some());
    click_button(vcx, "btn-editor-toggle");
    assert!(vcx.debug_bounds("editor-pane").is_some());

    // The preview button does the same for the preview.
    click_button(vcx, "btn-preview-toggle");
    assert!(vcx.debug_bounds("preview-pane").is_none());
    assert!(vcx.debug_bounds("editor-pane").is_some());
    click_button(vcx, "btn-preview-toggle");
    assert!(vcx.debug_bounds("preview-pane").is_some());
}

/// Windows turns the title bar's `WindowControlArea::Drag` stretch into a
/// caption hit-test region: everything inside it starts a window move
/// instead of receiving clicks. The toolbar buttons and the caption
/// buttons must therefore sit outside that stretch, not inside it.
#[gpui::test]
fn title_bar_toolbar_sits_outside_the_window_drag_region(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let drag = vcx
        .debug_bounds("title-bar-drag")
        .expect("title bar drag region");
    let toolbar = vcx
        .debug_bounds("title-toolbar")
        .expect("title bar toolbar");
    assert!(
        drag.right() <= toolbar.left() + px(0.5),
        "the drag region must stop before the toolbar: drag {drag:?}, toolbar {toolbar:?}"
    );
    for selector in [
        "btn-side",
        "btn-symbols",
        "btn-editor-toggle",
        "btn-preview-toggle",
        "btn-tree",
        "btn-math",
        "btn-diag",
        "btn-pdf",
    ] {
        let button = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is on screen"));
        assert!(
            button.left() >= drag.right() - px(0.5),
            "{selector} must sit outside the window drag hit-test region: \
             drag {drag:?}, button {button:?}"
        );
        assert!(
            button.left() >= toolbar.left() - px(0.5)
                && button.right() <= toolbar.right() + px(0.5),
            "{selector} belongs to the toolbar: toolbar {toolbar:?}, button {button:?}"
        );
    }

    // The caption buttons exist where the system does not paint them, and
    // share the same guarantee: never inside the drag stretch.
    if !cfg!(target_os = "macos") {
        let controls = vcx
            .debug_bounds("window-controls")
            .expect("window controls on screen");
        assert!(
            controls.left() >= toolbar.right() - px(0.5),
            "the caption buttons sit after the toolbar: toolbar {toolbar:?}, controls {controls:?}"
        );
        for selector in ["titlebar-minimize", "titlebar-maximize", "titlebar-close"] {
            let button = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is on screen"));
            assert!(
                button.left() >= drag.right() - px(0.5),
                "{selector} must sit outside the window drag hit-test region: \
                 drag {drag:?}, button {button:?}"
            );
        }
    }
}

#[gpui::test]
fn hiding_the_last_visible_pane_is_rejected_with_a_notice(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // With the preview hidden, hiding the editor would leave nothing on
    // screen: rejected, state unchanged, and the notice explains why.
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    assert_eq!(pane_visibility(&view, vcx), (true, false));
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        pane_visibility(&view, vcx),
        (true, false),
        "the last visible pane must stay"
    );
    assert!(vcx.debug_bounds("editor-pane").is_some());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((true, "至少保留一个面板".to_string()))
    );
    assert!(vcx.debug_bounds("command-notice").is_some());

    // Once the preview is back, hiding the editor is allowed.
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    assert_eq!(pane_visibility(&view, vcx), (true, true));
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(pane_visibility(&view, vcx), (false, true));

    // And now the preview is the last pane: hiding it is rejected too.
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        pane_visibility(&view, vcx),
        (false, true),
        "the preview cannot hide while it is the only pane"
    );
    assert!(vcx.debug_bounds("preview-pane").is_some());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((true, "至少保留一个面板".to_string()))
    );
}

#[gpui::test]
fn editor_only_layout_fills_the_width_without_a_divider(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    close_tree_panel(&view, vcx);

    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let editor = vcx
        .debug_bounds("editor-pane")
        .expect("editor pane fills alone");
    assert!(
        (editor.size.width - px(1200.)).abs() < px(2.0),
        "the editor takes the whole width: {editor:?}"
    );
    assert!(
        editor.left() < px(2.0),
        "the editor starts at the window's left edge: {editor:?}"
    );
    assert!(vcx.debug_bounds("preview-pane").is_none());
    assert!(
        vcx.debug_bounds("main-split-container").is_none(),
        "a single pane has no split, hence no divider"
    );

    // Back to both panes: the resizable split container returns.
    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("main-split-container").is_some());
    assert!(vcx.debug_bounds("preview-pane").is_some());
}

#[gpui::test]
fn preview_only_layout_keeps_the_tree_and_fills_the_rest(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    wait_for_bounds(vcx, "page-0");

    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    // The tree is anchored at the window root, independent of the editor
    // pane: it stays in the leftmost slot, and the preview fills the rest.
    let tree = vcx
        .debug_bounds("tree-panel")
        .expect("tree stays in preview-only");
    let preview = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane fills beside the tree");
    assert!(
        vcx.debug_bounds("editor-pane").is_none(),
        "the editor pane is hidden"
    );
    assert!(
        vcx.debug_bounds("main-split-container").is_none(),
        "a single pane has no split, hence no divider"
    );
    assert!(
        (tree.size.width + preview.size.width - px(1200.)).abs() < px(4.0),
        "tree and preview share the width: tree {tree:?}, preview {preview:?}"
    );
    assert!(
        (preview.left() - tree.right()).abs() < px(2.0),
        "the preview starts at the tree's right edge: tree {tree:?}, preview {preview:?}"
    );
    wait_for_bounds(vcx, "page-0");

    // Showing the editor again restores the dual layout with the tree.
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("editor-pane").is_some());
    assert!(vcx.debug_bounds("preview-pane").is_some());
    assert!(vcx.debug_bounds("tree-panel").is_some());
}

#[gpui::test]
fn tree_bottom_strip_button_collapses_the_tree(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    // The tree ships open; the strip sits at its bottom edge.
    let panel = wait_for_bounds(vcx, "tree-panel");
    let strip_button = vcx
        .debug_bounds("tree-collapse")
        .expect("collapse strip button");
    assert!(
        strip_button.bottom() <= panel.bottom() + px(1.0)
            && strip_button.top() >= panel.bottom() - px(30.0),
        "the strip button sits in the panel's bottom strip: panel {panel:?}, button {strip_button:?}"
    );

    click_button(vcx, "tree-collapse");
    assert!(
        vcx.debug_bounds("tree-panel").is_none(),
        "the strip button folds the tree"
    );

    // The toolbar button brings it back, as before.
    click_button(vcx, "btn-tree");
    assert!(vcx.debug_bounds("tree-panel").is_some());
}

#[gpui::test]
fn footer_buttons_hide_their_own_pane(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // The preview footer's quick button folds the preview away.
    click_button(vcx, "preview-hide");
    assert!(vcx.debug_bounds("preview-pane").is_none());
    assert_eq!(pane_visibility(&view, vcx), (true, false));

    // With the preview gone, the editor footer's button hits the invariant.
    click_button(vcx, "editor-hide");
    assert_eq!(
        pane_visibility(&view, vcx),
        (true, false),
        "the footer button cannot hide the last pane"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((true, "至少保留一个面板".to_string()))
    );

    // Preview back in, the editor footer's button now works.
    click_button(vcx, "btn-preview-toggle");
    assert!(vcx.debug_bounds("preview-pane").is_some());
    click_button(vcx, "editor-hide");
    assert!(vcx.debug_bounds("editor-pane").is_none());
    assert_eq!(pane_visibility(&view, vcx), (false, true));
}

#[gpui::test]
fn view_menu_items_report_pane_visibility(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(view_menu_item_checked(vcx, "显示编辑器"));
    assert!(view_menu_item_checked(vcx, "显示预览"));

    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    assert!(view_menu_item_checked(vcx, "显示编辑器"));
    assert!(!view_menu_item_checked(vcx, "显示预览"));

    // A rejected hide leaves the checkmark untouched: the state did not
    // change, so the menu rebuild reports the same visibility.
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    assert!(view_menu_item_checked(vcx, "显示编辑器"));
    assert!(!view_menu_item_checked(vcx, "显示预览"));

    vcx.dispatch_action(tw_app::TogglePreviewPane);
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::ToggleEditorPane);
    vcx.run_until_parked();
    assert!(!view_menu_item_checked(vcx, "显示编辑器"));
    assert!(view_menu_item_checked(vcx, "显示预览"));
}

/// The tree's reopen entry lives in the footer's bottom-left corner while
/// the tree is collapsed — the same corner the collapse button occupies
/// when the tree is open — so both states operate from the same spot and
/// nobody has to reach for the title bar.
#[gpui::test]
fn collapsed_tree_reopens_from_the_footer_corner(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Collapse the tree through its in-column button, then close it for
    // good: the reopen entry must appear in the footer corner.
    click_button(vcx, "tree-collapse");
    let _ = draw(vcx);
    click_button(vcx, "tree-reopen");
    vcx.run_until_parked();
    let _ = draw(vcx);
    wait_for_bounds(vcx, "tree-panel");
}
