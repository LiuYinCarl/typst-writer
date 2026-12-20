//! Preview footer drag to flip the preview's side: the full gesture chain
//! (lift, hover claim, half-area highlight, release decision) and the
//! isolation from the tab drag system.

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use tw_app::settings::PreviewSide;

use super::*;

/// The full gesture: lifting the preview footer with no slot hovered yet,
/// hovering the editor half claims it (with its half-area highlight), and
/// releasing there flips `preview_side` so the layout follows; dragging
/// back restores the original side; releasing over the preview's own half
/// cancels.
#[gpui::test]
fn pane_flip_gesture_moves_the_preview_between_sides(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    let _ = draw(vcx);

    // The default layout: preview on the right, editor on the left.
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_side_for_testing())),
        PreviewSide::Right
    );
    let preview_initial = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    let editor_initial = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    assert!(
        preview_initial.origin.x > editor_initial.origin.x,
        "the preview starts on the right: preview {preview_initial:?}, editor {editor_initial:?}"
    );

    // Press the footer away from its buttons and move past the drag
    // threshold: the handle lifts, with no slot hovered yet.
    let footer = vcx
        .debug_bounds("preview-footer")
        .expect("preview footer bounds");
    let grab = point(
        footer.origin.x + footer.size.width * 0.45,
        footer.center().y,
    );
    vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    let _ = draw(vcx);
    vcx.simulate_mouse_move(
        point(grab.x + px(6.0), grab.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        Some(None),
        "the flip drag lifted with no slot hovered yet"
    );
    // The other drag system stays out: a footer drag never starts a tab
    // drag.
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_drag_for_testing())),
        None,
        "a footer drag must not start a tab drag"
    );
    assert!(vcx.debug_bounds("pane-flip-highlight-editor").is_none());
    assert!(vcx.debug_bounds("pane-flip-highlight-preview").is_none());

    // Move over the editor half: it claims the hover and paints its
    // half-area highlight.
    let editor_target = point(
        editor_initial.center().x,
        editor_initial.origin.y + editor_initial.size.height * 0.4,
    );
    vcx.simulate_mouse_move(editor_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        Some(Some(false)),
        "the editor slot claims the hover"
    );
    assert!(
        vcx.debug_bounds("pane-flip-highlight-editor").is_some(),
        "the editor half shows the drop highlight"
    );
    assert!(vcx.debug_bounds("pane-flip-highlight-preview").is_none());

    // Release over the editor half: the side flips, the layout swaps, and
    // the drag state clears with the highlight.
    vcx.simulate_mouse_up(editor_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_side_for_testing())),
        PreviewSide::Left,
        "the release flips the preview to the editor's side"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        None,
        "the release clears the drag state"
    );
    assert!(vcx.debug_bounds("pane-flip-highlight-editor").is_none());
    let preview_flipped = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    let editor_flipped = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    assert!(
        preview_flipped.origin.x < editor_flipped.origin.x,
        "the layout follows the flip: preview {preview_flipped:?}, editor {editor_flipped:?}"
    );

    // Drag the footer (now on the left) over the editor half (now on the
    // right): the flip restores the original side.
    let footer = vcx
        .debug_bounds("preview-footer")
        .expect("preview footer bounds");
    let grab = point(
        footer.origin.x + footer.size.width * 0.45,
        footer.center().y,
    );
    vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    let _ = draw(vcx);
    vcx.simulate_mouse_move(
        point(grab.x + px(6.0), grab.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let editor_target = point(
        editor_flipped.center().x,
        editor_flipped.origin.y + editor_flipped.size.height * 0.4,
    );
    vcx.simulate_mouse_move(editor_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        Some(Some(false)),
        "the editor slot claims the hover on the way back"
    );
    vcx.simulate_mouse_up(editor_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_side_for_testing())),
        PreviewSide::Right,
        "the second flip restores the original side"
    );
    let preview_restored = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    assert!(
        (preview_restored.origin.x - preview_initial.origin.x).abs() < px(2.0),
        "the layout is back where it started: {preview_restored:?} vs {preview_initial:?}"
    );

    // Releasing over the preview's own half is a cancellation: its
    // highlight shows while hovered, but the side stays and only the drag
    // state clears.
    let footer = vcx
        .debug_bounds("preview-footer")
        .expect("preview footer bounds");
    let grab = point(
        footer.origin.x + footer.size.width * 0.45,
        footer.center().y,
    );
    vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    let _ = draw(vcx);
    vcx.simulate_mouse_move(
        point(grab.x + px(6.0), grab.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let preview_target = point(
        preview_restored.center().x,
        preview_restored.origin.y + preview_restored.size.height * 0.4,
    );
    vcx.simulate_mouse_move(preview_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        Some(Some(true)),
        "the preview slot claims the hover on its own half"
    );
    assert!(
        vcx.debug_bounds("pane-flip-highlight-preview").is_some(),
        "the preview half shows its own highlight"
    );
    vcx.simulate_mouse_up(preview_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_side_for_testing())),
        PreviewSide::Right,
        "a same-half release changes nothing"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        None,
        "the cancellation clears the drag state"
    );
    assert!(vcx.debug_bounds("pane-flip-highlight-preview").is_none());

    // A plain press-release without movement leaves the side alone, so the
    // footer's own buttons keep working after drags.
    let footer = vcx
        .debug_bounds("preview-footer")
        .expect("preview footer bounds");
    vcx.simulate_click(footer.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_side_for_testing())),
        PreviewSide::Right,
        "a click without movement is not a flip"
    );
}

/// A release over a surface that is neither slot (the directory tree)
/// cancels: the hover stays empty, no highlight shows, and the side is
/// untouched.
#[gpui::test]
fn pane_flip_release_outside_both_slots_cancels(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_tree_panel(&view, vcx);
    let _ = draw(vcx);

    let footer = vcx
        .debug_bounds("preview-footer")
        .expect("preview footer bounds");
    let grab = point(
        footer.origin.x + footer.size.width * 0.45,
        footer.center().y,
    );
    vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    let _ = draw(vcx);
    vcx.simulate_mouse_move(
        point(grab.x + px(6.0), grab.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let tree = vcx.debug_bounds("tree-panel").expect("tree panel bounds");
    vcx.simulate_mouse_move(tree.center(), MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        Some(None),
        "a move over the tree claims no slot"
    );
    assert!(vcx.debug_bounds("pane-flip-highlight-editor").is_none());
    assert!(vcx.debug_bounds("pane-flip-highlight-preview").is_none());

    vcx.simulate_mouse_up(tree.center(), MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_side_for_testing())),
        PreviewSide::Right,
        "a release outside both slots changes nothing"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pane_flip_for_testing())),
        None,
        "the release clears the drag state"
    );
}

/// After the flip, the preview's own footer controls keep working: the
/// zoom stepper still resets the preview zoom, and the layout side stays.
#[gpui::test]
fn pane_flip_leaves_the_footer_controls_working(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    let _ = draw(vcx);

    let preview_out = vcx
        .debug_bounds("preview-zoom-out")
        .expect("preview zoom-out control");
    vcx.simulate_click(preview_out.center(), Modifiers::none());
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels()))
            .1,
        0.9,
        "the zoom stepper works before any drag"
    );

    // A drag that starts on the footer and ends over the editor half must
    // not disturb the footer's own controls.
    let footer = vcx
        .debug_bounds("preview-footer")
        .expect("preview footer bounds");
    let grab = point(
        footer.origin.x + footer.size.width * 0.45,
        footer.center().y,
    );
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    let editor_target = point(
        editor.center().x,
        editor.origin.y + editor.size.height * 0.4,
    );
    vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    let _ = draw(vcx);
    vcx.simulate_mouse_move(
        point(grab.x + px(6.0), grab.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    vcx.simulate_mouse_move(editor_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_mouse_up(editor_target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_side_for_testing())),
        PreviewSide::Left
    );

    let preview_out = vcx
        .debug_bounds("preview-zoom-out")
        .expect("preview zoom-out control");
    vcx.simulate_click(preview_out.center(), Modifiers::none());
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.zoom_levels()))
            .1,
        0.8,
        "the zoom stepper works after the flip"
    );
}
