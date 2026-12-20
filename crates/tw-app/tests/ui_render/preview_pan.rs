//! Preview drag-to-pan: pressing the preview and moving the pointer pans
//! the viewport on both axes, a press-release below the lift threshold
//! stays a click-to-source jump, and a pan settles into the same reverse
//! editor follow as a wheel burst.

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};

use super::*;

/// The full gesture: press the preview, drag it on both axes (the content
/// follows the pointer), and release. The offset moves by the drag delta,
/// the caret stays put (a pan is never a click-to-source jump), and a
/// release that lands outside the pane still leaves the panned offset in
/// place with the gesture over.
#[gpui::test]
fn preview_pan_moves_the_viewport_and_never_jumps_the_caret(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("pan.typ");
    eight_page_document(&doc);

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, doc);
    wait_for_version(&view, vcx, 1);
    wait_for_bounds(vcx, "page-7");
    // Zoomed pages overflow the pane width, which is where a mouse without
    // a horizontal wheel has no other way to reach the sides. The overflow
    // must enter the scroll extent itself -- an extent of zero would mean
    // the box only overflows visually and nothing can pan to it.
    zoom_preview_in(vcx, 2);
    let _ = draw(vcx);
    let max_x = vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_scroll_max_x()));
    let content_box = vcx.debug_bounds("preview-content");
    assert!(
        max_x > 40.0,
        "zoomed pages must widen the scrollable content box: max_x {max_x}, \
         content box {content_box:?}"
    );

    let scroll = vcx
        .debug_bounds("preview-scroll")
        .expect("preview scroll bounds");
    let grab = scroll.center();
    vcx.simulate_mouse_move(grab, None, Modifiers::default());
    let _ = draw(vcx);
    let before_x = preview_scroll_x(&view, vcx);
    let before_y = preview_scroll_y(&view, vcx);
    let caret_before = editor_cursor_byte(&view, vcx);

    // Drag up and to the left: the content follows the pointer, so the
    // viewport moves onto the right-side overflow and toward the later
    // pages (gpui scroll offsets run negative going down and rightward
    // content reveals at negative x).
    let dragged = point(grab.x - px(60.0), grab.y - px(40.0));
    vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    let _ = draw(vcx);
    vcx.simulate_mouse_move(dragged, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    let after_x = preview_scroll_x(&view, vcx);
    let after_y = preview_scroll_y(&view, vcx);
    assert!(
        (after_x - before_x + 60.0).abs() < 2.0,
        "a leftward drag must reveal the right-side overflow: {before_x} -> {after_x}"
    );
    assert!(
        (after_y - before_y + 40.0).abs() < 2.0,
        "an upward drag must scroll toward the later pages: {before_y} -> {after_y}"
    );

    // Releasing over the editor half ends the gesture outside the pane: the
    // panned offset stays and the caret never jumped.
    vcx.simulate_mouse_up(
        point(px(100.0), dragged.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        editor_cursor_byte(&view, vcx),
        caret_before,
        "a pan must never move the caret"
    );
    assert_eq!(
        preview_scroll_x(&view, vcx),
        after_x,
        "the release outside the pane keeps the panned offset"
    );
    assert_eq!(
        preview_scroll_y(&view, vcx),
        after_y,
        "the release outside the pane keeps the panned offset"
    );

    // A later hover move without a pressed button must not resume the pan.
    vcx.simulate_mouse_move(point(px(200.0), px(200.0)), None, Modifiers::default());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(preview_scroll_x(&view, vcx), after_x);
    assert_eq!(preview_scroll_y(&view, vcx), after_y);
}

/// A press-release that stays below the lift threshold is a click: the
/// source under the point jumps, exactly like the old press-time jump, so
/// panning never steals the primary preview interaction.
#[gpui::test]
fn a_press_release_below_the_threshold_jumps_to_the_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("click.typ");
    let text = eight_page_document(&doc);

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, doc);
    wait_for_version(&view, vcx, 1);
    let page = wait_for_bounds(vcx, "page-0");
    let _ = draw(vcx);

    // Sweep a deterministic grid of body points. The body rows are short
    // lines, so only the left columns carry glyphs -- a point past the line
    // end resolves to nothing (the reverse follow probes the same insight).
    // Each candidate is a full below-threshold press-release.
    assert_eq!(cursor_line(&view, vcx), 0, "the caret starts on line 0");
    'hit: for y_frac in [0.3, 0.4, 0.5, 0.35, 0.45] {
        for x_frac in [0.15, 0.1, 0.2, 0.25, 0.3] {
            let click = point(
                page.origin.x + page.size.width * x_frac,
                page.origin.y + page.size.height * y_frac,
            );
            vcx.simulate_mouse_down(click, MouseButton::Left, Modifiers::none());
            let _ = draw(vcx);
            vcx.simulate_mouse_up(click, MouseButton::Left, Modifiers::none());
            vcx.run_until_parked();
            let _ = draw(vcx);
            if cursor_line(&view, vcx) > 0 {
                break 'hit;
            }
        }
    }

    let line_after = cursor_line(&view, vcx);
    let body_line = tw_text::byte_to_line_col(&text, text.find("第 1 页甲行正文").unwrap())
        .expect("body line decodes")
        .line;
    assert!(
        line_after >= body_line,
        "the release below the threshold must jump to the source under the click: \
         line {line_after}, expected at least {body_line}"
    );
}

/// A pan that settles behaves like a settled wheel burst for the reverse
/// sync: the editor viewport scrolls to the source at the preview's center
/// without moving the caret, and no forward follow bounces the preview
/// back to the caret's page.
#[gpui::test]
fn a_settled_pan_reverse_syncs_the_editor_without_bouncing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("pan-sync.typ");
    eight_page_document(&doc);

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, doc);
    wait_for_version(&view, vcx, 1);
    wait_for_bounds(vcx, "page-7");
    let _ = draw(vcx);

    let scroll = vcx
        .debug_bounds("preview-scroll")
        .expect("preview scroll bounds");
    // Anchor near the pane's bottom so each drag stays inside the window:
    // a move outside its bounds routes nowhere. Several press-drag-release
    // cycles accumulate, like repeated touchpad pushes.
    let grab = point(
        scroll.center().x,
        scroll.origin.y + scroll.size.height * 0.75,
    );
    let caret_before = editor_cursor_byte(&view, vcx);
    let editor_before = editor_scroll_y(&view, vcx);

    vcx.simulate_mouse_move(grab, None, Modifiers::default());
    for _ in 0..4 {
        vcx.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
        let _ = draw(vcx);
        let drag_to = point(grab.x, grab.y - px(400.0));
        vcx.simulate_mouse_move(drag_to, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
        let _ = draw(vcx);
        vcx.simulate_mouse_up(drag_to, MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
        let _ = draw(vcx);
    }
    let panned_y = preview_scroll_y(&view, vcx);
    assert!(
        panned_y < -1500.0,
        "the downward pans must scroll toward the later pages: {panned_y}"
    );

    // Once the settle debounce lapses, the editor viewport follows the
    // source at the preview's center; the caret stays untouched.
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    let editor_after = editor_scroll_y(&view, vcx);
    assert!(
        editor_after < editor_before - 10.0,
        "the settled pan must scroll the editor: {editor_before} -> {editor_after}"
    );
    assert_eq!(
        editor_cursor_byte(&view, vcx),
        caret_before,
        "the reverse follow must never move the caret"
    );

    // Anti-ping-pong guard: no forward follow drags the preview back.
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(250));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        preview_scroll_y(&view, vcx),
        panned_y,
        "the reverse follow must not bounce the preview back to the caret page"
    );
}
