//! Preview scrolling sync: forward follow of the editor caret, reverse sync from the preview wheel, and the live preview pause.

use std::time::{Duration, Instant};

use gpui::{TestAppContext, px, size};

use super::*;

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

/// Zoom the preview in twice (zoom 1.2). At the default zoom the eight
/// pages are shorter than the viewport, so the fully scrolled viewport
/// center would sit in the inter-page margin past the last page's top,
/// where no source position exists for the reverse follow to resolve.
/// Taller pages keep that center over the last page's text.
fn zoom_preview_in_twice(vcx: &mut gpui::VisualTestContext) {
    for _ in 0..2 {
        let button = vcx
            .debug_bounds("preview-zoom-in")
            .expect("preview zoom-in");
        vcx.simulate_click(button.center(), Modifiers::none());
    }
    vcx.run_until_parked();
    let _ = draw(vcx);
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
    zoom_preview_in_twice(vcx);

    let caret_before = editor_cursor_byte(&view, vcx);
    let editor_before = editor_scroll_y(&view, vcx);
    let preview_before = preview_scroll_y(&view, vcx);

    // Wheel the preview toward the last page: the offset must move right
    // away, while the editor stays put until the preview has settled. The
    // burst overshoots the scroll end (like a hard trackpad fling), so the
    // final offset is the paint clamp of the content extent.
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
    zoom_preview_in_twice(vcx);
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
    // Same fling as the first reverse-sync test: the burst overshoots into
    // the scroll end, whose viewport center sits over the last page's text.
    wheel_preview(vcx, -3000.0);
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
