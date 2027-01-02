//! Side panels and navigation overlays: diagnostics, outline and goto-line, the text color palette, and the file tree with its pin behavior.

use gpui::{Modifiers, TestAppContext, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

#[gpui::test]
fn diagnostics_panel_toggles_from_the_toolbar_button(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("diagnostics-panel").is_none());

    let diag_toggle = vcx.debug_bounds("btn-diag").expect("diagnostics toggle");
    vcx.simulate_click(diag_toggle.center(), Modifiers::none());
    let _ = draw(vcx);
    let panel = vcx
        .debug_bounds("diagnostics-panel")
        .expect("diagnostics panel after toolbar click");
    let window = size(px(1200.), px(800.));
    assert!(
        panel.size.width >= window.width - px(1.0),
        "diagnostics panel spans the window width: {panel:?}"
    );
    assert!(
        panel.size.height <= px(180.0),
        "diagnostics panel stays compact: {panel:?}"
    );

    vcx.simulate_click(diag_toggle.center(), Modifiers::none());
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("diagnostics-panel").is_none(),
        "second click should hide the diagnostics panel"
    );
}

#[gpui::test]
fn diagnostics_panel_toggles_from_the_menu_shortcut(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("diagnostics-panel").is_none());

    vcx.simulate_keystrokes(&toggle_shortcut('m'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("diagnostics-panel").is_some(),
        "{} should open the diagnostics panel",
        toggle_shortcut('m')
    );

    vcx.simulate_keystrokes(&toggle_shortcut('m'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("diagnostics-panel").is_none(),
        "{} should close the diagnostics panel",
        toggle_shortcut('m')
    );
}

#[gpui::test]
fn text_color_opens_the_palette_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("color-palette-overlay").is_none());

    // The 文字颜色 command mounts the palette overlay over the workspace.
    vcx.dispatch_action(tw_app::TextColor);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("color-palette-overlay")
        .expect("color palette overlay after TextColor");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "overlay must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the palette UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_color_palette_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("color-palette-overlay").is_none(),
        "palette should close via the test hook"
    );
}

/// Choosing a colour in the palette must actually rewrite the selected text
/// (the palette is not a real modal guard once the choice is committed),
/// close the overlay, and land as one undoable edit. Both the selected
/// named swatch and the typed hex path go through the same apply chain.
#[gpui::test]
fn text_color_palette_applies_named_and_hex_colors(cx: &mut TestAppContext) {
    // The applied colour reports through the component notification layer,
    // which needs the same Root wrapper the real window mounts.
    let (view, vcx) = setup_with_root(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let select_hello = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.editor_entity().update(cx, |editor, cx| {
                    editor.set_value("hello".to_string(), window, cx);
                    editor.set_selections(vec![(0..5, false)], cx);
                });
            });
        });
        let _ = draw(vcx);
    };
    let text = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
    };
    let undo = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|window, cx| {
            view.update(cx, |view, cx| view.focus_editor(window, cx));
        });
        vcx.simulate_keystrokes(&primary_shortcut("z"));
        vcx.run_until_parked();
    };

    // The first named swatch is selected when the palette opens; Enter
    // applies it.
    select_hello(&view, vcx);
    vcx.dispatch_action(tw_app::TextColor);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("color-palette-overlay").is_some());
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("color-palette-overlay").is_none(),
        "applying a colour closes the palette"
    );
    assert_eq!(
        text(&view, vcx),
        "#text(fill: black)[hello]",
        "the named colour wrapped the selection"
    );
    undo(&view, vcx);
    assert_eq!(
        text(&view, vcx),
        "hello",
        "one undo removes the colour wrap"
    );

    // The custom hex field applies through the same callback and validates
    // the typed value.
    select_hello(&view, vcx);
    vcx.dispatch_action(tw_app::TextColor);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let hex = vcx
        .debug_bounds("color-palette-hex-input")
        .expect("custom hex field");
    vcx.simulate_click(hex.center(), Modifiers::none());
    vcx.simulate_input("#ff5500");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("color-palette-overlay").is_none(),
        "submitting a hex colour closes the palette"
    );
    assert_eq!(
        text(&view, vcx),
        "#text(fill: rgb(\"#ff5500\"))[hello]",
        "the hex colour wrapped the selection"
    );
    undo(&view, vcx);
    assert_eq!(text(&view, vcx), "hello", "the hex wrap is undoable too");
}

#[test]
fn outline_parses_two_levels_with_titles_and_offsets() {
    // Pure-function level: one entry per heading with its level, trimmed
    // title and the byte offset of the heading line.
    let entries = tw_markup::outline::outline("= 一级标题\n正文段落\n== 二级标题\n");
    assert_eq!(entries.len(), 2, "one entry per heading: {entries:?}");
    assert_eq!(entries[0].level, 1);
    assert_eq!(entries[0].title, "一级标题");
    assert_eq!(entries[0].byte, 0);
    assert_eq!(entries[1].level, 2);
    assert_eq!(entries[1].title, "二级标题");
    // "= 一级标题\n" is 2 + 12 + 1 = 15 bytes, "正文段落\n" is 12 + 1 = 13.
    assert_eq!(entries[1].byte, 28);
}

#[gpui::test]
fn goto_line_opens_the_dialog_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("goto-line-overlay").is_none());

    // The 跳转到行 command mounts the dialog over the workspace.
    vcx.dispatch_action(tw_app::GotoLine);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("goto-line-overlay")
        .expect("goto dialog overlay after GotoLine");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "dialog must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the dialog UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_goto_dialog_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("goto-line-overlay").is_none(),
        "dialog should close via the test hook"
    );
}

#[gpui::test]
fn outline_panel_toggles_and_entry_clicks_jump_with_history(cx: &mut TestAppContext) {
    use tw_app::{CursorBack, GotoOutline};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // A two-level document: the second heading starts on line 2.
    let text = "= 一级标题\n正文段落\n== 二级标题\n";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(text.to_string(), window, cx);
                editor.set_selections(vec![(0..0, false)], cx);
            });
        });
    });
    let _ = draw(vcx);
    assert_eq!(cursor_line(&view, vcx), 0, "the cursor starts on line 0");
    assert!(vcx.debug_bounds("outline-panel").is_none());

    // The 大纲 command slides the panel in over the editor.
    vcx.dispatch_action(GotoOutline);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let panel = vcx
        .debug_bounds("outline-panel")
        .expect("outline panel after GotoOutline");
    assert!(
        panel.size.width > px(0.0),
        "panel must be laid out: {panel:?}"
    );

    // Clicking the second outline entry jumps to its heading line and
    // leaves the departure point one `back` step away.
    let entry = vcx.debug_bounds("outline-entry-1").expect("second entry");
    vcx.simulate_click(entry.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        2,
        "clicking the outline entry jumps to the heading line"
    );

    // History: the back command returns to where the jump departed from.
    vcx.dispatch_action(CursorBack);
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        0,
        "cursor back restores the pre-jump position"
    );

    // Forward returns to the heading again, completing the round trip.
    vcx.dispatch_action(tw_app::CursorForward);
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        2,
        "cursor forward re-applies the jump"
    );

    // The panel stays open across navigation and closes on the second toggle.
    assert!(vcx.debug_bounds("outline-panel").is_some());
    vcx.dispatch_action(GotoOutline);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("outline-panel").is_none(),
        "second 大纲 dispatch should hide the outline panel"
    );
}

/// A byte outside the text is no jump: the cursor stays, and neither stack
/// of the history is touched. With the record step ahead of the range
/// check, the failed jump pushed the departure point a second time (so
/// `back` re-landed on the line the cursor was already on) and wiped the
/// forward step.
#[gpui::test]
fn out_of_range_jump_leaves_the_cursor_history_untouched(cx: &mut TestAppContext) {
    use tw_app::{CursorBack, CursorForward};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let text = "= 一级标题\n正文段落\n== 二级标题\n";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(text.to_string(), window, cx);
                editor.set_selections(vec![(0..0, false)], cx);
            });
        });
    });
    let _ = draw(vcx);
    assert_eq!(cursor_line(&view, vcx), 0, "the cursor starts on line 0");
    let jump = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext, byte| {
        vcx.update(|window, cx| view.update(cx, |view, cx| view.jump_to_byte(byte, window, cx)));
    };

    // A real jump to the second heading leaves line 0 one back step away.
    let heading = text.find("== ").expect("second heading");
    jump(&view, vcx, heading);
    assert_eq!(cursor_line(&view, vcx), 2, "the valid jump lands on line 2");

    // The out-of-range byte must not add a step: back goes straight to
    // line 0 instead of re-landing on line 2.
    jump(&view, vcx, text.len() + 100);
    assert_eq!(
        cursor_line(&view, vcx),
        2,
        "the failed jump leaves the cursor"
    );
    vcx.dispatch_action(CursorBack);
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        0,
        "back skips the failed jump and returns to the departure point"
    );

    // Nor may it clear the forward stack: forward still re-applies the jump.
    jump(&view, vcx, usize::MAX);
    vcx.dispatch_action(CursorForward);
    vcx.run_until_parked();
    assert_eq!(cursor_line(&view, vcx), 2, "forward survives a failed jump");
}

/// The directory tree sidebar: toggling, clicking a file to open it in a
/// tab, lazy folder expansion, and highlight / dirty-dot sync with the
/// active tab.
#[gpui::test]
fn tree_panel_toggles_from_the_menu_shortcut(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    // The tree ships open by default.
    assert!(vcx.debug_bounds("tree-panel").is_some());

    vcx.simulate_keystrokes(&toggle_shortcut('t'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("tree-panel").is_none(),
        "the shortcut closes the directory tree"
    );

    vcx.simulate_keystrokes(&toggle_shortcut('t'));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("tree-panel").is_some(),
        "the shortcut reopens the directory tree"
    );
}

/// The tree is a real column, not a layer over the editor: opening it
/// pushes the editor pane aside so the gutter and the line starts stay
/// readable instead of being covered.
#[gpui::test]
fn tree_panel_pushes_the_editor_instead_of_covering_it(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    // Measure the no-tree baseline first: the tree ships open, so closing
    // it is what establishes the "covered nothing" starting point.
    close_tree_panel(&view, vcx);
    let before = vcx.debug_bounds("editor-pane").expect("editor pane bounds");

    open_tree_panel(&view, vcx);

    let column = vcx
        .debug_bounds("tree-column")
        .expect("the tree renders as a column");
    let editor = vcx.debug_bounds("editor-pane").expect("editor pane bounds");
    // The pane starts where the column ends: adjacent, never overlapping.
    assert!(
        (editor.left() - column.right()).abs() < px(2.0),
        "the editor pane must sit beside the tree column: column {:?}, editor {:?}",
        column,
        editor
    );
    assert!(
        editor.left() > before.left() + px(100.0),
        "opening the tree must move the editor aside: {:?} -> {:?}",
        before,
        editor
    );
    assert!(
        editor.size.width < before.size.width,
        "the editor gives up width to the tree column"
    );
}

#[gpui::test]
fn tree_click_opens_the_file_in_a_tab_and_reuses_existing_tabs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    // Opening alpha roots the tree at the document's folder.
    open_recent(vcx, alpha.clone());
    open_tree_panel(&view, vcx);

    let beta_row = vcx.debug_bounds("tree-item-beta.typ").expect("beta row");
    vcx.simulate_click(beta_row.center(), Modifiers::none());
    wait_until(&view, vcx, "the clicked tree row opens in a tab", |view| {
        view.active_tab_for_testing() == 2
    });
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "the clicked file opens in a new, active tab"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= beta\n",
        "the new tab shows the clicked file's content"
    );
    let beta_path = beta.to_string_lossy().into_owned();
    assert_eq!(
        vcx.update(|_, cx| {
            view.read_with(cx, |view, cx| view.tree_selected_path_for_testing(cx))
        }),
        Some(beta_path.clone()),
        "the tree highlights the opened file"
    );

    // Clicking the same row again reuses the open tab.
    let beta_row = vcx.debug_bounds("tree-item-beta.typ").expect("beta row");
    vcx.simulate_click(beta_row.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        3,
        "no duplicate tab appears"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "the existing tab is focused"
    );
}

#[gpui::test]
fn tree_lazy_expand_reads_a_folder_only_when_clicked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let nested = dir.path().join("sub/nested.typ");
    std::fs::write(&nested, "= nested\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_tree_panel(&view, vcx);

    let visible =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()));
    assert_eq!(visible.len(), 2, "root level only before expanding");
    assert!(
        !visible.iter().any(|path| path.ends_with("nested.typ")),
        "lazy: nested entries stay unread"
    );

    // Expanding the folder lists its children.
    let sub_row = vcx.debug_bounds("tree-item-sub").expect("sub folder row");
    vcx.simulate_click(sub_row.center(), Modifiers::none());
    vcx.run_until_parked();
    let nested_row = vcx
        .debug_bounds("tree-item-nested.typ")
        .expect("nested row");
    let visible =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()));
    assert!(visible.iter().any(|path| path.ends_with("nested.typ")));

    // Clicking the nested file opens it with its content.
    vcx.simulate_click(nested_row.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= nested\n",
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2
    );
}

#[gpui::test]
fn tree_highlight_and_dirty_dot_follow_the_active_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    open_tree_panel(&view, vcx);

    let selected = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.tree_selected_path_for_testing(cx)))
    };
    assert_eq!(
        selected(&view, vcx),
        Some(beta.to_string_lossy().into_owned()),
        "the tree highlights the active tab"
    );

    // Editing beta marks its row with the unsaved dot; alpha stays clean.
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes("X");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("tree-dirty-beta.typ").is_some());
    assert!(vcx.debug_bounds("tree-dirty-alpha.typ").is_none());

    // Switching tabs moves the highlight, and beta keeps its dot.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx))
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        selected(&view, vcx),
        Some(alpha.to_string_lossy().into_owned()),
        "the highlight follows the tab switch"
    );
    assert!(vcx.debug_bounds("tree-dirty-beta.typ").is_some());
    assert!(vcx.debug_bounds("tree-dirty-alpha.typ").is_none());
}

/// Two documents in different directories: the entry at the project root,
/// a chapter in a subdirectory. Without a pin the tree root follows the
/// active tab; with the entry pinned the root holds at the pinned folder
/// across tab switches, and unpinning hands it back to the active
/// document's folder.
#[gpui::test]
fn tree_root_follows_the_pinned_entry_across_directories(cx: &mut TestAppContext) {
    use tw_app::{PinPreviewEntry, UnpinPreviewEntry};
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.typ");
    std::fs::create_dir(dir.path().join("chapters")).unwrap();
    let chapter = dir.path().join("chapters/ch3.typ");
    std::fs::write(&main, "= main\n正文\n").unwrap();
    std::fs::write(&chapter, "= 第三章\n正文\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, main.clone());
    open_tree_panel(&view, vcx);
    let visible = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
    };
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("main.typ")),
        "without a pin the tree roots at the document's folder"
    );

    // Opening the chapter moves the root into the subdirectory.
    open_recent(vcx, chapter.clone());
    let _ = draw(vcx);
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("ch3.typ")),
        "without a pin the root follows the active document"
    );

    // Pinning main (tab 1; tab 0 is the startup untitled document)
    // re-roots the tree at main's folder and holds it there while the
    // chapter tab is on screen.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.dispatch_action(PinPreviewEntry);
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(2, window, cx));
    });
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    // The chapter lives inside the pinned root, so it shows as a revealed
    // descendant; the root level itself must carry main.typ and the
    // chapters folder, not the chapter file alone.
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the pin holds the tree root at the entry's folder: {shown:?}"
    );
    assert!(
        shown.iter().any(|path| path.ends_with("chapters")),
        "the root level lists the chapter's folder, not its contents alone: {shown:?}"
    );

    // Unpinning hands the root back to the active document's folder.
    vcx.dispatch_action(UnpinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("ch3.typ")),
        "after unpinning the root is the active document's folder: {shown:?}"
    );
    assert!(
        !shown.iter().any(|path| path.ends_with("main.typ")),
        "main.typ only shows while the pin holds the root above it: {shown:?}"
    );
}

/// Closing the pinned document's tab keeps the pin (its compile artifacts
/// move into the workspace slots); the tree root must stay at the pinned
/// folder instead of following the tab the close promoted.
#[gpui::test]
fn tree_root_stays_with_the_pin_after_its_tab_closes(cx: &mut TestAppContext) {
    use tw_app::PinPreviewEntry;
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.typ");
    std::fs::create_dir(dir.path().join("chapters")).unwrap();
    let chapter = dir.path().join("chapters/ch3.typ");
    std::fs::write(&main, "= main\n正文\n").unwrap();
    std::fs::write(&chapter, "= 第三章\n正文\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, main.clone());
    open_recent(vcx, chapter.clone());
    open_tree_panel(&view, vcx);

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.dispatch_action(PinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);

    // Closing the clean pinned tab promotes the chapter tab; the pin
    // survives and the root stays at the pinned folder.
    vcx.dispatch_action(tw_app::Close);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_entry_for_testing())),
        Some(main.clone()),
        "closing the tab must not drop the pin"
    );
    let shown =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()));
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the root stays at the pinned folder after its tab closes: {shown:?}"
    );
    assert!(
        shown.iter().any(|path| path.ends_with("chapters")),
        "the root level still lists the chapter's folder: {shown:?}"
    );
}

/// An opened folder (「打开目录…」) outranks everything as the tree root:
/// it holds across tab switches and even while the preview entry is pinned
/// elsewhere. Closing the folder hands the root to the pinned entry's
/// folder, and dropping that pin too falls back to the active document's.
#[gpui::test]
fn tree_root_holds_the_manual_pin_across_tabs_and_preview_pins(cx: &mut TestAppContext) {
    use tw_app::{PinPreviewEntry, UnpinPreviewEntry, UnpinTreeRoot};
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("entry")).unwrap();
    let main = dir.path().join("entry/main.typ");
    std::fs::write(&main, "= main\n").unwrap();
    std::fs::create_dir(dir.path().join("other")).unwrap();
    let side = dir.path().join("other/side.typ");
    std::fs::write(&side, "= side\n").unwrap();
    let entry_dir = dir.path().join("entry");

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, main.clone());
    open_recent(vcx, side.clone());
    open_tree_panel(&view, vcx);
    let _ = draw(vcx);
    let visible = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
    };
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("side.typ")),
        "without a pin the tree roots at the active document's folder"
    );

    // Pinning the tree root to the entry folder by hand re-roots the tree
    // right away, above the active document.
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.pin_tree_root_for_testing(entry_dir.clone(), cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        Some(entry_dir.clone())
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the manual pin roots the tree at the chosen folder: {shown:?}"
    );
    assert!(
        !shown.iter().any(|path| path.ends_with("side.typ")),
        "the other folder no longer feeds the tree: {shown:?}"
    );
    assert!(
        vcx.debug_bounds("tree-unpin").is_some(),
        "unpin button shows"
    );

    // Switching back to the side tab must not drag the root along: the
    // manual pin outranks the active document.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(2, window, cx))
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the manual pin holds across tab switches: {shown:?}"
    );

    // Even pinning the preview entry to the side document cannot move the
    // root: the manual pin sits above it in the priority chain.
    vcx.dispatch_action(PinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_entry_for_testing())),
        Some(side.clone()),
        "the preview entry pin took hold"
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the manual pin outranks the pinned entry: {shown:?}"
    );

    // Switch to main so the fallback after unpinning is distinguishable:
    // the active document (main) and the pinned entry (side) then root in
    // different folders.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx))
    });
    let _ = draw(vcx);

    // Unpinning the tree root falls back to the pinned entry's folder, not
    // the active document's.
    vcx.dispatch_action(UnpinTreeRoot);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        None
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("side.typ")),
        "after unpinning, the pinned entry's folder roots the tree: {shown:?}"
    );
    assert!(
        !shown.iter().any(|path| path.ends_with("main.typ")),
        "the active document must not win while the entry pin holds: {shown:?}"
    );
    assert!(
        vcx.debug_bounds("tree-unpin").is_none(),
        "unpin button hides"
    );

    // Dropping the entry pin too falls back to the active document.
    vcx.dispatch_action(UnpinPreviewEntry);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "with no pin left, the active document's folder roots the tree: {shown:?}"
    );
}

/// The「打开目录…」command drives a directory chooser: the chosen folder
/// roots the tree (with the close button appearing in the header) and
/// canceling leaves everything untouched. The header button closes it.
#[gpui::test]
fn pin_tree_root_command_roots_the_tree_at_the_chosen_folder(cx: &mut TestAppContext) {
    use tw_app::PinTreeRoot;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("entry")).unwrap();
    let main = dir.path().join("entry/main.typ");
    std::fs::write(&main, "= main\n").unwrap();
    std::fs::create_dir(dir.path().join("other")).unwrap();
    let side = dir.path().join("other/side.typ");
    std::fs::write(&side, "= side\n").unwrap();
    let entry_dir = dir.path().join("entry");

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, side.clone());
    open_tree_panel(&view, vcx);
    let _ = draw(vcx);
    let visible = |view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
    };
    assert!(
        visible(&view, vcx)
            .iter()
            .any(|path| path.ends_with("side.typ")),
        "the tree starts at the active document's folder"
    );

    // The command asks for exactly one directory and pins the choice.
    vcx.dispatch_action(PinTreeRoot);
    vcx.simulate_path_prompt_response(|options| {
        assert!(
            options.directories && !options.files && !options.multiple,
            "the pin command asks for one directory"
        );
        Some(vec![entry_dir.clone()])
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        Some(entry_dir.clone()),
        "the chosen folder is pinned"
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("main.typ")),
        "the tree re-roots at the chosen folder: {shown:?}"
    );
    assert!(
        vcx.debug_bounds("tree-unpin").is_some(),
        "unpin button shows"
    );

    // Canceling the chooser changes nothing.
    vcx.dispatch_action(PinTreeRoot);
    vcx.simulate_path_prompt_response(|_| None);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        Some(entry_dir.clone()),
        "a canceled dialog keeps the pin"
    );

    // The header button drops the pin through the same path as the command.
    let unpin = vcx.debug_bounds("tree-unpin").expect("unpin button");
    vcx.simulate_click(unpin.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        None,
        "the header button unpins"
    );
    let shown = visible(&view, vcx);
    assert!(
        shown.iter().any(|path| path.ends_with("side.typ")),
        "the tree falls back to the active document's folder: {shown:?}"
    );
}

/// A fresh workspace has no folder to show, so instead of only saying so
/// the empty tree offers the way in: its button opens the same chooser as
/// the「打开目录…」command.
#[gpui::test]
fn the_empty_tree_offers_a_button_to_open_a_folder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("paper");
    std::fs::create_dir(&folder).unwrap();
    let main = folder.join("main.typ");
    std::fs::write(&main, "= main\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
            .is_empty(),
        "the tree starts empty without a saved document or an opened folder"
    );

    let button = vcx
        .debug_bounds("tree-open-folder")
        .expect("the empty tree shows the open-folder button");
    vcx.simulate_click(button.center(), Modifiers::none());
    vcx.simulate_path_prompt_response(|options| {
        assert!(
            options.directories && !options.files && !options.multiple,
            "the button asks for one folder, like the command"
        );
        Some(vec![folder.clone()])
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        Some(folder.clone()),
        "the chosen folder roots the tree"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
            .iter()
            .any(|path| path.ends_with("main.typ")),
        "the tree lists the folder right away"
    );
    assert!(
        vcx.debug_bounds("tree-open-folder").is_none(),
        "the empty-state button is gone once the tree has a folder"
    );
}

/// 「打开目录…」on a hidden tree brings the panel up with the chosen folder
/// as its root, and the folder is remembered in the settings.「关闭目录」
/// forgets it again, so the next launch starts without a folder.
#[gpui::test]
fn opening_a_folder_shows_the_hidden_tree_and_remembers_the_folder(cx: &mut TestAppContext) {
    use tw_app::{PinTreeRoot, UnpinTreeRoot};
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("paper");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("main.typ"), "= main\n").unwrap();
    let settings_path = dir.path().join("settings.json");
    tw_app::settings::save(
        &settings_path,
        &tw_app::settings::Settings {
            tree_visible: false,
            ..tw_app::settings::Settings::default()
        },
    )
    .unwrap();

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::theme::install(cx);
        tw_app::register_editor_languages(cx);
        cx.bind_keys(tw_app::key_bindings());
        cx.set_reduce_motion(true);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, Some(settings_path.clone()), None)
    });
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("tree-panel").is_none(),
        "the tree starts hidden as the settings say"
    );

    vcx.dispatch_action(PinTreeRoot);
    vcx.simulate_path_prompt_response(|_| Some(vec![folder.clone()]));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("tree-panel").is_some(),
        "opening a folder brings the hidden tree up: a folder one cannot see is no use"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
            .iter()
            .any(|path| path.ends_with("main.typ")),
        "the tree lists the opened folder"
    );
    let saved = tw_app::settings::load(&settings_path);
    assert_eq!(
        saved.workspace_folder.as_deref(),
        Some(folder.as_path()),
        "the opened folder is remembered for the next launch"
    );
    assert!(saved.tree_visible, "the panel's new visibility is kept too");

    // Closing the folder forgets it, in the session and on disk.
    vcx.dispatch_action(UnpinTreeRoot);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_tree_root_for_testing())),
        None,
        "the folder is closed"
    );
    let saved = tw_app::settings::load(&settings_path);
    assert_eq!(
        saved.workspace_folder, None,
        "a closed folder is not restored on the next launch"
    );
    assert!(
        vcx.debug_bounds("tree-panel").is_some(),
        "closing the folder leaves the panel itself open"
    );
}

/// A diagnostic that belongs to another file is actionable: clicking its
/// row opens that file in its own tab and parks the caret on the reported
/// position — the multi-file workflow's issue navigator.
#[gpui::test]
fn clicking_a_cross_file_diagnostic_opens_that_file_at_the_position(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // main.typ is clean; the error lives in the included chapter, so the
    // engine reports it as another file's diagnostic.
    let main = dir.path().join("main.typ");
    let chapter = dir.path().join("chapter.typ");
    std::fs::write(
        &main,
        "#set page(width: 400pt, height: 300pt, margin: 10pt)\n#include \"chapter.typ\"\n",
    )
    .unwrap();
    std::fs::write(
        &chapter,
        "#set page(width: 400pt, height: 300pt, margin: 10pt)\n第一章\n\n#no-such-variable\n",
    )
    .unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, main.clone());
    wait_for_bounds(vcx, "btn-diag");
    let diag_toggle = vcx.debug_bounds("btn-diag").unwrap();
    vcx.simulate_click(diag_toggle.center(), Modifiers::none());
    wait_for_bounds(vcx, "diag-0");

    let row = vcx
        .debug_bounds("diag-0")
        .expect("cross-file diagnostic row");
    vcx.simulate_click(row.center(), Modifiers::none());
    vcx.run_until_parked();

    // The chapter opened as its own active tab, and the caret parked on
    // the reported position instead of the document start.
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.contains("#no-such-variable"),
        "clicking the row must open the chapter: {text}"
    );
    let cursor = editor_cursor_byte(&view, vcx);
    assert!(
        cursor > 0,
        "the caret must land on the reported position, got byte {cursor}"
    );
    // main.typ keeps its own tab alongside the startup untitled document.
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        3
    );
}
