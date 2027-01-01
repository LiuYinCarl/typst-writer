//! Exploratory probe: find the trigger of the resizable-slot gap.
//!
//! Diagnostic output is the point of this probe, so print and eprintln are
//! allowed file-wide despite the workspace clippy bans.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

const SEAM: gpui::Pixels = px(2.0);

fn check_fill(vcx: &mut gpui::VisualTestContext, step: &str) -> Result<(), String> {
    let container = vcx
        .debug_bounds("main-split-container")
        .ok_or("no container")?;
    let editor = vcx.debug_bounds("editor-pane").ok_or("no editor")?;
    let preview = vcx.debug_bounds("preview-pane").ok_or("no preview")?;
    let secondary = vcx.debug_bounds("editor-pane-secondary");

    let mut spans = vec![
        (editor.left(), editor.right()),
        (preview.left(), preview.right()),
    ];
    if let Some(pane) = secondary {
        spans.push((pane.left(), pane.right()));
    }
    spans.sort();
    spans.dedup_by(|a, b| (a.0 - b.0).abs() < SEAM && (a.1 - b.1).abs() < SEAM);
    let gap = container.right() - spans.last().expect("spans").1;
    if gap > SEAM
        || (spans[0].0 - container.left()).abs() > SEAM
        || spans.windows(2).any(|p| (p[0].1 - p[1].0).abs() > SEAM)
    {
        return Err(format!(
            "{step}: GAP {gap} spans {spans:?} container {container:?} editor {editor:?} secondary {secondary:?} preview {preview:?}"
        ));
    }
    Ok(())
}

fn report(vcx: &mut gpui::VisualTestContext, step: &str) {
    match check_fill(vcx, step) {
        Ok(()) => eprintln!("OK   {step}"),
        Err(e) => eprintln!("FAIL {e}"),
    }
}

fn act(vcx: &mut gpui::VisualTestContext, action: impl gpui::Action, step: &str) {
    vcx.dispatch_action(action);
    vcx.run_until_parked();
    let _ = draw(vcx);
    report(vcx, step);
}

fn drag_divider(vcx: &mut gpui::VisualTestContext, dx: f32, step: &str) {
    let editor = vcx.debug_bounds("editor-pane").expect("editor");
    let divider = editor.right() - px(1.0);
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
    report(vcx, step);
}

/// Variant A: window resize woven into the flips.
#[gpui::test]
fn probe_resize_between_flips(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    let _ = draw(vcx);
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);

    drag_divider(vcx, 80.0, "A drag");
    act(vcx, tw_app::SplitVertical, "A vertical");
    vcx.simulate_resize(size(px(1100.), px(800.)));
    vcx.run_until_parked();
    let _ = draw(vcx);
    report(vcx, "A resize 1100");
    act(vcx, tw_app::SplitHorizontal, "A horizontal");
    act(vcx, tw_app::TogglePreviewSide, "A flip left");
    vcx.simulate_resize(size(px(1400.), px(900.)));
    vcx.run_until_parked();
    let _ = draw(vcx);
    report(vcx, "A resize 1400");
    act(vcx, tw_app::TogglePreviewSide, "A flip right");
}

/// Variant B: rapid flips without settling frames.
#[gpui::test]
fn probe_rapid_flips(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    let _ = draw(vcx);
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    drag_divider(vcx, 80.0, "B drag");

    // All the flips in one burst, like a quick user, then settle once.
    vcx.dispatch_action(tw_app::SplitVertical);
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.dispatch_action(tw_app::SplitHorizontal);
    vcx.dispatch_action(tw_app::TogglePreviewSide);
    vcx.run_until_parked();
    let _ = draw(vcx);
    report(vcx, "B rapid burst");

    vcx.dispatch_action(tw_app::SplitVertical);
    vcx.dispatch_action(tw_app::SplitHorizontal);
    vcx.run_until_parked();
    let _ = draw(vcx);
    report(vcx, "B second burst");
}

/// Variant C: drag to the minimum, then flip.
#[gpui::test]
fn probe_extreme_drag(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    let _ = draw(vcx);
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);

    drag_divider(vcx, -400.0, "C drag to min");
    act(vcx, tw_app::SplitVertical, "C vertical");
    act(vcx, tw_app::SplitHorizontal, "C horizontal");
    act(vcx, tw_app::TogglePreviewSide, "C flip left");
    act(vcx, tw_app::TogglePreviewSide, "C flip right");
}

/// Variant D: hide a pane, resize the window, show it again.
#[gpui::test]
fn probe_hidden_resize_reveal(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    let _ = draw(vcx);
    drag_divider(vcx, 80.0, "D drag");

    act(vcx, tw_app::TogglePreviewPane, "D hide preview");
    vcx.simulate_resize(size(px(1000.), px(800.)));
    vcx.run_until_parked();
    let _ = draw(vcx);
    report(vcx, "D resize hidden (no split expected)");
    act(vcx, tw_app::TogglePreviewPane, "D show preview");
    act(vcx, tw_app::SplitVertical, "D vertical");
    act(vcx, tw_app::TogglePreviewSide, "D flip left");
    act(vcx, tw_app::SplitHorizontal, "D horizontal");
    act(vcx, tw_app::TogglePreviewSide, "D flip right");

    act(vcx, tw_app::ToggleEditorPane, "D hide editor");
    vcx.simulate_resize(size(px(1400.), px(900.)));
    vcx.run_until_parked();
    let _ = draw(vcx);
    act(vcx, tw_app::ToggleEditorPane, "D show editor");
    act(vcx, tw_app::TogglePreviewSide, "D flip left again");
    act(vcx, tw_app::TogglePreviewSide, "D flip right again");
}

/// A harness variant of `setup` with animations enabled, as in the real
/// app: reduce motion off, so the tree and panels slide over frames.
fn setup_animated(
    cx: &mut TestAppContext,
) -> (gpui::Entity<WorkspaceView>, &mut gpui::VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_editor_languages(cx);
        cx.bind_keys(tw_app::key_bindings());
    });
    let (settings, usage) = NO_STORAGE;
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, settings.clone(), usage.clone())
    });
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    (view, vcx)
}

/// Draw ~20 animation frames so in-flight motions settle.
fn settle_animation(vcx: &mut gpui::VisualTestContext) {
    for _ in 0..20 {
        vcx.executor()
            .advance_clock(std::time::Duration::from_millis(32));
        vcx.run_until_parked();
        let _ = draw(vcx);
    }
}

/// Variant E: the real-app frame cadence — animations on, the tree sliding
/// while the flips happen.
#[gpui::test]
fn probe_animated_frames(cx: &mut TestAppContext) {
    let (view, vcx) = setup_animated(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    settle_animation(vcx);
    report(vcx, "E baseline animated");

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        })
    });
    vcx.run_until_parked();
    settle_animation(vcx);
    report(vcx, "E split open animated");

    drag_divider(vcx, 80.0, "E drag");
    act(vcx, tw_app::SplitVertical, "E vertical");
    settle_animation(vcx);
    report(vcx, "E vertical settled");
    act(vcx, tw_app::SplitHorizontal, "E horizontal");
    settle_animation(vcx);
    report(vcx, "E horizontal settled");
    act(vcx, tw_app::TogglePreviewSide, "E flip left");
    settle_animation(vcx);
    report(vcx, "E flip left settled");
    act(vcx, tw_app::TogglePreviewSide, "E flip right");
    settle_animation(vcx);
    report(vcx, "E flip right settled");
}

/// Variant F: close and reopen the tree around the flips, animated.
#[gpui::test]
fn probe_tree_slide_during_flips(cx: &mut TestAppContext) {
    let (_view, vcx) = setup_animated(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    settle_animation(vcx);

    // Close the tree, flip direction and side while it is gone, reopen.
    act(vcx, tw_app::ToggleTree, "F tree closed");
    settle_animation(vcx);
    report(vcx, "F tree closed settled");
    act(vcx, tw_app::SplitVertical, "F vertical");
    act(vcx, tw_app::TogglePreviewSide, "F flip left");
    act(vcx, tw_app::SplitHorizontal, "F horizontal");
    settle_animation(vcx);
    report(vcx, "F flips done, tree closed");
    act(vcx, tw_app::ToggleTree, "F tree reopened");
    settle_animation(vcx);
    report(vcx, "F tree reopened settled");
    act(vcx, tw_app::TogglePreviewSide, "F flip right");
    settle_animation(vcx);
    report(vcx, "F final settled");
}
