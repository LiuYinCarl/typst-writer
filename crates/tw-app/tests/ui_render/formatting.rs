//! Formatting and insertion: bold/headings/code blocks, math and snippet actions, insert dialogs, the template picker, image insert safety, and the modal guard.

use gpui::{Modifiers, TestAppContext, px, size};

use super::*;

#[gpui::test]
fn template_picker_opens_from_the_menu_action_and_picks(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("template-picker-overlay").is_none());

    vcx.dispatch_action(tw_app::NewFromTemplate);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("template-picker-overlay")
        .expect("template picker overlay after NewFromTemplate");

    // Picking the first template loads it as the document and closes the
    // picker; the editor keeps the template content.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let first = &tw_app::templates::all()[0];
            let text = tw_app::templates::content(first.id).to_string();
            view.load_document(text, None, window, cx);
            view.close_template_picker_for_testing();
        });
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("template-picker-overlay").is_none(),
        "picker should close after picking"
    );
    let _ = overlay;
}

#[gpui::test]
fn template_picker_preserves_selection_after_thumbnails_arrive(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::NewFromTemplate);
    let _ = draw(vcx);
    // Move away from the first template before the background thumbnails land.
    vcx.simulate_keystrokes("down");
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    let _ = draw(vcx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    let expected = tw_app::templates::content(tw_app::templates::all()[2].id);
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        text, expected,
        "thumbnail updates must not reset the selected template"
    );
}

#[gpui::test]
fn template_picker_keyboard_navigation_keeps_selection_visible(cx: &mut TestAppContext) {
    let (_, vcx) = setup(cx);
    vcx.simulate_resize(size(px(800.), px(520.)));
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::NewFromTemplate);
    let _ = draw(vcx);
    for _ in 0..6 {
        vcx.simulate_keystrokes("down");
    }
    vcx.run_until_parked();
    let _ = draw(vcx);

    let list = vcx
        .debug_bounds("template-dialog-list")
        .expect("template list bounds");
    let row = vcx
        .debug_bounds("template-row-slides")
        .expect("selected template row bounds");
    let epsilon = px(0.5);
    assert!(
        row.origin.y >= list.origin.y - epsilon
            && row.origin.y + row.size.height <= list.origin.y + list.size.height + epsilon,
        "selected row must be scrolled into view: list={list:?}, row={row:?}"
    );
}

#[gpui::test]
fn toggle_bold_wraps_the_selection(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // Type a word, select it, then toggle bold through the real keybinding.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.replace("你好 world".to_string(), window, cx);
                editor.set_selections(vec![(0..6, false)], cx); // 你好 = 6 bytes
            });
        });
    });

    vcx.simulate_keystrokes(&primary_shortcut("b"));
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.contains("*你好* world"),
        "the bold shortcut should wrap the CJK selection: {text}"
    );

    // Second toggle unwraps instead of nesting.
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                // Select the inner 你好 (bytes 1..7) inside `*你好*`.
                editor.set_selections(vec![(1..7, false)], cx);
            });
        });
    });
    vcx.simulate_keystrokes(&primary_shortcut("b"));
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("你好 world"),
        "second bold shortcut should unwrap: {text}"
    );
}

#[gpui::test]
fn heading_promote_demote_and_code_block_edit_the_document(cx: &mut TestAppContext) {
    use tw_app::{CodeBlock, HeadingDemote, HeadingPromote};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // A two-line document with the heading line selected (== 二级标题 is
    // 15 bytes).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("== 二级标题\n正文段落".to_string(), window, cx);
                editor.set_selections(vec![(0..15, false)], cx);
            });
        });
    });

    // Demote deepens the heading by one level: == becomes ===.
    vcx.dispatch_action(HeadingDemote);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("=== 二级标题\n正文段落"),
        "demote should deepen the heading: {text}"
    );

    // Promote flattens it back, one level per call.
    vcx.dispatch_action(HeadingPromote);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("== 二级标题\n正文段落"),
        "promote should flatten the heading: {text}"
    );

    // The code block command fences the covered line verbatim.
    vcx.dispatch_action(CodeBlock);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("```\n== 二级标题\n```\n正文段落"),
        "code block should fence the covered lines: {text}"
    );

    // Fences do not nest: with a fence line covered the command is a no-op.
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_selections(vec![(0..3, false)], cx); // the opening fence
            });
        });
    });
    vcx.dispatch_action(CodeBlock);
    vcx.run_until_parked();
    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("```\n== 二级标题\n```\n正文段落"),
        "a fence-covered selection must not nest fences: {text}"
    );
}

#[test]
fn link_snippet_and_table_skeleton_shape_their_output() {
    // The link call embeds the URL in a string literal and the display
    // text in a content block.
    assert_eq!(
        tw_app::link_dialog::link_snippet("https://typst.app", "官网"),
        "#link(\"https://typst.app\")[官网]"
    );
    // An empty display text falls back to the URL, so the link renders
    // something visible; quotes in the URL must not terminate the literal.
    assert_eq!(
        tw_app::link_dialog::link_snippet("https://typst.app", "  "),
        "#link(\"https://typst.app\")[https://typst.app]"
    );
    assert_eq!(
        tw_app::link_dialog::link_snippet("a\"b", "t"),
        "#link(\"a\\\"b\")[t]"
    );
    assert_eq!(tw_app::link_dialog::parse_link_request("   ", "x"), None);

    // The table skeleton carries the requested shape and a header row.
    let skeleton = tw_markup::insert::table_skeleton(3, 2);
    assert_eq!(
        skeleton,
        "#table(\n  columns: 2,\n  rows: 3,\n  [表头 1], [表头 2],\n  [ ], [ ],\n  [ ], [ ],\n)"
    );
    let big = tw_markup::insert::table_skeleton(4, 5);
    assert_eq!(
        big.matches("[表头").count(),
        5,
        "one header cell per column"
    );
    assert_eq!(
        big.matches("[ ]").count(),
        15,
        "three data rows times five columns"
    );
}

#[gpui::test]
fn inline_math_inserts_snippet_and_parks_the_cursor_inside(cx: &mut TestAppContext) {
    use tw_app::InlineMath;
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("正文".to_string(), window, cx);
                editor.set_selections(vec![(0..0, false)], cx);
            });
        });
    });

    vcx.dispatch_action(InlineMath);
    vcx.run_until_parked();
    let (text, selection) = vcx.update(|_, cx| {
        view.read_with(cx, |view, cx| {
            let text = view.editor_text(cx);
            let selection = view
                .editor_entity()
                .read(cx)
                .selections()
                .first()
                .map(|(range, _)| range.clone())
                .expect("a selection");
            (text, selection)
        })
    });
    assert!(
        text.starts_with("$$正文"),
        "行内公式 should insert the snippet at the caret: {text}"
    );
    assert_eq!(
        selection,
        1..1,
        "the cursor must sit between the dollars, not after the snippet"
    );
}

#[gpui::test]
fn insert_menu_snippet_actions_edit_the_document(cx: &mut TestAppContext) {
    use tw_app::{BlockMath, InsertHorizontalRule, InsertOutline};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("A".to_string(), window, cx);
                editor.set_selections(vec![(1..1, false)], cx);
            });
        });
    });

    // Each snippet lands at the caret. Block math parks the caret inside
    // the block, so the other two snippets go to the end of the document
    // first, the way a user would place it.
    vcx.dispatch_action(InsertOutline);
    vcx.run_until_parked();
    vcx.dispatch_action(InsertHorizontalRule);
    vcx.run_until_parked();
    let length = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx).len()));
    vcx.update(|_window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_selections(vec![(length..length, false)], cx);
            });
        });
    });
    vcx.dispatch_action(BlockMath);
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        text, "A#outline(depth: 3)#line(length: 100%)$ \n \n$",
        "outline, horizontal rule and block math insert at the caret: {text}"
    );
    assert!(
        !text.contains('|'),
        "no cursor marker may leak into the document: {text}"
    );
}

#[gpui::test]
fn toolbar_math_button_dispatches_block_math_at_the_caret(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("A".to_string(), window, cx);
                editor.set_selections(vec![(1..1, false)], cx);
            });
        });
    });

    let math_button = vcx.debug_bounds("btn-math").expect("toolbar math button");
    vcx.simulate_click(math_button.center(), Modifiers::none());
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("A$ \n"),
        "the toolbar button must insert the block math skeleton at the caret: {text}"
    );
}

#[gpui::test]
fn insert_link_opens_the_dialog_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("link-dialog-overlay").is_none());

    // The 链接… command mounts the link dialog over the workspace.
    vcx.dispatch_action(tw_app::InsertLink);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("link-dialog-overlay")
        .expect("link dialog overlay after InsertLink");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "dialog must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the dialog UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_link_dialog_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("link-dialog-overlay").is_none(),
        "dialog should close via the test hook"
    );
}

#[gpui::test]
fn insert_link_uses_the_edited_display_text_for_a_selection(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("旧文字".to_string(), window, cx);
                editor.set_selections(vec![(0..9, false)], cx);
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::InsertLink);
    let _ = draw(vcx);
    vcx.simulate_input("https://example.com");
    let text_input = vcx
        .debug_bounds("link-text-input")
        .expect("link text input");
    vcx.simulate_click(text_input.center(), Modifiers::none());
    vcx.simulate_keystrokes(&primary_shortcut("a"));
    vcx.simulate_input("新文字");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(text, "#link(\"https://example.com\")[新文字]");
}

#[gpui::test]
fn modal_dialog_blocks_background_actions_and_other_dialogs(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("abc".to_string(), window, cx);
                editor.set_selections(vec![(0..3, false)], cx);
            });
        });
    });
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::InsertLink);
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("link-dialog-overlay").is_some());
    let before = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));

    vcx.dispatch_action(tw_app::ToggleBold);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        before,
        "formatting shortcuts must not edit the document behind a modal"
    );

    vcx.dispatch_action(tw_app::GotoLine);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("goto-line-overlay").is_none(),
        "a second modal must not stack over the first"
    );
    assert!(vcx.debug_bounds("link-dialog-overlay").is_some());

    vcx.dispatch_action(tw_app::New);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        before,
        "file actions must not replace the document behind a modal"
    );
    assert!(vcx.debug_bounds("link-dialog-overlay").is_some());

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("link-dialog-overlay").is_none());
    assert!(editor_focused(&view, vcx));
}

#[gpui::test]
fn stale_image_copy_cannot_modify_a_switched_document(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc_a = dir.path().join("a.typ");
    let doc_b = dir.path().join("b.typ");
    std::fs::write(&doc_a, "= A\n").unwrap();
    std::fs::write(&doc_b, "= B\n").unwrap();
    let destination = dir.path().join("assets/pic.png");

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc_a.clone());
    let old_generation =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_generation_for_testing()));

    open_recent(vcx, doc_b.clone());
    let before = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish_image_insert_for_testing(
                old_generation,
                &doc_a,
                destination.clone(),
                window,
                cx,
            );
        });
    });
    let after_stale = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        after_stale, before,
        "a copy started for an old document must not edit the new one"
    );

    let current_generation =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_generation_for_testing()));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.finish_image_insert_for_testing(
                current_generation,
                &doc_b,
                destination,
                window,
                cx,
            );
        });
    });
    let after_current = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        after_current.contains("#image(\"assets/pic.png\""),
        "the active document still accepts its completed image copy: {after_current}"
    );
}

#[gpui::test]
fn insert_table_opens_the_dialog_overlay_and_closes(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("table-dialog-overlay").is_none());

    // The 表格… command mounts the table dialog over the workspace.
    vcx.dispatch_action(tw_app::InsertTable);
    let _ = draw(vcx);
    let overlay = vcx
        .debug_bounds("table-dialog-overlay")
        .expect("table dialog overlay after InsertTable");
    assert!(
        overlay.size.width > px(0.0) && overlay.size.height > px(0.0),
        "dialog must be laid out: {overlay:?}"
    );

    // The test hook closes it without driving the dialog UI.
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_table_dialog_for_testing());
    });
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("table-dialog-overlay").is_none(),
        "dialog should close via the test hook"
    );
}

#[gpui::test]
fn format_toolbar_renders_with_buttons_below_the_tab_strip(cx: &mut TestAppContext) {
    let (_, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    let ribbon = vcx
        .debug_bounds("ribbon")
        .expect("format toolbar container bounds");
    assert!(
        ribbon.size.width > px(0.0) && ribbon.size.height > px(0.0),
        "the toolbar must be laid out: {ribbon:?}"
    );

    // One representative button per group: headings, character styles,
    // math, quick symbols and the insert commands.
    for name in [
        "ribbon-heading-1",
        "ribbon-bold",
        "ribbon-inline-math",
        "ribbon-sym-alpha",
        "ribbon-text-color",
    ] {
        let bounds = vcx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} button bounds"));
        assert!(bounds.size.width > px(0.0), "{name} must be laid out");
        assert!(
            bounds.origin.y >= ribbon.origin.y
                && bounds.origin.y + bounds.size.height <= ribbon.origin.y + ribbon.size.height,
            "{name} must sit inside the toolbar: button={bounds:?}, ribbon={ribbon:?}"
        );
    }
}

#[gpui::test]
fn toolbar_bold_button_wraps_the_selection(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // Type a word and select it (词 = 3 bytes).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("词".to_string(), window, cx);
                editor.set_selections(vec![(0..3, false)], cx);
            });
        });
    });

    let bold = vcx
        .debug_bounds("ribbon-bold")
        .expect("toolbar bold button");
    vcx.simulate_click(bold.center(), Modifiers::none());
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        text, "*词*",
        "the ribbon bold button wraps the selection: {text}"
    );
    assert!(
        editor_focused(&view, vcx),
        "clicking a ribbon button must not steal the editor's focus"
    );
}

#[gpui::test]
fn toolbar_heading_button_turns_the_line_into_a_heading(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    // A two-line document with the first line covered (标题行 = 9 bytes).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("标题行\n正文".to_string(), window, cx);
                editor.set_selections(vec![(0..9, false)], cx);
            });
        });
    });

    let heading = vcx
        .debug_bounds("ribbon-heading-1")
        .expect("toolbar heading button");
    vcx.simulate_click(heading.center(), Modifiers::none());
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert!(
        text.starts_with("= 标题行\n正文"),
        "the ribbon heading button prefixes the line with `= `: {text}"
    );
}

#[gpui::test]
fn toolbar_symbol_button_inserts_at_the_caret(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value("A".to_string(), window, cx);
                editor.set_selections(vec![(1..1, false)], cx);
            });
        });
    });

    let alpha = vcx
        .debug_bounds("ribbon-sym-alpha")
        .expect("toolbar alpha button");
    vcx.simulate_click(alpha.center(), Modifiers::none());
    vcx.run_until_parked();

    let text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    assert_eq!(
        text, "Aα",
        "the ribbon symbol button inserts the character at the caret: {text}"
    );
}
