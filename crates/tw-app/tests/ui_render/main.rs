//! Headless UI tests: build the real WorkspaceView in a test window, draw
//! it, and assert on the accessibility tree. These complement the engine
//! pixel tests by verifying that the interface actually renders (and keeps
//! rendering after interactions) without a human looking at it.
//!
//! Note: GPUI keeps bare `div` text out of the accessibility tree; the
//! editor (via its input state) and explicit controls do appear, which is
//! what these assertions target.

mod agent;
mod completions;
mod files;
mod font_picker;
mod formatting;
mod lsp;
mod markdown;
mod pane_flip;
mod pane_visibility;
mod panels;
mod preview_follow;
mod preview_pan;
mod search;
mod split;
mod split_fill;
mod split_fill_probe;
mod symbols;
mod tabs;
mod tree_anchor;
mod tree_ops;
mod workspace;

use std::time::{Duration, Instant};

use gpui::{AppContext as _, Focusable as _, Modifiers, TestAppContext, point, px};
use tw_app::workspace::WorkspaceView;

/// Settings and symbol-usage storage: `None` keeps the tests from reading or
/// writing the user's real application data.
const NO_STORAGE: (Option<std::path::PathBuf>, Option<std::path::PathBuf>) = (None, None);

/// Generous outer deadline for real background work (compiler/LSP threads).
/// Successful iterations return immediately; the margin only matters when a
/// whole test binary runs under instrumentation or on a slow CI runner.
const UI_WAIT: Duration = Duration::from_secs(20);

fn setup(cx: &mut TestAppContext) -> (gpui::Entity<WorkspaceView>, &mut gpui::VisualTestContext) {
    // WorkspaceView owns real background threads (compiler and tinymist event
    // pumps), so this test intentionally mixes GPUI's test scheduler with
    // external-thread wakeups.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        // The bundled warm pair goes on top of the component defaults, the
        // order `run` brings the theme layer up in.
        tw_app::theme::install(cx);
        tw_app::register_editor_languages(cx);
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
        tw_app::theme::install(cx);
        tw_app::register_editor_languages(cx);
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
    let deadline = Instant::now() + UI_WAIT;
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
    let deadline = Instant::now() + UI_WAIT;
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

/// Primary-modifier chord (Command on macOS, Control elsewhere) for the
/// ordinary editor and dialog bindings.
fn primary_shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("cmd-{key}")
    } else {
        format!("ctrl-{key}")
    }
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
    let deadline = Instant::now() + UI_WAIT;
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

/// The editor cursor's 0-based line, read through the live entity.
fn cursor_line(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> u32 {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            view.editor_entity().read(cx).cursor_position().line
        })
    })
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

/// The preview viewport's horizontal scroll offset, read through the live
/// entity (only nonzero when zoomed pages overflow the pane width).
fn preview_scroll_x(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> f32 {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_scroll_x()))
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

/// Zoom the preview in with `clicks` stepper presses (one step per click).
/// Zoomed pages overflow the pane width, which is the shape of content a
/// drag-to-pan gesture exists for.
fn zoom_preview_in(vcx: &mut gpui::VisualTestContext, clicks: usize) {
    for _ in 0..clicks {
        let button = vcx
            .debug_bounds("preview-zoom-in")
            .expect("preview zoom-in");
        vcx.simulate_click(button.center(), Modifiers::none());
    }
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

/// Poll a view predicate until it holds, so external compile-thread events
/// (which the parked executor cannot flush) still land. Mirrors the polling
/// style of `wait_for_version`.
fn wait_until(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    what: &str,
    predicate: impl Fn(&WorkspaceView) -> bool,
) {
    let deadline = Instant::now() + UI_WAIT;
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

fn open_tree_panel(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) {
    // The tree ships open by default; a click would close it.
    if vcx.debug_bounds("tree-panel").is_some() {
        let _ = view;
        return;
    }
    let toggle = vcx.debug_bounds("btn-tree").expect("tree toolbar button");
    vcx.simulate_click(toggle.center(), Modifiers::none());
    vcx.run_until_parked();
    wait_for_bounds(vcx, "tree-panel");
    let _ = view;
}

/// Close the tree when a test needs the editor at full width (geometry
/// assertions that predate the always-visible default).
fn close_tree_panel(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) {
    if vcx.debug_bounds("tree-panel").is_none() {
        let _ = view;
        return;
    }
    let toggle = vcx.debug_bounds("btn-tree").expect("tree toolbar button");
    vcx.simulate_click(toggle.center(), Modifiers::none());
    vcx.run_until_parked();
    let deadline = Instant::now() + UI_WAIT;
    while vcx.debug_bounds("tree-panel").is_some() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the tree to close"
        );
        std::thread::sleep(Duration::from_millis(10));
        let _ = draw(vcx);
    }
    let _ = view;
}

/// Draw until the external-change note appears (or the deadline passes):
/// the detection re-stats the disk when a compile lands, so the note shows
/// up one engine round-trip after「重新编译」.
fn wait_for_external_note(vcx: &mut gpui::VisualTestContext) {
    let deadline = Instant::now() + UI_WAIT;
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
