//! Multi-file tabs: per-tab buffers, undo and dirty marks, view switches and their persistence, tab reuse, preview pinning, and close behavior.

use gpui::{Modifiers, TestAppContext, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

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
        tw_app::register_editor_languages(cx);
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
        tw_app::register_editor_languages(cx);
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
    vcx.simulate_keystrokes(&primary_shortcut("z"));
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

/// The editor subscriptions and change handlers must follow the document a
/// tab holds, not the index it had when the tab was subscribed. Closing a
/// tab before another one shifts every later document down an index; the
/// surviving document must still accept edits without touching a neighbour
/// or panicking on an out-of-range index.
#[gpui::test]
fn closing_an_earlier_tab_keeps_the_surviving_tab_editable(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    assert_eq!(document_text(&view, vcx, 2), "= beta\n");

    // Close alpha (tab 1) while beta (tab 2) keeps its editor and its
    // subscription. Beta shifts to index 1.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::Close);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "the alpha tab closed and the demo tab plus beta remain"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        1,
        "beta moved down to the closed tab's index"
    );
    assert_eq!(document_text(&view, vcx, 1), "= beta\n");

    // Editing beta must land in beta, mark beta dirty and leave the demo
    // tab alone -- not index the old subscription captured, and not panic.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("X".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        document_text(&view, vcx, 1),
        "X= beta\n",
        "the edit reached the surviving document"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(1))),
        Some(true),
        "beta owns the dirty mark"
    );
    assert!(
        !document_text(&view, vcx, 0).starts_with('X'),
        "the demo tab's buffer is untouched"
    );
}
