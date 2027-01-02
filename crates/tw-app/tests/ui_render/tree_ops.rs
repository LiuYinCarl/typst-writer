//! File operations inside the directory tree: creating files and folders
//! from the header, naming them in the row, the row menu's rename and
//! delete, and the guards around each.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};

use super::*;

/// The answer that confirms a delete, named after the platform's trash.
fn trash_answer() -> &'static str {
    if cfg!(target_os = "macos") {
        "移到废纸篓"
    } else {
        "移到回收站"
    }
}

/// A removal that leaves no trace in the developer's trash.
fn plain_remove(path: &std::path::Path) -> Result<(), String> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
    .map_err(|error| error.to_string())
}

/// A temporary folder holding `files`.
fn folder_with(files: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("paper");
    std::fs::create_dir(&folder).unwrap();
    for file in files {
        std::fs::write(folder.join(file), "").unwrap();
    }
    (dir, folder)
}

/// A fresh workspace, sized, with the plain removal in place of the trash
/// and the tree rooted at `folder`, drawn once.
fn open_folder<'a>(
    cx: &'a mut TestAppContext,
    folder: &std::path::Path,
) -> (gpui::Entity<WorkspaceView>, &'a mut gpui::VisualTestContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let folder = folder.to_path_buf();
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_trash_for_testing(plain_remove);
            view.pin_tree_root_for_testing(folder.clone(), cx);
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    (view, vcx)
}

fn click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} shows"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
}

fn right_click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} shows"));
    vcx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    let _ = draw(vcx);
}

/// Open the row menu of `selector` and pick its `n`-th clickable item by
/// keyboard: the first「↓」selects the first item, later ones step down.
fn choose_from_menu(vcx: &mut gpui::VisualTestContext, selector: &'static str, nth: usize) {
    right_click(vcx, selector);
    let downs = "down ".repeat(nth + 1);
    vcx.simulate_keystrokes(downs.trim());
    vcx.run_until_parked();
    let _ = draw(vcx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
}

/// Move the focus to the editor, as clicking into the document would.
fn focus_editor(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, cx| view.update(cx, |view, cx| view.focus_editor(window, cx)));
    vcx.run_until_parked();
    let _ = draw(vcx);
}

fn naming_shown(vcx: &mut gpui::VisualTestContext) -> bool {
    vcx.debug_bounds("tree-naming-input").is_some()
}

fn listed(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> Vec<String> {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_visible_paths_for_testing()))
}

fn active_path(
    view: &gpui::Entity<WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> Option<std::path::PathBuf> {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.active_path_for_testing()))
}

/// The header's new-file button creates the file under a default name,
/// opens it in a tab and puts the name box on its row with the stem
/// selected. Typing replaces the stem, Enter renames the file on disk and
/// the tab follows; focus returns to the editor.
#[gpui::test]
fn a_new_file_opens_and_takes_the_typed_name(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["main.typ"]);
    let (view, vcx) = open_folder(cx, &folder);

    click(vcx, "tree-new-file");
    let default = folder.join("未命名.typ");
    assert!(
        default.is_file(),
        "the file exists on disk before it is named"
    );
    assert_eq!(
        active_path(&view, vcx),
        Some(default.clone()),
        "it opens at once"
    );
    assert!(naming_shown(vcx), "its row shows the name box");
    assert!(!editor_focused(&view, vcx), "the box holds the focus");

    vcx.simulate_input("chapter");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);

    let saved = folder.join("chapter.typ");
    assert!(saved.is_file(), "the typed stem replaced the default one");
    assert!(
        !default.exists(),
        "the default-named file is gone, not duplicated"
    );
    assert_eq!(
        active_path(&view, vcx),
        Some(saved.clone()),
        "the tab followed the rename"
    );
    assert!(
        listed(&view, vcx)
            .iter()
            .any(|path| path.ends_with("chapter.typ")),
        "the tree lists the file under its new name"
    );
    assert!(!naming_shown(vcx), "the box is gone");
    assert!(
        editor_focused(&view, vcx),
        "Enter hands the focus back to the editor"
    );
}

/// Escape closes the box and keeps the default name. A second new file
/// past an existing one is numbered, and confirming an unchanged name
/// just closes the box.
#[gpui::test]
fn escape_keeps_the_default_name_and_a_taken_name_is_numbered(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&[]);
    let (view, vcx) = open_folder(cx, &folder);

    click(vcx, "tree-new-file");
    assert!(naming_shown(vcx));
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(!naming_shown(vcx), "Escape closes the box");
    assert!(
        folder.join("未命名.typ").is_file(),
        "and the file keeps its default name"
    );
    assert_eq!(active_path(&view, vcx), Some(folder.join("未命名.typ")));
    assert!(editor_focused(&view, vcx));

    click(vcx, "tree-new-file");
    assert!(
        folder.join("未命名-2.typ").is_file(),
        "the second file is numbered past the first"
    );
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(!naming_shown(vcx));
    assert!(
        folder.join("未命名-2.typ").is_file(),
        "an unchanged name renames nothing"
    );
}

/// A name that cannot be used keeps the box up with the reason shown;
/// typing clears the reason; a usable name then goes through.
#[gpui::test]
fn an_unusable_name_is_refused_with_a_reason(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["main.typ"]);
    let (view, vcx) = open_folder(cx, &folder);

    click(vcx, "tree-new-file");
    let value = |vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.tree_naming_value_for_testing(cx)))
    };
    assert_eq!(value(vcx), Some("未命名.typ".to_string()));
    // Backspace takes the selected stem and leaves the caret at the start;
    // forward deletes then take the extension. Confirm nothing.
    vcx.simulate_keystrokes("backspace delete delete delete delete");
    vcx.run_until_parked();
    assert_eq!(value(vcx), Some(String::new()), "the box is empty");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(naming_shown(vcx), "an empty name keeps the box up");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_naming_error_for_testing())),
        Some("名字不能为空".to_string())
    );
    assert!(
        vcx.debug_bounds("tree-naming-error").is_some(),
        "the reason shows"
    );

    // An existing sibling's name is refused the same way.
    vcx.simulate_input("main.typ");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_naming_error_for_testing())),
        None,
        "typing clears the earlier reason"
    );
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.tree_naming_error_for_testing())),
        Some("已有同名的文件或文件夹".to_string())
    );
    assert!(folder.join("main.typ").is_file() && folder.join("未命名.typ").is_file());

    // Back over「.typ」, land on a free name. The value is「main.typ」:
    // four deletes take「.typ」and the caret sits after「main」.
    vcx.simulate_keystrokes("backspace backspace backspace backspace");
    vcx.simulate_input("-2");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        folder.join("main-2").is_file(),
        "a usable name goes through"
    );
    assert!(!naming_shown(vcx));
}

/// The header's new-folder button works the same way, with the whole name
/// selected since a folder's name has no extension.
#[gpui::test]
fn a_new_folder_is_created_and_renamed_in_its_row(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&[]);
    let (view, vcx) = open_folder(cx, &folder);

    click(vcx, "tree-new-folder");
    assert!(folder.join("新建文件夹").is_dir());
    assert!(naming_shown(vcx));
    assert!(
        !listed(&view, vcx).is_empty(),
        "the new folder shows in the tree right away"
    );

    vcx.simulate_input("chapters");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        folder.join("chapters").is_dir(),
        "the whole name was replaced"
    );
    assert!(!folder.join("新建文件夹").exists());
    assert!(!naming_shown(vcx));
}

/// Walking away from the box confirms a usable name, and an unusable one
/// leaves the entry as it is, with the reason in the status bar.
#[gpui::test]
fn losing_focus_confirms_a_usable_name_and_keeps_the_entry_otherwise(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["main.typ"]);
    let (view, vcx) = open_folder(cx, &folder);
    let entries = || -> Vec<String> {
        std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };

    click(vcx, "tree-new-file");
    vcx.simulate_input("chapter");
    vcx.run_until_parked();
    focus_editor(&view, vcx);
    assert!(
        folder.join("chapter.typ").is_file(),
        "the typed name was applied on blur: {:?}",
        entries()
    );
    assert!(!folder.join("未命名.typ").exists());
    assert!(!naming_shown(vcx));

    click(vcx, "tree-new-file");
    // Typing over the selected stem keeps the extension, so this lands on
    // the taken name「main.typ」.
    vcx.simulate_input("main");
    vcx.run_until_parked();
    focus_editor(&view, vcx);
    assert!(
        folder.join("未命名.typ").is_file(),
        "a taken name leaves the entry under its current name: {:?}",
        entries()
    );
    assert!(!folder.join("未命名-2.typ").exists());
    assert!(!naming_shown(vcx), "the box is gone either way");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((true, "未重命名：已有同名的文件或文件夹".to_string())),
        "the reason is said in the status bar, since the box is gone"
    );
}

/// The row menu renames: the first item on a file's row puts the box on
/// it, and Enter applies the typed name.
#[gpui::test]
fn the_row_menu_renames_the_entry(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["obsolete.typ"]);
    let (view, vcx) = open_folder(cx, &folder);

    choose_from_menu(vcx, "tree-item-obsolete.typ", 0);
    assert!(naming_shown(vcx), "重命名 puts the box on the row");
    vcx.simulate_input("renamed");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(folder.join("renamed.typ").is_file());
    assert!(!folder.join("obsolete.typ").exists());
    assert!(
        listed(&view, vcx)
            .iter()
            .any(|path| path.ends_with("renamed.typ")),
        "the tree shows the renamed entry"
    );
}

/// The row menu's last item deletes after a confirmation that names the
/// entry and where it goes; cancelling keeps it.
#[gpui::test]
fn the_row_menu_deletes_after_confirmation(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["obsolete.typ", "keep.typ"]);
    let (view, vcx) = open_folder(cx, &folder);

    choose_from_menu(vcx, "tree-item-obsolete.typ", 2);
    vcx.simulate_prompt_answer("取消");
    vcx.run_until_parked();
    assert!(
        folder.join("obsolete.typ").is_file(),
        "cancel keeps the file"
    );
    assert!(
        listed(&view, vcx)
            .iter()
            .any(|path| path.ends_with("obsolete.typ")),
        "and the tree still lists it"
    );

    choose_from_menu(vcx, "tree-item-obsolete.typ", 2);
    vcx.simulate_prompt_answer(trash_answer());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        !folder.join("obsolete.typ").exists(),
        "the confirmed delete removes the file"
    );
    assert!(folder.join("keep.typ").is_file(), "and only that file");
    assert!(
        !listed(&view, vcx)
            .iter()
            .any(|path| path.ends_with("obsolete.typ")),
        "the tree drops the row at once"
    );
}

/// Deleting an open, clean file closes its tab first; a file with unsaved
/// changes is refused outright, without a prompt.
#[gpui::test]
fn deleting_open_files_closes_clean_tabs_and_refuses_dirty_ones(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["notes.typ"]);
    let (view, vcx) = open_folder(cx, &folder);

    open_recent(vcx, folder.join("notes.typ"));
    let before =
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing()));
    choose_from_menu(vcx, "tree-item-notes.typ", 2);
    vcx.simulate_prompt_answer(trash_answer());
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(!folder.join("notes.typ").exists());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.document_count_for_testing())),
        before - 1,
        "the clean tab closed with its file"
    );

    // A dirty document keeps its file: deleting it would strand the edits.
    let dirty = folder.join("draft.typ");
    std::fs::write(&dirty, "x").unwrap();
    click(vcx, "tree-refresh");
    open_recent(vcx, dirty.clone());
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity()
                .update(cx, |editor, cx| editor.insert("y".to_string(), window, cx));
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())));
    choose_from_menu(vcx, "tree-item-draft.typ", 2);
    assert!(dirty.is_file(), "the dirty file stays");
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((
            true,
            "「draft.typ」有未保存的修改，请先保存或关闭再删除".to_string()
        ))
    );
}

/// Renaming an open file moves its tab, and the recent list follows.
#[gpui::test]
fn renaming_an_open_file_moves_its_tab_and_recent_entry(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["notes.typ"]);
    let (view, vcx) = open_folder(cx, &folder);
    open_recent(vcx, folder.join("notes.typ"));
    assert!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| {
            view.recent_files().contains(&folder.join("notes.typ"))
        })),
        "the opened file is in the recent list"
    );

    choose_from_menu(vcx, "tree-item-notes.typ", 0);
    vcx.simulate_input("journal");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);

    let renamed = folder.join("journal.typ");
    assert!(renamed.is_file());
    assert_eq!(
        active_path(&view, vcx),
        Some(renamed.clone()),
        "the tab followed the rename"
    );
    let recents = vcx.update(|_, cx| view.read_with(cx, |view, _| view.recent_files().to_vec()));
    assert!(
        recents.contains(&renamed),
        "the recent list names the new path: {recents:?}"
    );
    assert!(!recents.contains(&folder.join("notes.typ")));
}

/// Renaming an open Typst file to a Markdown extension is a path change
/// that crosses document kinds: the grammar and the preview must follow the
/// new name at once, exactly as a Save As to `.md` does.
#[gpui::test]
fn renaming_an_open_file_across_kinds_updates_language_and_preview(cx: &mut TestAppContext) {
    let (_dir, folder) = folder_with(&["notes.typ"]);
    std::fs::write(folder.join("notes.typ"), "= 标题\n").unwrap();
    let (view, vcx) = open_folder(cx, &folder);
    open_recent(vcx, folder.join("notes.typ"));
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_language_for_testing(cx))),
        "typst"
    );

    // The rename box selects only the stem; select the whole name so the
    // extension changes too.
    choose_from_menu(vcx, "tree-item-notes.typ", 0);
    vcx.simulate_keystrokes(&primary_shortcut("a"));
    vcx.simulate_input("journal.md");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let _ = draw(vcx);

    let renamed = folder.join("journal.md");
    assert!(
        renamed.is_file(),
        "the file was renamed with the new extension"
    );
    assert!(!folder.join("journal.typ").exists());
    assert_eq!(
        active_path(&view, vcx),
        Some(renamed.clone()),
        "the open tab follows the rename"
    );
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_language_for_testing(cx))),
        "markdown",
        "the grammar follows the new extension"
    );
    assert!(
        vcx.debug_bounds("markdown-preview").is_some(),
        "the preview switches to the Markdown view"
    );
    assert!(
        listed(&view, vcx)
            .iter()
            .any(|path| path.ends_with("journal.md")),
        "the tree shows the renamed file"
    );
}
