//! Split view: two document groups editing independently, focus driving the preview, and tab/close chains staying within their group.

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};

use super::*;

/// The「分屏」toggle: the secondary group appears beside the primary one,
/// starts on a document the primary group is not showing, edits in both
/// groups stay independent (buffers, undo and dirty marks), and collapsing
/// via the group's close button restores the single group without losing
/// either document's state.
#[gpui::test]
fn split_view_shows_two_documents_and_edits_independently(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());

    // The split starts closed; the secondary pane does not exist.
    assert!(!vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())));
    assert!(vcx.debug_bounds("editor-pane-secondary").is_none());

    // cmd-\ opens the split through the real keybinding.
    let split_key = if cfg!(target_os = "macos") {
        "cmd-\\"
    } else {
        "ctrl-\\"
    };
    vcx.simulate_keystrokes(split_key);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())),
        "the keybinding opens the split"
    );
    assert!(
        vcx.debug_bounds("editor-pane-secondary").is_some(),
        "the secondary group renders"
    );

    // Tab 2 (beta) is active in the primary group, so the secondary group
    // starts on a different document (the demo tab or alpha).
    let (primary, secondary) = vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            (
                view.active_tab_for_testing(),
                view.secondary_active_for_testing(),
            )
        })
    });
    assert_ne!(
        Some(primary),
        secondary,
        "the two groups never show one document: primary={primary}, secondary={secondary:?}"
    );
    let secondary = secondary.expect("a second document is open");

    // Editing one group never touches the other's buffer or dirty mark.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let editor = view
                .document_editor_for_testing(primary)
                .expect("primary doc");
            editor.update(cx, |ed, cx| ed.insert("P".to_string(), window, cx));
        });
    });
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let editor = view
                .document_editor_for_testing(secondary)
                .expect("secondary doc");
            editor.update(cx, |ed, cx| ed.insert("S".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    let primary_text = document_text(&view, vcx, primary);
    let secondary_text = document_text(&view, vcx, secondary);
    assert!(
        primary_text.starts_with("P"),
        "primary edit landed: {primary_text}"
    );
    assert!(
        secondary_text.starts_with("S"),
        "secondary edit landed independently: {secondary_text}"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(primary)))
            == Some(true),
        "the primary group's document carries its own dirty mark"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_dirty_for_testing(secondary)))
            == Some(true),
        "the secondary group's document carries its own dirty mark"
    );

    // The group's own close button collapses the split; both documents
    // keep their edited buffers.
    let close = vcx
        .debug_bounds("close-secondary-pane")
        .expect("collapse button");
    vcx.simulate_click(close.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())),
        "the collapse button closes the split"
    );
    assert!(
        vcx.debug_bounds("editor-pane-secondary").is_none(),
        "the secondary pane is gone after collapsing"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
            .is_none()
    );
    assert_eq!(document_text(&view, vcx, primary), primary_text);
    assert_eq!(document_text(&view, vcx, secondary), secondary_text);
    assert!(
        vcx.debug_bounds("editor-pane").is_some(),
        "the single group remains usable"
    );
    assert!(vcx.debug_bounds("preview-pane").is_some());

    // Reopening the split works again.
    vcx.simulate_keystrokes(split_key);
    vcx.run_until_parked();
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_open_for_testing())));
}

/// The right group carries its own footer like the left one: it hugs the
/// group's bottom edge and shows a cursor label bound to the right group's
/// own document, so a tab switch inside the group moves the label with it.
#[gpui::test]
fn secondary_group_footer_tracks_its_own_document(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    // "= alpha\n第一行\n" is 17 bytes, so line 3 starts at byte 18.
    std::fs::write(&alpha, "= alpha\n第一行\n第二行\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    // documents: 0 = demo, 1 = alpha, 2 = beta (active).

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    let _ = draw(vcx);

    // The footer sits at the right group's bottom edge, and the label is
    // rendered inside the strip.
    let pane = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    let footer = vcx
        .debug_bounds("editor-footer-secondary")
        .expect("secondary footer bounds");
    assert!(
        (footer.bottom() - pane.bottom()).abs() < px(4.0),
        "the right footer must reach the pane's bottom edge: pane {pane:?}, footer {footer:?}"
    );
    let label = vcx
        .debug_bounds("cursor-status-secondary")
        .expect("secondary cursor label bounds");
    assert!(
        label.origin.y >= footer.origin.y && label.bottom() <= footer.bottom(),
        "the label lives inside the footer: footer {footer:?}, label {label:?}"
    );

    // Move the right group onto alpha through its own tab strip: the label
    // re-binds to the newly shown document (caret at its start).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.switch_secondary_tab_for_testing(1, window, cx)
        });
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    let label_text = vcx
        .update(|_, cx| view.read_with(cx, |view, cx| view.secondary_cursor_label_for_testing(cx)));
    assert_eq!(
        label_text, "行 1，列 1",
        "the label follows the group's tab switch"
    );

    // Park the right group's caret on alpha's third line: the label moves
    // with it. ("= alpha\n第一行\n" is 17 bytes; line 3 starts at 18.)
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let editor = view.document_editor_for_testing(1).expect("alpha document");
            editor.update(cx, |ed, cx| ed.set_selections(vec![(18..18, false)], cx));
        });
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    let label_text = vcx
        .update(|_, cx| view.read_with(cx, |view, cx| view.secondary_cursor_label_for_testing(cx)));
    assert_eq!(
        label_text, "行 3，列 1",
        "the label tracks the group's caret"
    );

    // Moving the right group back onto the demo tab re-binds the label to
    // that document's own caret (untouched at its start).
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.switch_secondary_tab_for_testing(0, window, cx)
        });
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    let label_text = vcx
        .update(|_, cx| view.read_with(cx, |view, cx| view.secondary_cursor_label_for_testing(cx)));
    assert_eq!(
        label_text, "行 1，列 1",
        "switching tabs back re-binds the label to the other document"
    );
}

/// With the right group on its empty placeholder (a single open document
/// leaves it nothing of its own to show), the footer strip stays so the
/// group's height does not jump when a tab moves in, but it carries no
/// cursor label: there is no document to report a caret for.
#[gpui::test]
fn secondary_placeholder_footer_stays_without_a_cursor_label(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    let _ = draw(vcx);

    vcx.dispatch_action(tw_app::ToggleSplit);
    vcx.run_until_parked();
    let _ = draw(vcx);

    assert!(
        vcx.update(|_, cx| {
            _view.read_with(cx, |view, _| view.secondary_active_for_testing().is_none())
        }),
        "a single document leaves the right group on its placeholder"
    );
    let pane = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    let footer = vcx
        .debug_bounds("editor-footer-secondary")
        .expect("secondary footer bounds");
    assert!(
        (footer.bottom() - pane.bottom()).abs() < px(4.0),
        "the placeholder footer hugs the pane's bottom edge: pane {pane:?}, footer {footer:?}"
    );
    assert!(
        vcx.debug_bounds("cursor-status-secondary").is_none(),
        "the placeholder footer shows no cursor label"
    );
}

/// Focus drives the entry-following surfaces: clicking into the secondary
/// group moves the preview and the status bar onto its document, and a
/// pinned entry outranks the focus -- the preview stays on the pinned
/// document no matter which group holds the focus.
#[gpui::test]
fn split_focus_switch_drives_preview_and_respects_the_pin(cx: &mut TestAppContext) {
    use tw_app::PinPreviewEntry;

    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= 单页\n正文内容\n").unwrap();
    eight_page_document(&beta);

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    wait_until(&view, vcx, "beta compiles to eight pages", |view| {
        view.preview_page_count_for_testing() == 8
    });

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    let _ = draw(vcx);
    // The primary group holds beta; the secondary group shows another
    // document, and the focus is still with the primary group.
    assert!(!vcx.update(|_, cx| {
        view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
    }));
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        8,
        "with the focus on the primary group the preview follows it"
    );

    // Press into the secondary group's editor: it becomes the focused
    // group, and the preview moves onto its document.
    let secondary_pane = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    vcx.simulate_click(
        point(
            secondary_pane.center().x,
            secondary_pane.origin.y + px(200.0),
        ),
        Modifiers::none(),
    );
    vcx.run_until_parked();
    assert!(
        vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "pressing into the secondary group focuses it"
    );
    // The demo document (one page) sits on tab 0 and starts in the
    // secondary group; its untitled buffer cannot pin, so move the group
    // onto alpha (tab 1) through its own tab strip before pinning.
    let alpha_tab = vcx
        .debug_bounds("secondary-tab-1")
        .expect("alpha tab bounds");
    vcx.simulate_click(alpha_tab.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(1),
        "the secondary group's tab strip switched to alpha"
    );
    wait_until(
        &view,
        vcx,
        "the preview follows the focused group",
        |view| view.preview_page_count_for_testing() == 1,
    );
    let focused_pages =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing()));
    let focused_stats =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_document_stats_for_testing()));
    let secondary = vcx
        .update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
        .expect("the secondary group shows a document");
    let secondary_stats = vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            view.document_stats_for_testing(secondary)
                .expect("secondary document stats")
        })
    });
    assert_eq!(
        focused_stats, secondary_stats,
        "the status bar reports the focused group's document"
    );

    // Pin the focused (secondary) document, then switch focus back to the
    // primary group: the preview must stay on the pinned entry.
    vcx.dispatch_action(PinPreviewEntry);
    wait_until(&view, vcx, "the pin registers", |view| {
        view.pinned_entry_for_testing().is_some()
    });
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        focused_pages,
        "the pinned entry is the document the preview already showed"
    );
    let pinned_pages = focused_pages;

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_primary_pane_for_testing(window, cx)
        });
    });
    vcx.run_until_parked();
    assert!(!vcx.update(|_, cx| {
        view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
    }));
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.preview_page_count_for_testing())),
        pinned_pages,
        "the pinned entry outranks the focused group"
    );

    // Unpinning hands the preview to the focused (primary) group's
    // document again: beta's eight pages.
    vcx.dispatch_action(tw_app::UnpinPreviewEntry);
    wait_until(&view, vcx, "the preview returns to beta", |view| {
        view.preview_page_count_for_testing() == 8
    });
}

/// The two groups draw from one document pool: switching the primary group
/// onto the document the secondary group shows swaps the pointers, closing
/// the focused group's document (cmd-w) closes exactly that one, and the
/// secondary group's tab strip drives its own pointer without resetting
/// the primary group.
#[gpui::test]
fn split_tab_and_close_chains_stay_on_their_group(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    // documents: 0 = demo, 1 = alpha, 2 = beta (active).

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    vcx.run_until_parked();
    let secondary = vcx
        .update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
        .expect("the secondary group starts on a document");
    assert_ne!(secondary, 2);

    // The secondary group's own tab strip moves only its pointer: the
    // primary group's active tab stays put.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.switch_secondary_tab_for_testing(0, window, cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(0),
        "the secondary group switched tabs"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "the primary group was not reset"
    );
    assert!(
        vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "switching the secondary tab focuses it"
    );
    assert_eq!(
        document_text(&view, vcx, 0),
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "the entry surfaces follow the secondary group's document"
    );

    // Clicking the left group's tab that the right group shows swaps the
    // pointers instead of duplicating one editor.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(0, window, cx));
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(2),
        "the previous primary document moved to the secondary group"
    );

    // cmd-w closes the focused group's document only. Hand the focus back
    // to the secondary group (showing beta); the primary group keeps alpha.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_secondary_pane_for_testing(window, cx)
        });
    });
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::Close);
    vcx.run_until_parked();
    assert!(
        !vcx.has_pending_prompt(),
        "a clean document closes without asking"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "the focused group's document is gone"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view
            .document_text_for_testing(1, cx)
            .as_deref()
            == Some("= alpha\n"))),
        "the primary group's document survived"
    );

    // Collapsing the split after the pool shrank still works and leaves a
    // usable single group.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(false, window, cx)
        });
    });
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing()))
            .is_none()
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0,
        "the primary group's context survived the close and collapse"
    );
    assert_eq!(
        document_text(&view, vcx, 1),
        "= alpha\n",
        "no state was lost across the split lifecycle"
    );
}

/// Dragging a tab between the two groups migrates the document: the target
/// group's pointer takes it, the source group inherits the target's
/// previous document (the same swap a click on the other group's tab
/// performs), the focus lands on the target group with the preview
/// following it, and a background tab moves without touching either
/// group's current document.
#[gpui::test]
fn tab_drag_migrates_documents_between_groups(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    // documents: 0 = demo, 1 = alpha, 2 = beta (active).
    let beta_id = document_id(&view, vcx, 2);

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    vcx.run_until_parked();
    // The primary group holds beta and the secondary group starts on the
    // demo tab.
    assert!(!group_of(&view, vcx, 2), "beta starts in the primary group");
    assert!(
        group_of(&view, vcx, 0),
        "the demo tab starts in the secondary group"
    );

    // Drop beta (the primary group's document) onto the secondary group:
    // the pointers swap, the focus follows the target group, and the entry
    // surfaces land on the migrated document.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.move_document_between_groups_for_testing(beta_id, true, window, cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(2),
        "the secondary group now shows beta"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0,
        "the primary group inherited the secondary group's previous document"
    );
    assert!(
        vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "the focus follows the target group"
    );
    assert_eq!(
        document_text(&view, vcx, 2),
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "the entry surfaces follow the migrated document"
    );

    // Drop beta back onto the primary group: the pointers swap again.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.move_document_between_groups_for_testing(beta_id, false, window, cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "the primary group shows beta again"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(0),
        "the secondary group inherited the primary group's previous document"
    );
    assert!(
        !vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "the focus follows the primary target"
    );

    // Alpha is now a background tab (shown by neither group); dragging it
    // to the secondary group moves only the right group's pointer.
    let alpha_id = document_id(&view, vcx, 1);
    assert!(
        !group_of(&view, vcx, 1),
        "alpha is a background tab: the pointers name other documents"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.move_document_between_groups_for_testing(alpha_id, true, window, cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2,
        "a background migration leaves the primary group alone"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(1),
        "the secondary group shows the migrated background tab"
    );

    // Dropping a document onto the group that already holds it is a
    // cancellation: nothing moves and the focus stays put.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus_primary_pane_for_testing(window, cx)
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.move_document_between_groups_for_testing(beta_id, false, window, cx)
        });
    });
    vcx.run_until_parked();
    assert!(
        !vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "a same-group drop changes nothing"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        2
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(1),
        "a same-group drop leaves both pointers alone"
    );
}

/// The pool's only document cannot migrate: a group can never show
/// nothing, so the refusal leaves both pointers untouched and surfaces a
/// notice instead of conjuring a fresh tab out of a drag.
#[gpui::test]
fn tab_drag_refuses_to_migrate_the_last_document(cx: &mut TestAppContext) {
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    let _ = draw(vcx);

    vcx.update(|window, cx| {
        _view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    vcx.run_until_parked();
    let demo_id = vcx
        .update(|_, cx| _view.read_with(cx, |view, _| view.document_id_for_testing(0)))
        .expect("the demo tab's id");

    vcx.update(|window, cx| {
        _view.update(cx, |view, cx| {
            view.move_document_between_groups_for_testing(demo_id, true, window, cx)
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| _view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        None,
        "the single document stays in the primary group"
    );
    assert_eq!(
        vcx.update(|_, cx| _view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0
    );
    assert!(
        !vcx.update(
            |_, cx| _view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "a refused migration does not move the focus"
    );
    let notice = vcx.update(|_, cx| {
        _view.read_with(cx, |view, _| {
            view.command_notice_for_testing(cx)
                .map(|(_, message)| message)
        })
    });
    assert!(
        notice
            .as_ref()
            .is_some_and(|message| message.contains("无法迁移")),
        "the refusal surfaces a notice: {notice:?}"
    );
}

/// The drag gesture end to end: pressing a tab and moving past the drag
/// threshold lifts it (the workspace records the drag), moving over the
/// other group claims the hover, and releasing there migrates the
/// document; releasing over the group the document lives in cancels; a
/// plain press-release without movement still selects the tab.
#[gpui::test]
fn tab_drag_gesture_moves_a_document_between_groups(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n").unwrap();
    std::fs::write(&beta, "= beta\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(800.)));
    close_tree_panel(&view, vcx);
    open_recent(vcx, alpha.clone());
    open_recent(vcx, beta.clone());
    // documents: 0 = demo, 1 = alpha, 2 = beta (active).
    let beta_id = document_id(&view, vcx, 2);

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    vcx.run_until_parked();
    let _ = draw(vcx);

    // Press the beta tab left of its close button and move past the drag
    // threshold: the drag lifts, with no group hovered yet.
    let tab = vcx.debug_bounds("doc-tab-2").expect("beta tab bounds");
    let grab = point(tab.origin.x + tab.size.width * 0.25, tab.center().y);
    let secondary = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    let target = point(
        secondary.center().x,
        secondary.origin.y + secondary.size.height * 0.4,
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
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_drag_for_testing())),
        Some((beta_id, false, None)),
        "the drag lifted with no group hovered yet"
    );
    // The lifted tab dims in its own strip, and no group is receptive yet
    // (no hover claim, so no edge highlight either).
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view
            .tab_drag_source_for_testing(beta_id, false))),
        "the primary strip's beta tab is the drag source"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_drag_receptive_for_testing(true))),
        "no hovered group yet, so none is receptive"
    );
    assert!(vcx.debug_bounds("tab-drag-highlight").is_none());
    assert!(vcx.debug_bounds("tab-drag-highlight-secondary").is_none());

    // Move over the secondary group: it claims the hover.
    vcx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_drag_for_testing())),
        Some((beta_id, false, Some(true))),
        "the secondary group claims the hover"
    );
    // The hovered target group shows the edge highlight; the source group
    // stays unreceptive while the document still lives there.
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_drag_receptive_for_testing(true))),
        "the secondary group would receive the drop"
    );
    assert!(
        !vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.tab_drag_receptive_for_testing(false))
        ),
        "the source group never highlights"
    );
    assert!(
        vcx.debug_bounds("tab-drag-highlight-secondary").is_some(),
        "the target group's edge highlight renders"
    );
    assert!(
        vcx.debug_bounds("tab-drag-highlight").is_none(),
        "the source group carries no highlight"
    );

    // Release over the secondary group: beta migrates, the pointers swap,
    // the focus follows the target group, and the drag state is cleared.
    vcx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view
            .read_with(cx, |view, _| view.tab_drag_for_testing())
            .is_none()),
        "the release clears the drag state"
    );
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("tab-drag-highlight-secondary").is_none());
    assert!(vcx.debug_bounds("tab-drag-highlight").is_none());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(2),
        "the drop migrates beta into the secondary group"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0,
        "the primary group inherited the demo tab"
    );
    assert!(
        vcx.update(
            |_, cx| view.read_with(cx, |view, _| view.focused_pane_is_secondary_for_testing())
        ),
        "the focus follows the target group"
    );

    // Drag the beta tab in the secondary strip and drop it back over the
    // group it already lives in: the migration cancels, nothing moves.
    let own_tab = vcx
        .debug_bounds("secondary-tab-2")
        .expect("secondary beta tab bounds");
    let own_grab = point(
        own_tab.origin.x + own_tab.size.width * 0.25,
        own_tab.center().y,
    );
    vcx.simulate_mouse_down(own_grab, MouseButton::Left, Modifiers::none());
    let _ = draw(vcx);
    // The lift itself lands on the same move that starts the drag, so the
    // hover claim only follows on a further move.
    vcx.simulate_mouse_move(
        point(own_grab.x + px(6.0), own_grab.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    vcx.run_until_parked();
    let _ = draw(vcx);
    vcx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_drag_for_testing())),
        Some((beta_id, true, Some(true))),
        "the secondary drag is in flight over its own group"
    );
    vcx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view
            .read_with(cx, |view, _| view.tab_drag_for_testing())
            .is_none()),
        "the same-group release clears the drag state"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.secondary_active_for_testing())),
        Some(2),
        "the same-group drop moved nothing"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        0
    );

    // A plain press-release without movement still selects the tab.
    let alpha_tab = vcx.debug_bounds("doc-tab-1").expect("alpha tab bounds");
    vcx.simulate_click(alpha_tab.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_tab_for_testing())),
        1,
        "clicking a tab still selects it after drags"
    );
}

/// The stable id of the tab at `ix`.
fn document_id(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    ix: usize,
) -> u64 {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, _| view.document_id_for_testing(ix))
            .expect("tab id")
    })
}

/// Whether the tab at `ix` currently lives in the secondary group.
fn group_of(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    ix: usize,
) -> bool {
    vcx.update(|_, cx| {
        view.read_with(cx, |view, _| {
            view.document_group_is_secondary_for_testing(ix)
        })
    })
}

/// The「分屏方向」commands shape the two group containers only: vertical
/// stacks them (the left group on top, the right group below) at the
/// editor area's full width, horizontal keeps them side by side sharing
/// the height. The directory tree stays a left column in both directions.
#[gpui::test]
fn split_direction_switches_between_side_by_side_and_stacked(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1400.), px(900.)));
    close_tree_panel(&view, vcx);
    let _ = draw(vcx);

    // The direction starts horizontal and the split closed.
    assert!(!vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_vertical_for_testing())));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_split_view_for_testing(true, window, cx)
        });
    });
    vcx.run_until_parked();

    // Switch to vertical through the menu command's action.
    vcx.dispatch_action(tw_app::SplitVertical);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_vertical_for_testing())));

    let primary = vcx
        .debug_bounds("editor-pane")
        .expect("primary pane bounds");
    let secondary = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    assert!(
        secondary.origin.y >= primary.origin.y + primary.size.height - px(2.0),
        "vertical: the right group sits below the left one: primary {primary:?}, secondary {secondary:?}"
    );
    assert!(
        (secondary.size.width - primary.size.width).abs() < px(2.0),
        "vertical: the groups share the full width: primary {primary:?}, secondary {secondary:?}"
    );
    // The right group's footer rides along at its bottom edge.
    let footer = vcx
        .debug_bounds("editor-footer-secondary")
        .expect("secondary footer bounds");
    assert!(
        (footer.bottom() - secondary.bottom()).abs() < px(4.0),
        "vertical: the right footer hugs its group's bottom edge: pane {secondary:?}, footer {footer:?}"
    );

    // The tree still anchors the left edge and spans the stacked groups'
    // combined height.
    open_tree_panel(&view, vcx);
    let tree = vcx.debug_bounds("tree-panel").expect("tree panel bounds");
    let primary = vcx
        .debug_bounds("editor-pane")
        .expect("primary pane bounds");
    let secondary = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    assert!(
        tree.origin.x < primary.origin.x,
        "vertical: the tree stays left of the groups: tree {tree:?}, primary {primary:?}"
    );
    assert!(
        tree.size.height >= primary.size.height + secondary.size.height - px(4.0),
        "vertical: the tree spans the full editor height: tree {tree:?}"
    );

    // Back to horizontal: the groups line up side by side again.
    vcx.dispatch_action(tw_app::SplitHorizontal);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(!vcx.update(|_, cx| view.read_with(cx, |view, _| view.split_vertical_for_testing())));
    let primary = vcx
        .debug_bounds("editor-pane")
        .expect("primary pane bounds");
    let secondary = vcx
        .debug_bounds("editor-pane-secondary")
        .expect("secondary pane bounds");
    assert!(
        secondary.origin.x >= primary.origin.x + primary.size.width - px(2.0),
        "horizontal: the right group sits beside the left one: primary {primary:?}, secondary {secondary:?}"
    );
    assert!(
        (secondary.size.height - primary.size.height).abs() < px(2.0),
        "horizontal: the groups share the height: primary {primary:?}, secondary {secondary:?}"
    );
    let tree = vcx.debug_bounds("tree-panel").expect("tree panel bounds");
    assert!(
        tree.origin.x < primary.origin.x,
        "horizontal: the tree stays left of the groups"
    );
}
