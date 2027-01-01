//! Markdown documents: their own editor language and outline parser, and
//! the Typst-only pipelines that stay out of their way with a hint.

use gpui::{Modifiers, TestAppContext, px, size};

use super::*;

/// A temporary folder holding `notes.md` with two headings.
fn folder_with_notes() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("notes.md");
    std::fs::write(&doc, "# 顶层\n正文段落\n## 二级\n").unwrap();
    (dir, doc)
}

/// An `.md` file highlights as Markdown and outlines with its `#`
/// headings, jumping like the Typst entries do.
#[gpui::test]
fn a_markdown_document_gets_its_own_language_and_outline(cx: &mut TestAppContext) {
    use tw_app::GotoOutline;
    let (_dir, doc) = folder_with_notes();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_language_for_testing(cx))),
        "markdown",
        "the editor highlights .md with the Markdown grammar"
    );

    // The outline parses `#` headings and jumps to the second one.
    vcx.dispatch_action(GotoOutline);
    vcx.run_until_parked();
    let _ = draw(vcx);
    let panel = vcx
        .debug_bounds("outline-panel")
        .expect("outline panel lists the Markdown headings");
    assert!(
        panel.size.width > px(0.0),
        "panel must be laid out: {panel:?}"
    );
    let entry = vcx.debug_bounds("outline-entry-1").expect("second entry");
    vcx.simulate_click(entry.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        cursor_line(&view, vcx),
        2,
        "the `## 二级` heading sits on line 2"
    );
}

/// The Typst-only commands refuse a Markdown document with an explicit
/// hint and leave the buffer alone.
#[gpui::test]
fn typst_only_commands_refuse_a_markdown_document(cx: &mut TestAppContext) {
    use tw_app::{ExportPdf, ToggleBold};
    let (_dir, doc) = folder_with_notes();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    let _ = draw(vcx);
    let before = document_text(&view, vcx, 0);

    vcx.dispatch_action(ToggleBold);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((false, "Markdown 文档暂不支持 Typst 格式化命令".to_string())),
        "the formatting command answers with an Info hint, not an error"
    );
    assert_eq!(
        document_text(&view, vcx, 0),
        before,
        "the buffer is untouched"
    );
    assert!(
        !vcx.update(|_, cx| view.read_with(cx, |view, _| view.is_dirty())),
        "a refused command never marks the document dirty"
    );

    vcx.dispatch_action(ExportPdf);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.command_notice_for_testing(cx))),
        Some((false, "Markdown 文档暂不支持导出 PDF".to_string()))
    );
}

/// A Markdown document's preview renders the document directly: the pane
/// carries the markdown view instead of page images, the footer names the
/// format, and edits show up without a compile round-trip.
#[gpui::test]
fn the_preview_renders_a_markdown_document_directly(cx: &mut TestAppContext) {
    let (_dir, doc) = folder_with_notes();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("markdown-preview").is_some(),
        "the pane renders the Markdown view"
    );
    assert!(
        vcx.debug_bounds("preview-content").is_none(),
        "no page pipeline content is mounted"
    );
    assert!(vcx.debug_bounds("preview-footer").is_some());

    // An edit lands in the rendered view through the incremental text
    // update; the compile state never spins.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.insert("\n\n## 新章节\n".to_string(), window, cx)
            });
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("markdown-preview").is_some());
    assert!(
        matches!(
            vcx.update(|_, cx| view.read_with(cx, |view, _| view.compile_status_for_testing())),
            tw_app::workspace::CompileStatus::Ok(_)
        ),
        "the entry stays terminal across edits"
    );
}

/// Pinning the Markdown entry keeps the preview on it even after switching
/// to a Typst tab.
#[gpui::test]
fn the_markdown_preview_follows_the_pinned_entry(cx: &mut TestAppContext) {
    use tw_app::PinPreviewEntry;
    let dir = tempfile::tempdir().unwrap();
    let md = dir.path().join("notes.md");
    std::fs::write(&md, "# 笔记\n正文\n").unwrap();
    let typ = dir.path().join("doc.typ");
    std::fs::write(&typ, "= 一级\n正文\n").unwrap();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, md.clone());
    open_recent(vcx, typ.clone());
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("markdown-preview").is_none()
            && vcx.debug_bounds("preview-content").is_some(),
        "the Typst tab shows the paged pipeline"
    );

    // The initial demo tab makes the indices unpredictable; find them by
    // label instead.
    let labels = vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_labels_for_testing()));
    let md_ix = labels
        .iter()
        .position(|l| l.contains("notes"))
        .expect("md tab");
    let typ_ix = labels
        .iter()
        .position(|l| l.contains("doc"))
        .expect("typ tab");

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.switch_to_tab_for_testing(md_ix, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(vcx.debug_bounds("markdown-preview").is_some());

    vcx.dispatch_action(PinPreviewEntry);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, _| view.pinned_entry_for_testing())),
        Some(md.clone()),
        "the Markdown entry is pinned"
    );

    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.switch_to_tab_for_testing(typ_ix, window, cx)
        })
    });
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("markdown-preview").is_some(),
        "the pinned Markdown entry keeps the pane on Markdown"
    );
}

/// Saving a Typst document under a `.md` name moves it to the Markdown
/// kind: the grammar, the outline and the pipelines all follow, without a
/// restart.
#[gpui::test]
fn saving_as_a_markdown_name_moves_the_document_to_the_markdown_kind(cx: &mut TestAppContext) {
    use tw_app::SaveAs;
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("doc.typ");
    std::fs::write(&doc, "= 一级标题\n正文\n").unwrap();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    let _ = draw(vcx);
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_language_for_testing(cx))),
        "typst"
    );

    vcx.dispatch_action(SaveAs);
    vcx.simulate_new_path_selection(|start| {
        assert_eq!(start, dir.path(), "the dialog opens beside the file");
        Some(start.join("doc.md"))
    });
    vcx.run_until_parked();
    let _ = draw(vcx);

    assert!(dir.path().join("doc.md").is_file());
    assert_eq!(
        vcx.update(|_, cx| view.read_with(cx, |view, cx| view.editor_language_for_testing(cx))),
        "markdown",
        "the editor follows the new extension"
    );
    // The compile pipeline is out of the picture at once, and the outline
    // now parses Markdown headings: the Typst `=` line is no heading in
    // this format, so the panel opens empty.
    assert!(
        matches!(
            vcx.update(|_, cx| view.read_with(cx, |view, _| view.compile_status_for_testing())),
            tw_app::workspace::CompileStatus::Ok(_)
        ),
        "the Markdown entry compiles to a terminal state, not a spinner"
    );
    vcx.dispatch_action(tw_app::GotoOutline);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("outline-empty").is_some(),
        "`=` lines are no Markdown headings: the outline is empty"
    );
}

/// The diagnostics panel stays in its empty state for a Markdown document:
/// no language server, no engine run, nothing to report.
#[gpui::test]
fn diagnostics_stay_empty_for_a_markdown_document(cx: &mut TestAppContext) {
    use tw_app::ToggleDiagnostics;
    let (_dir, doc) = folder_with_notes();
    let (_view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    open_recent(vcx, doc.clone());
    let _ = draw(vcx);

    vcx.dispatch_action(ToggleDiagnostics);
    vcx.run_until_parked();
    let _ = draw(vcx);
    assert!(
        vcx.debug_bounds("diagnostics-panel").is_some(),
        "the panel itself opens"
    );
    assert!(
        vcx.debug_bounds("diagnostics-empty").is_some(),
        "the diagnostics panel shows its empty state for Markdown"
    );
    assert!(
        vcx.debug_bounds("diag-0").is_none(),
        "and lists no diagnostic rows"
    );
}
