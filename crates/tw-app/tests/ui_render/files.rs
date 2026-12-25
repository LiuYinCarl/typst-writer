//! Document files: recent files, auto save, the unsaved-changes guard, PNG export, and external change detection and reload.

use std::time::{Duration, Instant};

use gpui::{Modifiers, TestAppContext, px, size};
use tw_app::workspace::WorkspaceView;

use super::*;

#[gpui::test]
fn recent_files_flow_from_menu_dispatch_to_clear(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let alpha = dir.path().join("alpha.typ");
    let beta = dir.path().join("beta.typ");
    std::fs::write(&alpha, "= alpha\n第一个\n").unwrap();
    std::fs::write(&beta, "= beta\n第二个\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = draw(vcx);

    // Reveal with no document and clearing an empty list are both no-ops.
    vcx.dispatch_action(tw_app::RevealInFinder);
    vcx.dispatch_action(tw_app::ClearRecentFiles);
    vcx.run_until_parked();
    assert!(
        recent_list(&view, vcx).is_empty(),
        "a fresh workspace records nothing"
    );

    // Opening a document records it in the menu's「打开最近」submenu.
    open_recent(vcx, alpha.clone());
    assert_eq!(recent_list(&view, vcx), vec![alpha.clone()]);
    let menus = vcx.update(|_, cx| cx.get_menus().expect("app menus"));
    let submenu = recent_submenu(&menus);
    let items: Vec<String> = submenu
        .items
        .iter()
        .filter_map(|item| match item {
            gpui::OwnedMenuItem::Action { name, .. } => Some(name.to_string()),
            _ => None,
        })
        .collect();
    assert!(
        items.iter().any(|name| name.contains("alpha.typ")),
        "recent submenu should list alpha.typ: {items:?}"
    );

    // Reopening the other file moves it to the top without dropping the first.
    open_recent(vcx, beta.clone());
    assert_eq!(
        recent_list(&view, vcx),
        vec![beta.clone(), alpha.clone()],
        "most recent first, deduplicated"
    );

    // Clear empties the list and the submenu keeps only the disabled clear
    // item, matching platform conventions.
    vcx.dispatch_action(tw_app::ClearRecentFiles);
    vcx.run_until_parked();
    assert!(recent_list(&view, vcx).is_empty());
}

#[gpui::test]
fn startup_prunes_missing_recent_files_and_persists(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("exists.typ");
    std::fs::write(&existing, "= 保留\n").unwrap();
    let stale = dir.path().join("prune-me-stale.typ");
    let settings_path = dir.path().join("settings.json");
    tw_app::settings::save(
        &settings_path,
        &tw_app::settings::Settings {
            recent_files: vec![stale.clone(), existing.clone()],
            ..tw_app::settings::Settings::default()
        },
    )
    .unwrap();

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        tw_app::register_typst_language(cx);
        cx.set_reduce_motion(true);
    });
    let (view, vcx) = cx.add_window_view(|window, cx| {
        WorkspaceView::with_storage(window, cx, None, Some(settings_path.clone()), None)
    });
    vcx.run_until_parked();

    // The stale entry is gone from the in-memory list...
    let recents = vcx.update(|_, cx| view.read_with(cx, |view, _| view.recent_files().to_vec()));
    assert_eq!(recents, vec![existing.clone()]);
    // ...and the pruned list was persisted back to disk.
    let saved = std::fs::read_to_string(&settings_path).unwrap();
    assert!(!saved.contains("prune-me-stale"), "{saved}");
    assert!(saved.contains("exists.typ"), "{saved}");
}

#[gpui::test]
fn auto_save_writes_back_the_open_document(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= alpha\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());

    // One edit, then the idle wait elapses: the file carries the edit, the
    // workspace is clean again, and the status bar notes the save.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "the edit marks the document dirty"
    );
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    let saved = std::fs::read_to_string(&doc).unwrap();
    assert!(
        saved.contains('x'),
        "auto-save should write the edit: {saved}"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "auto-save clears the dirty mark"
    );
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("auto-saved-note").is_some(),
        "the status bar notes the auto-save while it is fresh"
    );

    // With the switch off, edits stay dirty and never reach the file.
    vcx.dispatch_action(tw_app::ToggleAutoSave);
    vcx.run_until_parked();
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.auto_save_enabled())),
        "the toggle should turn auto-save off"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("y".to_string(), window, cx));
        });
    });
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    let saved = std::fs::read_to_string(&doc).unwrap();
    assert!(
        !saved.contains('y'),
        "auto-save off must not write: {saved}"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
}

#[gpui::test]
fn auto_save_skips_untitled_documents(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "a document without a file is never auto-saved"
    );
}

#[gpui::test]
fn unsaved_changes_guard_close_and_quit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= original\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    // The workspace starts with one demo tab; opening goes to a second one.
    open_recent(vcx, doc.clone());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "opening a file adds a tab"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("x".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    let dirty_text = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));

    // New and Open open their own tab and cannot lose the active edits, so
    // they must not ask.
    vcx.dispatch_action(tw_app::New);
    vcx.run_until_parked();
    assert!(
        !vcx.has_pending_prompt(),
        "a new tab cannot lose the active document: no prompt"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.document_text_for_testing(2, cx))),
        Some(String::new()),
        "New lands in a fresh empty tab"
    );
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.switch_to_tab_for_testing(1, window, cx));
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        dirty_text,
        "switching back restores the dirty document untouched"
    );

    // Closing the dirty tab asks; cancel keeps it open.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.request_close_document_for_testing(1, window, cx)
        });
    });
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt(), "dirty close must ask first");
    vcx.simulate_prompt_answer("取消");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        3,
        "cancel keeps the tab open"
    );
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), "= original\n");

    // Discarding closes without writing.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.request_close_document_for_testing(1, window, cx)
        });
    });
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("不存储");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "discard closes the tab"
    );
    assert_eq!(
        std::fs::read_to_string(&doc).unwrap(),
        "= original\n",
        "discard must not write the file"
    );

    // Saving through the close prompt writes the file, then closes.
    open_recent(vcx, doc.clone());
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("y".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    let text_to_save = vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)));
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.request_close_document_for_testing(2, window, cx)
        });
    });
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("存储");
    vcx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&doc).unwrap(), text_to_save);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        2,
        "save closes the tab after writing"
    );

    // A dirty quit asks; cancelling keeps the app and the document open.
    open_recent(vcx, doc.clone());
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("z".to_string(), window, cx));
        });
    });
    vcx.run_until_parked();
    vcx.dispatch_action(tw_app::Quit);
    assert!(vcx.has_pending_prompt(), "dirty quit must ask first");
    vcx.simulate_prompt_answer("取消");
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
            .contains('z'),
        "cancelling quit must leave the app and document open"
    );
}

/// End-to-end proof for PNG export, without a window: a real engine compile
/// renders page bitmaps, `export::png_bytes` encodes them, and the files
/// written to a temp directory carry the PNG signature, decode to the exact
/// page geometry, and use the documented names.
#[test]
fn png_export_writes_valid_files() {
    use std::time::Duration;

    use image::GenericImageView as _;
    use tw_typst_engine::{Engine, EngineConfig};

    const SOURCE: &str =
        "#set page(width: 100pt, height: 60pt)\nPage One\n\n#pagebreak()\n\nPage Two";
    const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

    let engine = Engine::new(EngineConfig::default()).unwrap();
    engine.submit(SOURCE.to_string());
    let output = engine.compile_blocking(Duration::from_secs(30)).unwrap();
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|d| d.severity == tw_typst_engine::Severity::Error),
        "source must compile cleanly: {:?}",
        output.diagnostics
    );
    assert_eq!(output.pages.len(), 2);

    let dir = tempfile::tempdir().unwrap();
    let total = output.pages.len();
    let mut first_bytes: Option<Vec<u8>> = None;
    for (index, page) in output.pages.iter().enumerate() {
        let bytes = tw_app::export::png_bytes(page).unwrap();
        assert_eq!(
            &bytes[..8],
            &PNG_SIGNATURE,
            "every exported page starts with the PNG signature"
        );
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!(decoded.dimensions(), (page.width_px, page.height_px));

        let path = dir
            .path()
            .join(tw_app::export::png_file_stem(None, index, total));
        std::fs::write(&path, &bytes).unwrap();
        assert!(path.is_file());
        if index == 0 {
            first_bytes = Some(bytes);
        }
    }
    assert!(dir.path().join("未命名-1.png").is_file());
    assert!(dir.path().join("未命名-2.png").is_file());

    // Optional dump for manual inspection, mirroring the engine's
    // TW_RENDER_DUMP diagnostic hook.
    if let Ok(out) = std::env::var("TW_EXPORT_DUMP")
        && let Some(bytes) = first_bytes
    {
        std::fs::write(out, bytes).unwrap();
    }
}

#[gpui::test]
fn png_export_compiles_the_current_editor_when_live_preview_is_paused(cx: &mut TestAppContext) {
    use std::time::Duration;

    use tw_typst_engine::{Engine, EngineConfig};

    const SOURCE: &str = "#set page(width: 100pt, height: 60pt)\nNew page";

    let dir = tempfile::tempdir().unwrap();
    let (view, vcx) = setup_with_root(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    wait_for_bounds(vcx, "page-0");

    vcx.dispatch_action(tw_app::ToggleLivePreview);
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_value(SOURCE.to_string(), window, cx)
            });
        });
    });
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.export_png_to_directory_for_testing(dir.path().to_path_buf(), window, cx);
        });
    });

    let exported = dir.path().join("未命名-1.png");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !exported.is_file() {
        vcx.run_until_parked();
        assert!(
            Instant::now() < deadline,
            "timed out waiting for PNG export"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let engine = Engine::new(EngineConfig::default()).unwrap();
    engine.submit(SOURCE.to_string());
    let expected = engine
        .compile_blocking(Duration::from_secs(30))
        .expect("expected compile");
    assert!(
        !expected
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == tw_typst_engine::Severity::Error)
    );
    let expected_bytes = tw_app::export::png_bytes(&expected.pages[0]).unwrap();
    assert_eq!(
        std::fs::read(&exported).unwrap(),
        expected_bytes,
        "PNG export must render the current editor text, not the paused preview"
    );
}

#[gpui::test]
fn external_change_note_appears_and_one_click_reload_restores_disk_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("external-change").is_none(),
        "no note before an outside write"
    );

    // Another program rewrites the file; the compile landing that the
    // refresh command triggers re-stats the disk right away.
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    assert!(
        vcx.debug_bounds("external-keep").is_none(),
        "a clean document offers reload only"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "the note must not dirty a clean document"
    );

    // One click reloads the disk text through the per-document replace
    // path, which also recompiles.
    let baseline = vcx.update(|_, cx| view.read_with(cx, |view, _| view.compiled_version()));
    let reload = vcx.debug_bounds("external-reload").expect("reload button");
    vcx.simulate_click(reload.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= v2 external\n",
        "reload pulls the disk content into the editor"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "a reloaded document is clean"
    );
    assert!(
        vcx.debug_bounds("external-change").is_none(),
        "the note clears once the disk text is loaded"
    );
    wait_for_version(&view, vcx, baseline + 1);

    // The note stays quiet while the disk matches the new snapshot.
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_version(&view, vcx, baseline + 2);
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("external-change").is_none());
}

/// With live preview off nothing compiles, so no compile landing ever
/// re-stats the disk: the periodic watch alone has to notice an outside
/// write.
#[gpui::test]
fn external_change_is_noticed_without_any_compile(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("external-change").is_none(),
        "no note before an outside write"
    );

    // Live preview off: nothing that follows compiles.
    vcx.dispatch_action(tw_app::ToggleLivePreview);
    vcx.run_until_parked();
    let version = compiled_version(&view, vcx);

    // Another program rewrites the file. One poll later the note is up, and
    // the compile version never moved: no compile was involved.
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.executor()
        .advance_clock(tw_app::workspace::EXTERNAL_CHANGE_POLL);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("external-change").is_some(),
        "the periodic watch notices the outside write"
    );
    assert_eq!(
        compiled_version(&view, vcx),
        version,
        "detection must not depend on a compile landing"
    );
}

#[gpui::test]
fn external_change_with_local_edits_confirms_before_discarding(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");

    // A local edit plus an outside rewrite: the conflict case.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    assert!(
        vcx.debug_bounds("external-keep").is_some(),
        "the dirty case offers the keep-my-version escape hatch"
    );

    // Reload asks first; cancelling keeps both the edits and the note.
    let reload = vcx.debug_bounds("external-reload").expect("reload button");
    vcx.simulate_click(reload.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt(), "a dirty reload must confirm");
    vcx.simulate_prompt_answer("取消");
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
            .starts_with("x"),
        "cancel keeps the unsaved edit"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("external-change").is_some(),
        "cancel leaves the note up"
    );

    // Confirming discards the edits and loads the disk text.
    let reload = vcx.debug_bounds("external-reload").expect("reload button");
    vcx.simulate_click(reload.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.has_pending_prompt());
    vcx.simulate_prompt_answer("重新加载");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx))),
        "= v2 external\n",
        "confirming reload replaces the buffer with the disk text"
    );
    assert!(!vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("external-change").is_none());
}

#[gpui::test]
fn keep_my_version_silences_the_note_and_updates_the_snapshot(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.external_changed_for_testing(1)))
            == Some(true),
        "the active tab carries the notice"
    );

    // Keep mine: the buffer is untouched, the note clears and the snapshot
    // moves to the disk's current state.
    let keep = vcx.debug_bounds("external-keep").expect("keep button");
    vcx.simulate_click(keep.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_text(cx)))
            .starts_with("x"),
        "keep-my-version must not touch the buffer"
    );
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.external_changed_for_testing(1)))
            == Some(false),
        "keep-my-version clears the notice"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));

    // The same disk content must not re-notify on later compiles.
    let baseline = vcx.update(|_, cx| view.read_with(cx, |view, _| view.compiled_version()));
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_version(&view, vcx, baseline + 1);
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("external-change").is_none());

    // A fresh outside write re-notifies against the new baseline.
    std::fs::write(&doc, "= v3 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
}

#[gpui::test]
fn auto_save_waits_while_an_external_change_is_pending(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= v1\n").unwrap();

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    wait_for_bounds(vcx, "page-0");

    // Local edit + outside rewrite: auto-save must not silently decide the
    // conflict while the note is up.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |ed, cx| ed.insert("x".to_string(), window, cx));
        });
    });
    std::fs::write(&doc, "= v2 external\n").unwrap();
    vcx.dispatch_action(tw_app::RefreshPreview);
    wait_for_external_note(vcx);
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&doc).unwrap(),
        "= v2 external\n",
        "auto-save must not overwrite the external content"
    );
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));

    // Keeping my version settles the conflict; auto-save then writes the
    // local text back as usual.
    let keep = vcx.debug_bounds("external-keep").expect("keep button");
    vcx.simulate_click(keep.center(), Modifiers::none());
    vcx.run_until_parked();
    vcx.executor().advance_clock(Duration::from_secs(4));
    vcx.run_until_parked();
    let saved = std::fs::read_to_string(&doc).unwrap();
    assert!(
        saved.starts_with("x"),
        "auto-save resumes after the decision: {saved}"
    );
    assert!(vcx.debug_bounds("external-change").is_none());
}
