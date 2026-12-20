//! Split slot refill: whatever the「拖分隔条 × 垂直分屏切换 ↔ 水平 × 预览换边
//! × 面板显隐」sequence, the two resizable slots must always tile the main
//! split area edge to edge — no gap left at the window's far edge, no
//! overlap, and both slots starting exactly where the tree column ends.

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};

use super::*;

/// Tolerance for adjacent-edge comparisons; layout rounds to whole pixels
/// and borders sit on the seam.
const SEAM: gpui::Pixels = px(2.0);

/// The dual-pane fill contract in one check: the panes' horizontal spans
/// (deduplicated, so stacked groups sharing one slot count once) must tile
/// the split container exactly — the first starts at the container's left
/// edge, every span ends where the next begins, and the last reaches the
/// container's right edge. That forbids the right-edge gap, a left gap,
/// and overlaps, whatever the direction, the preview side and the split.
fn assert_slots_fill(vcx: &mut gpui::VisualTestContext, step: &str) {
    let container = vcx
        .debug_bounds("main-split-container")
        .unwrap_or_else(|| panic!("{step}: the split container is mounted"));
    let editor = vcx
        .debug_bounds("editor-pane")
        .unwrap_or_else(|| panic!("{step}: editor pane bounds"));
    let preview = vcx
        .debug_bounds("preview-pane")
        .unwrap_or_else(|| panic!("{step}: preview pane bounds"));
    let secondary = vcx.debug_bounds("editor-pane-secondary");

    let mut spans: Vec<(gpui::Pixels, gpui::Pixels)> = vec![
        (editor.left(), editor.right()),
        (preview.left(), preview.right()),
    ];
    if let Some(pane) = secondary {
        spans.push((pane.left(), pane.right()));
    }
    spans.sort();
    spans.dedup_by(|a, b| (a.0 - b.0).abs() < SEAM && (a.1 - b.1).abs() < SEAM);

    let message = format!(
        "{step}: spans {spans:?}, editor {editor:?}, secondary {secondary:?}, preview {preview:?}, container {container:?}"
    );
    assert!(
        (spans[0].0 - container.left()).abs() < SEAM,
        "the first span starts at the container's left edge: {message}"
    );
    for pair in spans.windows(2) {
        assert!(
            (pair[0].1 - pair[1].0).abs() < SEAM,
            "spans must tile without gap or overlap: {message}"
        );
    }
    let last = spans.last().expect("at least two spans");
    assert!(
        (last.1 - container.right()).abs() < SEAM,
        "the slots must fill the container width (right-edge gap {}px): {message}",
        (container.right() - last.1).abs()
    );
}

/// The single-pane contract: the surviving surface (the whole editor group
/// row when the split is open, so both groups together) fills the main area
/// from the tree column's edge (or the window's left edge when the tree is
/// closed) to the window's right edge, with no split container left behind.
fn assert_single_pane_fills(vcx: &mut gpui::VisualTestContext, step: &str) {
    assert!(
        vcx.debug_bounds("main-split-container").is_none(),
        "{step}: a single pane has no split container"
    );
    let panes = [
        vcx.debug_bounds("editor-pane"),
        vcx.debug_bounds("editor-pane-secondary"),
        vcx.debug_bounds("preview-pane"),
    ];
    let mut lefts = Vec::new();
    let mut rights = Vec::new();
    for pane in panes.into_iter().flatten() {
        lefts.push(pane.left());
        rights.push(pane.right());
    }
    assert!(
        !lefts.is_empty(),
        "{step}: one pane survives the visibility switch"
    );
    let left = lefts
        .iter()
        .copied()
        .fold(gpui::Pixels::MAX, |acc, value| acc.min(value));
    let right = rights
        .iter()
        .copied()
        .fold(gpui::Pixels::MIN, |acc, value| acc.max(value));
    let area_left = vcx
        .debug_bounds("tree-column")
        .map(|tree| tree.right())
        .unwrap_or_else(|| px(0.0));
    assert!(
        (left - area_left).abs() < SEAM && right > px(1398.0),
        "{step}: the surviving surface spans the main area: left {left:?}, right {right:?}"
    );
}

/// One step of the sequence: dispatch `action`, park, and settle a frame.
fn step(vcx: &mut gpui::VisualTestContext, action: impl gpui::Action) {
    vcx.dispatch_action(action);
    vcx.run_until_parked();
    let _ = draw(vcx);
}

/// Drag the divider between the two slots by `dx` pixels, the way a user
/// shapes the split before switching direction or flipping the preview.
fn drag_divider(vcx: &mut gpui::VisualTestContext, dx: f32) {
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    let preview = vcx
        .debug_bounds("preview-pane")
        .expect("preview pane bounds");
    let (left, _) = if editor.left() < preview.left() {
        (editor, preview)
    } else {
        (preview, editor)
    };
    let divider = left.right() - px(1.0);
    let y = editor.origin.y + editor.size.height / 2.0;
    vcx.simulate_mouse_down(point(divider, y), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(
        point(divider + px(dx / 2.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_move(
        point(divider + px(dx), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.simulate_mouse_up(
        point(divider + px(dx), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let _ = draw(vcx);
}

/// The window-level fill contract: whatever the drag / direction / side /
/// visibility sequence, the split slots never leave a gap at the window's
/// right edge, and a single pane always takes the whole width.
#[gpui::test]
fn slots_refill_after_drag_direction_side_and_visibility_changes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    let _ = draw(vcx);

    // Baseline dual layout fills.
    assert_slots_fill(vcx, "baseline");

    // The secondary editor group opens: the first slot now carries both
    // groups, the shape the direction flips act on.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_slots_fill(vcx, "split open");

    // The user shapes the split by hand first.
    drag_divider(vcx, 80.0);
    assert_slots_fill(vcx, "after drag");

    // Direction toggles with the preview on the right.
    step(vcx, tw_app::SplitVertical);
    assert_slots_fill(vcx, "vertical");
    step(vcx, tw_app::SplitHorizontal);
    assert_slots_fill(vcx, "horizontal again");

    // Preview flips sides while the split direction flips back and forth.
    step(vcx, tw_app::TogglePreviewSide);
    assert_slots_fill(vcx, "preview left, horizontal");
    step(vcx, tw_app::SplitVertical);
    assert_slots_fill(vcx, "vertical, preview left");
    step(vcx, tw_app::TogglePreviewSide);
    assert_slots_fill(vcx, "vertical, preview right");
    step(vcx, tw_app::SplitHorizontal);
    assert_slots_fill(vcx, "horizontal, preview right");
    step(vcx, tw_app::SplitVertical);
    assert_slots_fill(vcx, "vertical once more");
    step(vcx, tw_app::SplitHorizontal);
    assert_slots_fill(vcx, "horizontal once more");

    // Pane visibility round trips through the split states: a single pane
    // takes the whole width, and the dual split refills when both return.
    type Phase = (&'static str, fn(&mut gpui::VisualTestContext));
    let phases: &[Phase] = &[
        ("hide preview", |vcx| step(vcx, tw_app::TogglePreviewPane)),
        ("show preview", |vcx| step(vcx, tw_app::TogglePreviewPane)),
        ("hide editor", |vcx| step(vcx, tw_app::ToggleEditorPane)),
        ("show editor", |vcx| step(vcx, tw_app::ToggleEditorPane)),
        ("flip side", |vcx| step(vcx, tw_app::TogglePreviewSide)),
        ("hide preview again", |vcx| {
            step(vcx, tw_app::TogglePreviewPane)
        }),
        ("hide editor over it", |vcx| {
            step(vcx, tw_app::ToggleEditorPane)
        }),
        ("editor back", |vcx| step(vcx, tw_app::ToggleEditorPane)),
        ("preview back", |vcx| step(vcx, tw_app::TogglePreviewPane)),
    ];
    for (phase, action) in phases {
        action(vcx);
        if vcx.debug_bounds("main-split-container").is_some() {
            assert_slots_fill(vcx, phase);
        } else {
            assert_single_pane_fills(vcx, phase);
        }
    }

    // And after everything, a fresh drag still works on refilled slots.
    drag_divider(vcx, -60.0);
    assert_slots_fill(vcx, "final drag");

    // Closing the split hands the whole slot back to the primary group.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(false, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_slots_fill(vcx, "split closed");
}
