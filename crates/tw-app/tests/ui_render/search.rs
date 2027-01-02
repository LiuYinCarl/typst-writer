//! Search and replace: builtin find panel, match navigation, replace edits, CJK/case handling, and modal focus restoration.

use gpui::{TestAppContext, px, size};

use super::*;

#[gpui::test]
fn closing_every_modal_restores_editor_focus(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    assert_escape_closes_and_refocuses_editor(&view, vcx, tw_app::GotoLine, "goto-line-overlay");
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::InsertLink,
        "link-dialog-overlay",
    );
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::InsertTable,
        "table-dialog-overlay",
    );
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::TextColor,
        "color-palette-overlay",
    );
    assert_escape_closes_and_refocuses_editor(
        &view,
        vcx,
        tw_app::NewFromTemplate,
        "template-picker-overlay",
    );
}

#[gpui::test]
fn find_and_replace_commands_open_the_builtin_search(cx: &mut TestAppContext) {
    use tw_app::{Find, Replace};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "search starts closed"
    );
    assert_eq!(single_line_inputs(vcx), 0, "no search field before find");

    // The editor holds focus, so its context-scoped search binding wins over
    // the workspace-scoped find binding (deeper context takes precedence in
    // the keymap). Both land on the same built-in overlay.
    vcx.simulate_keystrokes(&primary_shortcut("f"));
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "the find shortcut with the editor focused opens the built-in search"
    );
    assert_eq!(single_line_inputs(vcx), 1, "find shows the query field");
    assert!(
        !editor_focused(&view, vcx),
        "the overlay's query field takes focus from the editor"
    );

    // Escape closes the overlay and hands focus back to the editor.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "escape closes the built-in search"
    );
    assert!(editor_focused(&view, vcx), "escape refocuses the editor");

    // The workspace Find handler (the menu item's channel) opens the same
    // overlay from outside the editor's own key context.
    vcx.dispatch_action(Find);
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "the find command opens the built-in search"
    );

    // The replace command adds the replacement row.
    vcx.dispatch_action(Replace);
    vcx.run_until_parked();
    let (_, _, _, _, open, replace_mode) = search_snapshot(&view, vcx);
    assert!(
        open && replace_mode,
        "the replace command enters replace mode"
    );
    assert_eq!(single_line_inputs(vcx), 2, "replace mode shows two fields");

    // Escape closes replace mode as well.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.editor_search_active(cx))),
        "escape closes replace mode"
    );
    assert!(editor_focused(&view, vcx));

    // The unscoped primary-alt-f binding rides the Replace action to the same
    // handler.
    vcx.simulate_keystrokes(&primary_shortcut("alt-f"));
    vcx.run_until_parked();
    let (_, _, _, _, open, replace_mode) = search_snapshot(&view, vcx);
    assert!(
        open && replace_mode,
        "the replace shortcut opens the overlay in replace mode"
    );
    // Paint so the reopened overlay mounts; escape then closes it through
    // the panel's own handler.
    let _ = draw(vcx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
}

#[gpui::test]
fn find_panel_focuses_the_query_field_and_navigates_matches(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let doc = "alpha beta alpha gamma alpha";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(doc.to_string(), window, cx)
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::Find);
    vcx.run_until_parked();
    // Paint once so the overlay mounts and its query field takes focus;
    // keystrokes before this frame would land in the document.
    let _ = draw(vcx);
    assert!(!editor_focused(&view, vcx), "the query field holds focus");

    // Typing goes into the overlay's query field, not the document.
    vcx.simulate_input("alpha");
    vcx.run_until_parked();
    let (query, label, ranges, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!(query, "alpha", "typed characters land in the query field");
    assert_eq!(&ranges, &[0..5, 11..16, 23..28], "all occurrences found");
    assert_eq!((label.as_str(), index), ("1/3", 0), "starts at the first");
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "the document is untouched while searching");

    // Enter walks forward, wrapping at the end; shift-enter walks back.
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let (_, label, ranges, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!((label.as_str(), index), ("2/3", 1), "enter advances");
    assert_eq!(ranges[index].start, 11, "the second occurrence is active");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let (_, label, _, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!((label.as_str(), index), ("3/3", 2));
    vcx.simulate_keystrokes("shift-enter");
    vcx.run_until_parked();
    let (_, label, _, index, _, _) = search_snapshot(&view, vcx);
    assert_eq!(
        (label.as_str(), index),
        ("2/3", 1),
        "shift-enter steps back"
    );

    // Escape closes the overlay and returns focus to the editor.
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let (_, _, _, _, open, _) = search_snapshot(&view, vcx);
    assert!(!open, "escape closes the overlay");
    assert!(editor_focused(&view, vcx), "escape refocuses the editor");
}

#[gpui::test]
fn replace_actions_edit_the_document_and_undo_in_one_step(cx: &mut TestAppContext) {
    use gpui_component::input::{ReplaceAll, ReplaceNext};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let doc = "foo bar foo\nfoo";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(doc.to_string(), window, cx)
            });
        });
    });
    let _ = draw(vcx);

    // Replace mode: the query field keeps focus, Tab reaches the replacement
    // field. Paint first so the overlay mounts, focuses its query field and
    // registers the replace actions.
    vcx.dispatch_action(tw_app::Replace);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(!editor_focused(&view, vcx), "the query field holds focus");
    vcx.simulate_input("foo");
    vcx.simulate_keystrokes("tab");
    vcx.simulate_input("baz");
    vcx.run_until_parked();
    let (query, _, ranges, _, _, replace_mode) = search_snapshot(&view, vcx);
    assert_eq!(query, "foo");
    assert_eq!(&ranges, &[0..3, 8..11, 12..15]);
    assert!(replace_mode, "the overlay is in replace mode");

    // Replace every match: the whole edit lands as one undoable transaction.
    vcx.dispatch_action(ReplaceAll);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "baz bar baz\nbaz", "replace all rewrites every match");

    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes(&primary_shortcut("z"));
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "replace all undoes as one step");

    // Replace-next rewrites a single occurrence per invocation; the session
    // survived the undo, so the current match is the first "foo" again.
    vcx.dispatch_action(ReplaceNext);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "baz bar foo\nfoo", "replace next rewrites one match");
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes(&primary_shortcut("z"));
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "replace next undoes as one step");
}

#[gpui::test]
fn search_and_replace_handle_cjk_and_case_sensitive_queries(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let doc = "你好 世界 你好\nIs is IS";
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(doc.to_string(), window, cx)
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::Find);
    vcx.run_until_parked();
    // Case-sensitive query through the public search API: only exact-case
    // occurrences match, and CJK ranges cut on character boundaries.
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_search_query("你好", false, cx);
            });
        });
    });
    vcx.run_until_parked();
    let (query, label, ranges, _, _, _) = search_snapshot(&view, vcx);
    assert_eq!(query, "你好");
    assert_eq!(&ranges, &[0..6, 14..20], "CJK matches are 6 bytes each");
    assert_eq!(label, "1/2");

    // Replacing the current match moves the caret right after the inserted
    // text (0-based UTF-16 column 2 = after the two chars of 再见).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                assert!(editor.replace_current_search_match("再见", window, cx));
            });
        });
    });
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "再见 世界 你好\nIs is IS");
    let (line, character) = vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            let position = view.editor_entity().read(cx).cursor_position();
            (position.line, position.character)
        })
    });
    assert_eq!(
        (line, character),
        (0, 2),
        "the caret follows the replacement"
    );

    // One undo restores the pre-replacement text.
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes(&primary_shortcut("z"));
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "a single replace undoes as one step");

    // Replace all across the CJK occurrences.
    let replaced = vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.replace_all_search_matches("再见", window, cx)
            })
        })
    });
    assert_eq!(replaced, 2);
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "再见 世界 再见\nIs is IS");
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.simulate_keystrokes(&primary_shortcut("z"));
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, doc, "replace all undoes as one step");

    // Case mode: case-sensitive matching finds only the exact-case "is",
    // case-insensitive matching finds all three spellings.
    let sensitive = vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_search_query("is", false, cx);
                editor
                    .search_session()
                    .matcher
                    .matched_ranges()
                    .as_ref()
                    .clone()
            })
        })
    });
    assert_eq!(sensitive.len(), 1, "case-sensitive query finds one match");
    assert_eq!(sensitive[0], 24..26, "case-sensitive skips Is and IS");
    let insensitive = vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_search_query("is", true, cx);
                editor
                    .search_session()
                    .matcher
                    .matched_ranges()
                    .as_ref()
                    .clone()
            })
        })
    });
    assert_eq!(
        &insensitive,
        &[21..23, 24..26, 27..29],
        "case-insensitive query finds every spelling"
    );
}
