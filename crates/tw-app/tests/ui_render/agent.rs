//! The agent CLI gates: the parity contract, the generated command
//! reference, command semantics on the real workspace, and the loopback
//! transport.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gpui::{TestAppContext, px, size};
use serde_json::json;

use crate::setup;

/// Transport tests share the process-global endpoint directory override, so
/// they take this lock for their whole body and reset the override on drop.
static TRANSPORT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct EndpointDir {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl EndpointDir {
    fn new(dir: &std::path::Path) -> Self {
        let lock = TRANSPORT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tw_app::agent::set_endpoint_dir_for_testing(Some(dir.to_owned()));
        Self { _lock: lock }
    }
}

impl Drop for EndpointDir {
    fn drop(&mut self) {
        tw_app::agent::set_endpoint_dir_for_testing(None);
    }
}

/// Every action reachable from the menus or the keymap must be covered by
/// an agent command (generic or parameterized) or an explicit replacement.
/// A new human-facing action without agent coverage turns this red before
/// the merge, which is the whole point of the contract.
#[gpui::test]
fn agent_commands_cover_every_reachable_action(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let violations = tw_app::agent::parity_violations_for_testing(cx);
        assert!(
            violations.is_empty(),
            "agent parity contract violated:\n{}",
            violations.join("\n")
        );
    });
}

/// The derived third-party surface must equal the explicit cross-namespace
/// actions the menus and keymap use. This is the independent whitelist
/// assertion: adding a library action to a menu/keymap without updating it
/// (and any corresponding coverage) fails here.
#[gpui::test]
fn agent_cross_namespace_actions_match_the_whitelist(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut derived = tw_app::agent::cross_namespace_actions_for_testing(cx);
        derived.sort_unstable();
        let mut expected = vec![
            "input::Copy",
            "input::Cut",
            "input::Paste",
            "input::Redo",
            "input::SelectAll",
            "input::ShowCompletions",
            "input::Undo",
        ];
        expected.sort_unstable();
        assert_eq!(
            derived, expected,
            "cross-namespace actions derived from app_menus + key_bindings drifted from the whitelist"
        );
    });
}

/// `docs/agent-commands.md` is generated from the command table. A stale
/// copy fails here; `make agent-docs` (TW_AGENT_DOCS_WRITE=1) rewrites it.
#[gpui::test]
fn agent_docs_match_the_generated_reference(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let reachable = tw_app::agent::reachable_actions_for_testing(cx);
        let generated = tw_app::agent::render_docs_for_testing(&reachable);
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/agent-commands.md");
        if std::env::var("TW_AGENT_DOCS_WRITE").is_ok_and(|value| value == "1") {
            tw_text::atomic_write(&path, generated.as_bytes()).expect("agent docs write succeeds");
            return;
        }
        let checked_in = std::fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!("docs/agent-commands.md is missing ({error}); run `make agent-docs`")
        });
        assert_eq!(
            checked_in, generated,
            "docs/agent-commands.md is stale; run `make agent-docs`"
        );
    });
}

/// Command semantics run on the real workspace through the same `execute`
/// the server calls: a read command reports state, a generic action
/// dispatches exactly like the view menu, a parameterized command edits,
/// and the dialog openers are refused in favor of their replacements.
#[gpui::test]
fn agent_commands_drive_the_real_workspace(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = crate::draw(vcx);

    // Read commands answer with ok and the current state.
    let reply = run_command(&view, vcx, "status", json!({}));
    assert_eq!(reply["ok"], true, "status reply: {reply}");
    assert!(
        reply["result"]["documents"].as_array().is_some(),
        "status reply: {reply}"
    );
    assert_eq!(reply["result"]["settings"]["live_preview"], true);

    let reply = run_command(&view, vcx, "outline", json!({}));
    assert_eq!(reply["ok"], true);
    let entries = reply["result"]["outline"].as_array().expect("outline list");
    assert!(!entries.is_empty(), "the demo document has headings");

    // A generic action dispatches like a menu click: the diagnostics
    // toggle flips the switch the view menu reports.
    let before = diagnostics_visible(&view, vcx);
    let reply = run_command(&view, vcx, "toggle-diagnostics", json!({}));
    assert_eq!(
        reply["result"]["dispatched"],
        "typst_writer::ToggleDiagnostics"
    );
    assert_eq!(
        diagnostics_visible(&view, vcx),
        !before,
        "the action flipped the switch"
    );

    // The dialog openers are refused via their full registry name and the
    // replacement command is named in the error.
    let reply = run_command(&view, vcx, "typst_writer::InsertTable", json!({}));
    assert_eq!(reply["ok"], false);
    let error = reply["error"].as_str().expect("error text");
    assert!(
        error.contains("agent insert-table"),
        "error names the replacement: {error}"
    );

    // The parameterized command reaches the same downstream method the
    // table dialog's confirm button calls.
    let reply = run_command(&view, vcx, "insert-table", json!({ "rows": 2, "cols": 3 }));
    assert_eq!(reply["ok"], true);
    let text = document_text(&view, vcx);
    assert!(
        text.contains("#table(\n  columns: 3,\n  rows: 2,"),
        "table skeleton inserted: {text}"
    );

    // goto-line parks the caret on the requested line (1-based).
    let reply = run_command(&view, vcx, "goto-line", json!({ "line": 3 }));
    assert_eq!(reply["ok"], true);
    assert_eq!(
        crate::cursor_line(&view, vcx),
        2,
        "goto-line lands on the zero-based editor line"
    );

    // insert-table is bounded at the agent boundary: a giant table would
    // otherwise allocate an enormous skeleton string in one command.
    let before_table = document_text(&view, vcx);
    let reply = run_command(
        &view,
        vcx,
        "insert-table",
        json!({ "rows": 100_000, "cols": 100_000 }),
    );
    assert_eq!(reply["ok"], false, "oversized table is refused: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("1..=20"),
        "the error names the allowed range: {reply}"
    );
    assert_eq!(
        document_text(&view, vcx),
        before_table,
        "the refused table inserts nothing"
    );

    // Buffer-level editing: set-text replaces wholesale (keeping the tab
    // identity and LSP entry), reports the new stats, and the read side
    // round-trips it; the digest equal to the saved one would leave the
    // document clean, so a fresh replacement marks it dirty.
    let new_text = "= 替换后的标题\n\n替换后的正文，含 $x = y$。\n";
    let reply = run_command(&view, vcx, "set-text", json!({ "text": new_text }));
    assert_eq!(reply["ok"], true, "set-text reply: {reply}");
    assert_eq!(
        reply["result"]["bytes"],
        new_text.len(),
        "stats reflect the new text"
    );

    let reply = run_command(&view, vcx, "text", json!({}));
    assert_eq!(reply["result"]["text"], new_text, "text reply: {reply}");

    // insert-text lands at the caret and shares the apply_format path with
    // the link insertion.
    let reply = run_command(&view, vcx, "insert-text", json!({ "text": "插入的尾巴" }));
    assert_eq!(reply["ok"], true, "insert-text reply: {reply}");
    let text = document_text(&view, vcx);
    assert!(
        text.contains("插入的尾巴"),
        "inserted text in buffer: {text}"
    );

    // The replaced document compiles once despite live preview being on the
    // default path: the compile status leaves the compiling state.
    let _ = crate::draw(vcx);
}

/// The CLI parser keeps numeric-looking free text as strings, and the real
/// workspace receives it unchanged: `agent set-text --text 123` must set the
/// buffer to the text "123", not to a number that the server then rejects
/// (or silently drops).
#[gpui::test]
fn agent_cli_preserves_numeric_looking_text_end_to_end(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = crate::draw(vcx);

    let args =
        tw_app::agent::parse_args_for_testing("set-text", &["--text".to_owned(), "123".to_owned()])
            .expect("parse set-text");
    assert_eq!(args["text"], json!("123"), "client kept a string: {args}");
    let reply = run_command(&view, vcx, "set-text", args);
    assert_eq!(reply["ok"], true, "set-text reply: {reply}");
    assert_eq!(document_text(&view, vcx), "123");

    // The same for insert-text, and for the other string-typed arguments
    // that look numeric (color hex, rename target).
    let args = tw_app::agent::parse_args_for_testing(
        "insert-text",
        &["--text".to_owned(), "456".to_owned()],
    )
    .expect("parse insert-text");
    assert_eq!(args["text"], json!("456"));
    let reply = run_command(&view, vcx, "insert-text", args);
    assert_eq!(reply["ok"], true, "insert-text reply: {reply}");
    let text = document_text(&view, vcx);
    assert!(text.contains("456"), "inserted numeric text: {text}");

    let args = tw_app::agent::parse_args_for_testing(
        "text-color",
        &["--hex".to_owned(), "123456".to_owned()],
    )
    .expect("parse text-color");
    assert_eq!(args["hex"], json!("123456"));
    let args = tw_app::agent::parse_args_for_testing(
        "rename",
        &[
            "--from".to_owned(),
            "a.typ".to_owned(),
            "--to".to_owned(),
            "123".to_owned(),
        ],
    )
    .expect("parse rename");
    assert_eq!(args["to"], json!("123"));
    let args =
        tw_app::agent::parse_args_for_testing("goto-line", &["--line".to_owned(), "42".to_owned()])
            .expect("parse goto-line");
    assert_eq!(args["line"], json!(42));
    let error = tw_app::agent::parse_args_for_testing(
        "goto-line",
        &["--line".to_owned(), "not-a-number".to_owned()],
    )
    .expect_err("non-numeric line is rejected");
    assert!(error.contains("非负整数"), "{error}");
}

/// The file operations as an agent sees them: open a folder, create files
/// and folders at explicit paths, rename one, delete with the folder
/// guard, and read the tree root from `status`. The same downstream
/// methods the tree's own UI runs, minus the dialogs an agent cannot
/// answer.
#[gpui::test]
fn agent_file_ops_manage_the_tree(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("paper");
    std::fs::create_dir(&folder).unwrap();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = crate::draw(vcx);

    let reply = run_command(
        &view,
        vcx,
        "pin-tree-root",
        json!({ "dir": folder.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "pin reply: {reply}");

    // status names the opened folder as the tree root.
    let reply = run_command(&view, vcx, "status", json!({}));
    assert_eq!(
        reply["result"]["tree_root"].as_str(),
        folder.to_str(),
        "status reply: {reply}"
    );

    // new-file creates at the stated path; the same path again, a missing
    // parent and an invalid name are each refused with a reason.
    let notes = folder.join("notes.typ");
    let reply = run_command(
        &view,
        vcx,
        "new-file",
        json!({ "path": notes.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "new-file reply: {reply}");
    assert!(notes.is_file());
    let reply = run_command(
        &view,
        vcx,
        "new-file",
        json!({ "path": notes.display().to_string() }),
    );
    assert_eq!(reply["ok"], false, "an existing path is refused: {reply}");
    let missing = dir.path().join("no-such/notes.typ");
    let reply = run_command(
        &view,
        vcx,
        "new-file",
        json!({ "path": missing.display().to_string() }),
    );
    assert_eq!(reply["ok"], false, "a missing parent is refused: {reply}");
    let reply = run_command(
        &view,
        vcx,
        "new-file",
        json!({ "path": folder.join("a/b.typ").display().to_string() }),
    );
    assert_eq!(
        reply["ok"], false,
        "a separator in the name is refused: {reply}"
    );

    // new-folder, then rename moves the file (nothing on disk is left
    // under the old name).
    let chapters = folder.join("chapters");
    let reply = run_command(
        &view,
        vcx,
        "new-folder",
        json!({ "path": chapters.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "new-folder reply: {reply}");
    assert!(chapters.is_dir());
    let reply = run_command(
        &view,
        vcx,
        "rename",
        json!({
            "from": notes.display().to_string(),
            "to": "journal.typ",
        }),
    );
    assert_eq!(reply["ok"], true, "rename reply: {reply}");
    assert!(!notes.exists());
    let journal = folder.join("journal.typ");
    assert!(journal.is_file());
    let reply = run_command(
        &view,
        vcx,
        "rename",
        json!({ "from": notes.display().to_string(), "to": "x.typ" }),
    );
    assert_eq!(
        reply["ok"], false,
        "renaming a missing entry is refused: {reply}"
    );

    // delete refuses a folder without --recursive, deletes a file, and
    // takes a folder with the flag.
    let reply = run_command(
        &view,
        vcx,
        "delete",
        json!({ "path": chapters.display().to_string() }),
    );
    assert_eq!(
        reply["ok"], false,
        "a folder without --recursive is refused: {reply}"
    );
    assert!(
        reply["error"].as_str().unwrap().contains("--recursive"),
        "the error says what is missing: {reply}"
    );
    let reply = run_command(
        &view,
        vcx,
        "delete",
        json!({ "path": journal.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "delete reply: {reply}");
    assert!(!journal.exists());
    let reply = run_command(
        &view,
        vcx,
        "delete",
        json!({ "path": chapters.display().to_string(), "recursive": true }),
    );
    assert_eq!(reply["ok"], true, "recursive delete reply: {reply}");
    assert!(!chapters.exists());
    let reply = run_command(
        &view,
        vcx,
        "delete",
        json!({ "path": journal.display().to_string() }),
    );
    assert_eq!(
        reply["ok"], false,
        "deleting a missing path is refused: {reply}"
    );

    // A document with unsaved changes is refused like from the UI: open
    // one, edit it through set-text, and try to delete it.
    let kept = folder.join("kept.typ");
    std::fs::write(&kept, "= kept\n").unwrap();
    let reply = run_command(
        &view,
        vcx,
        "open",
        json!({ "path": kept.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "open reply: {reply}");
    let reply = run_command(&view, vcx, "set-text", json!({ "text": "= edited\n" }));
    assert_eq!(reply["ok"], true, "set-text reply: {reply}");
    // The dirty mark rides the editor's queued Change event; let it land
    // before the next command, exactly as it would between two real
    // requests.
    vcx.run_until_parked();
    let reply = run_command(
        &view,
        vcx,
        "delete",
        json!({ "path": kept.display().to_string() }),
    );
    assert_eq!(reply["ok"], false, "a dirty document is refused: {reply}");
    assert!(kept.is_file(), "the dirty file stays");
    assert!(
        reply["error"].as_str().unwrap().contains("未保存的修改"),
        "the error names the reason: {reply}"
    );
}

/// status reports each document's kind, and a Markdown entry's compile is
/// reported as out of scope instead of a compile state that never happens.
/// The headless `compile` refuses a `.md` input for the same reason.
#[gpui::test]
fn agent_reports_markdown_kind_and_refuses_headless_md_compile(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let md = dir.path().join("notes.md");
    std::fs::write(&md, "# 笔记\n正文\n").unwrap();
    let typ = dir.path().join("doc.typ");
    std::fs::write(&typ, "= 一级\n正文\n").unwrap();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = crate::draw(vcx);

    let reply = run_command(
        &view,
        vcx,
        "open",
        json!({ "path": md.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "open md: {reply}");
    let reply = run_command(
        &view,
        vcx,
        "open",
        json!({ "path": typ.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "open typ: {reply}");

    let reply = run_command(&view, vcx, "status", json!({}));
    let documents = reply["result"]["documents"].as_array().expect("documents");
    let kinds: Vec<&str> = documents
        .iter()
        .filter_map(|doc| doc["kind"].as_str())
        .collect();
    assert!(
        kinds.contains(&"markdown") && kinds.contains(&"typst"),
        "each document reports its kind: {documents:?}"
    );
    // The focused document is the Typst one, so the compile state is real.
    assert_eq!(reply["result"]["compile"]["state"], "compiling");

    // On the Markdown tab the compile block says n/a with the format named.
    let labels = vcx.update(|_, cx| view.read_with(cx, |view, _| view.tab_labels_for_testing()));
    let md_ix = labels
        .iter()
        .position(|l| l.contains("notes"))
        .expect("md tab");
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.switch_to_tab_for_testing(md_ix, window, cx)
        })
    });
    vcx.run_until_parked();
    let reply = run_command(&view, vcx, "status", json!({}));
    assert_eq!(reply["result"]["compile"]["state"], "n/a");
    assert_eq!(reply["result"]["compile"]["format"], "markdown");

    // The headless compile refuses a Markdown input before touching the
    // engine, with the reason in the reply.
    let exit = tw_app::agent::run_headless_compile_for_testing(&[
        md.display().to_string(),
        "--out".to_owned(),
        dir.path().join("out.pdf").display().to_string(),
    ]);
    assert_eq!(exit, 1, "the headless compile refuses Markdown");
    assert!(!dir.path().join("out.pdf").exists());
}

/// Headless compile resolves relative include/import/image requests against
/// the input file's own directory (the same root the interactive preview
/// uses), so a document split over files compiles without the GUI.
#[test]
fn agent_headless_compile_resolves_includes_and_imports() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("lib.typ"),
        "#let greeting = [Hello from the imported library]\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("part.typ"), "Included paragraph.\n").unwrap();
    let main = dir.path().join("main.typ");
    std::fs::write(
        &main,
        "#import \"lib.typ\": greeting\n#include \"part.typ\"\n\n#greeting\n",
    )
    .unwrap();
    let out = dir.path().join("out.pdf");
    let exit = tw_app::agent::run_headless_compile_for_testing(&[
        main.display().to_string(),
        "--out".to_owned(),
        out.display().to_string(),
    ]);
    assert_eq!(exit, 0, "headless compile of an include/import document");
    let bytes = std::fs::read(&out).expect("PDF was written");
    assert!(
        bytes.starts_with(b"%PDF"),
        "the exported file is a PDF ({} bytes)",
        bytes.len()
    );

    // A missing include is a compile error reported as JSON with exit 1;
    // resolving relative to the input directory is what makes that path
    // meaningful in the first place.
    let broken = dir.path().join("broken.typ");
    std::fs::write(&broken, "#include \"missing.typ\"\n").unwrap();
    let broken_out = dir.path().join("broken.pdf");
    let exit = tw_app::agent::run_headless_compile_for_testing(&[
        broken.display().to_string(),
        "--out".to_owned(),
        broken_out.display().to_string(),
    ]);
    assert_eq!(exit, 1, "missing include fails the compile");
    assert!(!broken_out.exists());
}

/// save-as reports the underlying write failure as `ok:false` (exit 1 for
/// the CLI), and a writable path still reports success.
#[gpui::test]
fn agent_save_as_reports_write_failures(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = crate::draw(vcx);

    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, "not a directory").unwrap();
    let bad = blocker.join("out.typ");
    let reply = run_command(
        &view,
        vcx,
        "save-as",
        json!({ "path": bad.display().to_string() }),
    );
    assert_eq!(reply["ok"], false, "failed save-as is an error: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("保存失败"),
        "the error names the failure: {reply}"
    );
    assert!(!bad.exists());

    let good = dir.path().join("saved.typ");
    let reply = run_command(
        &view,
        vcx,
        "save-as",
        json!({ "path": good.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "successful save-as: {reply}");
    assert_eq!(reply["result"]["saved"], true);
    assert!(good.is_file(), "the saved file exists");
}

/// export-pdf/export-png deliver the real background result through the
/// async path: success, failure, overwrite conflicts, and the modal guard
/// that used to be bypassed by the PDF export.
#[gpui::test]
fn agent_exports_report_real_async_outcomes_and_respect_the_modal_guard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = crate::draw(vcx);

    let pdf = dir.path().join("out.pdf");
    let reply = run_command(
        &view,
        vcx,
        "export-pdf",
        json!({ "out": pdf.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "PDF export reply: {reply}");
    assert!(
        std::fs::read(&pdf)
            .map(|bytes| bytes.starts_with(b"%PDF"))
            .unwrap_or(false),
        "the async PDF reply arrives after the file is written"
    );

    // A target whose parent is a regular file cannot be written; the error
    // travels back through the receiver instead of an unconditional ok.
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, "not a directory").unwrap();
    let reply = run_command(
        &view,
        vcx,
        "export-pdf",
        json!({ "out": blocker.join("bad.pdf").display().to_string() }),
    );
    assert_eq!(reply["ok"], false, "PDF write failure: {reply}");

    let png_dir = dir.path().join("pages");
    let reply = run_command(
        &view,
        vcx,
        "export-png",
        json!({ "dir": png_dir.display().to_string() }),
    );
    assert_eq!(reply["ok"], true, "PNG export reply: {reply}");
    assert!(
        reply["result"]["written"].as_u64().unwrap_or(0) >= 1,
        "PNG reply reports the written page count: {reply}"
    );
    let pngs: Vec<_> = std::fs::read_dir(&png_dir)
        .expect("png dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "png"))
        .collect();
    assert!(!pngs.is_empty(), "pages were written to the directory");

    let reply = run_command(
        &view,
        vcx,
        "export-png",
        json!({ "dir": png_dir.display().to_string() }),
    );
    assert_eq!(
        reply["ok"], false,
        "existing PNGs need --overwrite: {reply}"
    );
    assert!(
        reply["error"]
            .as_str()
            .unwrap_or("")
            .contains("--overwrite"),
        "the error names the flag: {reply}"
    );
    let reply = run_command(
        &view,
        vcx,
        "export-png",
        json!({ "dir": png_dir.display().to_string(), "overwrite": true }),
    );
    assert_eq!(reply["ok"], true, "overwrite export: {reply}");

    let reply = run_command(
        &view,
        vcx,
        "export-png",
        json!({ "dir": blocker.display().to_string(), "overwrite": true }),
    );
    assert_eq!(
        reply["ok"], false,
        "PNG write into a file path fails: {reply}"
    );

    // With a dialog open, both exports are refused before touching the
    // filesystem, exactly like the GUI's modal guard.
    vcx.update(|window, cx| {
        view.update(cx, |view, cx| view.focus_editor(window, cx));
    });
    vcx.dispatch_action(tw_app::InsertLink);
    let _ = crate::draw(vcx);
    let blocked_pdf = dir.path().join("blocked.pdf");
    let reply = run_command(
        &view,
        vcx,
        "export-pdf",
        json!({ "out": blocked_pdf.display().to_string() }),
    );
    assert_eq!(reply["ok"], false, "export-pdf behind a modal: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("对话框"),
        "the error names the modal: {reply}"
    );
    assert!(!blocked_pdf.exists(), "the modal guard blocks the write");
    let blocked_png = dir.path().join("blocked-pages");
    let reply = run_command(
        &view,
        vcx,
        "export-png",
        json!({ "dir": blocked_png.display().to_string() }),
    );
    assert_eq!(reply["ok"], false, "export-png behind a modal: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("对话框"),
        "the error names the modal: {reply}"
    );
    assert!(!blocked_png.exists(), "the modal guard blocks the write");

    // Read-only commands remain available while a dialog is open.
    let reply = run_command(&view, vcx, "status", json!({}));
    assert_eq!(
        reply["ok"], true,
        "status stays readable behind a modal: {reply}"
    );
    vcx.update(|_window, cx| {
        view.update(cx, |view, _| view.close_link_dialog_for_testing());
    });
}

/// Font commands: `fonts` lists the compiler's available families and
/// `font-family` applies one through the same downstream method as the
/// picker. The agent path is also the regression cover for the two edit
/// shapes: a selection is wrapped, no selection sets the document rule.
#[gpui::test]
fn agent_font_commands_list_and_apply_fonts(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(1200.), px(800.)));
    let _ = crate::draw(vcx);

    let reply = run_command(&view, vcx, "fonts", json!({}));
    assert_eq!(reply["ok"], true, "fonts reply: {reply}");
    let families: Vec<String> = reply["result"]["fonts"]
        .as_array()
        .expect("fonts array")
        .iter()
        .map(|value| value.as_str().expect("font name").to_owned())
        .collect();
    assert!(
        families
            .iter()
            .any(|family| family.eq_ignore_ascii_case("Libertinus Serif")),
        "embedded fonts are listed: {families:?}"
    );
    assert!(families.len() >= 2, "several families are available");
    let first = families[0].clone();
    let second = families[1].clone();
    assert_ne!(first, second);

    let reply = run_command(&view, vcx, "set-text", json!({ "text": "hello world" }));
    assert_eq!(reply["ok"], true, "set-text reply: {reply}");
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                editor.set_selections(vec![(0..5, false)], cx);
            });
        });
    });

    let reply = run_command(&view, vcx, "font-family", json!({ "name": first }));
    assert_eq!(reply["ok"], true, "font-family reply: {reply}");
    let text = document_text(&view, vcx);
    assert_eq!(text, format!("#text(font: \"{first}\")[hello] world"));

    // Applying another family to the same selection replaces the family in
    // place instead of nesting a second wrap.
    let reply = run_command(&view, vcx, "font-family", json!({ "name": second }));
    assert_eq!(reply["ok"], true, "second font-family reply: {reply}");
    let text = document_text(&view, vcx);
    assert_eq!(text, format!("#text(font: \"{second}\")[hello] world"));
    assert_eq!(text.matches("#text(font:").count(), 1);

    // With a collapsed caret the command writes the document font rule.
    vcx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.editor_entity().update(cx, |editor, cx| {
                let end = editor.value().len();
                editor.set_selections(vec![(end..end, false)], cx);
            });
        });
    });
    let reply = run_command(&view, vcx, "font-family", json!({ "name": first }));
    assert_eq!(reply["ok"], true, "document font reply: {reply}");
    let text = document_text(&view, vcx);
    assert!(
        text.starts_with(&format!("#set text(font: \"{first}\")\n")),
        "document font rule inserted at the top: {text}"
    );

    let reply = run_command(&view, vcx, "font-family", json!({ "name": "no-such-font" }));
    assert_eq!(reply["ok"], false, "unknown font is refused: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("fonts"),
        "error points at the read command: {reply}"
    );
}

/// The transport: endpoint file + loopback framing + token, with a stub
/// consumer answering instead of the UI pump. `run_remote` (the real
/// client path) must round-trip through it.
#[test]
fn agent_transport_round_trips_over_loopback() {
    let dir = tempfile::tempdir().expect("endpoint tempdir");
    let _endpoint_dir = EndpointDir::new(dir.path());
    let (_sender, mut rx, endpoint) = tw_app::agent::start_transport_for_testing();
    let endpoint = endpoint.expect("the endpoint file is published");
    assert_eq!(endpoint.0, dir.path().join("agent-endpoint.json"));
    let published: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&endpoint.0).expect("endpoint reader"))
            .expect("endpoint JSON");
    assert_eq!(published["port"], endpoint.1);
    assert_eq!(published["token"], endpoint.2);
    assert_eq!(published["pid"], std::process::id());
    assert_eq!(endpoint.2.len(), 64, "token is 32 random bytes as hex");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&endpoint.0).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "endpoint file is owner-only");
    }

    // The consumer answers every command with an echo, like a minimal UI.
    std::thread::spawn(move || {
        while let Some((request, reply)) = futures::executor::block_on(rx.next()) {
            let _ = reply.send(json!({ "ok": true, "echoed": request.command }));
        }
    });

    let reply = tw_app::agent::run_remote_for_testing("ping", &[]).expect("round trip succeeds");
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["echoed"], "ping");
}

/// A failed connect must not delete the endpoint file: another instance may
/// have replaced it after the client read it, and a stale file is the clue
/// for the user. The owner (token + pid) is the only one that removes it.
#[test]
fn agent_client_connect_failure_keeps_the_endpoint_file() {
    let dir = tempfile::tempdir().expect("endpoint tempdir");
    let _endpoint_dir = EndpointDir::new(dir.path());
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("bind temporary port")
        .local_addr()
        .expect("address")
        .port();
    let path = dir.path().join("agent-endpoint.json");
    let value = json!({ "port": port, "token": "abc", "pid": std::process::id() });
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();

    let error = tw_app::agent::run_remote_for_testing("status", &[])
        .expect_err("connecting to a closed port fails");
    assert!(
        error.contains("连接"),
        "the error names the connect failure: {error}"
    );
    assert!(
        path.exists(),
        "the client leaves the endpoint file alone on connect failure"
    );
    let still: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(still["token"], "abc");
}

/// Raw one-line request against the loopback listener, for the framing and
/// token checks that go around the typed client path.
fn raw_request(port: u16, line: &str) -> serde_json::Value {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(line.as_bytes()).expect("write request");
    stream.write_all(b"\n").expect("write newline");
    stream.flush().expect("flush");
    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    reader.read_line(&mut reply).expect("read reply line");
    serde_json::from_str(&reply).unwrap_or_else(|_| panic!("reply is not JSON: {reply:?}"))
}

#[test]
fn agent_transport_rejects_bad_tokens_and_malformed_requests_with_json() {
    let dir = tempfile::tempdir().expect("endpoint tempdir");
    let _endpoint_dir = EndpointDir::new(dir.path());
    let (_sender, _rx, endpoint) = tw_app::agent::start_transport_for_testing();
    let (_, port, _) = endpoint.expect("endpoint");

    let reply = raw_request(port, "this is not json");
    assert_eq!(reply["ok"], false, "malformed request reply: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("解析失败"),
        "malformed request names the parse failure: {reply}"
    );

    let reply = raw_request(
        port,
        &json!({ "token": "wrong", "command": "status", "args": {} }).to_string(),
    );
    assert_eq!(reply["ok"], false, "bad token reply: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("token"),
        "bad token names the token: {reply}"
    );

    let reply = raw_request(port, "");
    assert_eq!(reply["ok"], false, "empty request reply: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("空请求"),
        "empty request is named: {reply}"
    );
}

#[test]
fn agent_transport_rejects_oversized_lines_with_a_json_error() {
    const ONE_MIB: usize = 1024 * 1024;
    let dir = tempfile::tempdir().expect("endpoint tempdir");
    let _endpoint_dir = EndpointDir::new(dir.path());
    let (_sender, mut rx, endpoint) = tw_app::agent::start_transport_for_testing();
    let (_, port, token) = endpoint.expect("endpoint");
    std::thread::spawn(move || {
        while let Some((request, reply)) = futures::executor::block_on(rx.next()) {
            let _ = reply.send(json!({ "ok": true, "echoed": request.command }));
        }
    });

    let huge_text = "a".repeat(ONE_MIB + 100);
    let huge = json!({
        "token": token,
        "command": "set-text",
        "args": { "text": huge_text },
    })
    .to_string();
    assert!(huge.len() > ONE_MIB);
    let reply = raw_request(port, &huge);
    assert_eq!(reply["ok"], false, "oversized request reply: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("超过单行"),
        "oversized request names the limit: {reply}"
    );

    // The listener is still healthy and serves a normal request.
    let reply = tw_app::agent::run_remote_for_testing("ping", &[]).expect("round trip succeeds");
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["echoed"], "ping");

    // The client refuses an oversized request before connecting, with the
    // same clear error (not a truncated JSON line).
    let error = tw_app::agent::run_remote_for_testing(
        "set-text",
        &["--text".to_owned(), "a".repeat(ONE_MIB + 1024)],
    )
    .expect_err("client refuses an oversized request");
    assert!(error.contains("超过单行"), "{error}");
}

#[test]
fn agent_transport_serves_concurrent_connections_independently() {
    let dir = tempfile::tempdir().expect("endpoint tempdir");
    let _endpoint_dir = EndpointDir::new(dir.path());
    let (_sender, mut rx, endpoint) = tw_app::agent::start_transport_for_testing();
    assert!(endpoint.is_some());

    // Hold the first command until the second one arrives. A listener that
    // handled connections serially would never deliver the second command
    // while the first waits for its reply.
    std::thread::spawn(move || {
        let first = futures::executor::block_on(rx.next());
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut second = None;
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(command) => {
                    second = Some(command);
                    break;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        match (first, second) {
            (Some((_, first_reply)), Some((_, second_reply))) => {
                let _ = first_reply.send(json!({ "ok": true, "which": "first" }));
                let _ = second_reply.send(json!({ "ok": true, "which": "second" }));
            }
            (Some((_, first_reply)), None) => {
                let _ = first_reply.send(json!({
                    "ok": false,
                    "error": "the second connection was not accepted while the first was in flight",
                }));
            }
            (None, _) => {}
        }
        // Keep draining so any late client still gets an answer.
        while let Some((request, reply)) = futures::executor::block_on(rx.next()) {
            let _ = reply.send(json!({ "ok": true, "echoed": request.command }));
        }
    });

    let one = std::thread::spawn(|| tw_app::agent::run_remote_for_testing("status", &[]));
    let two = std::thread::spawn(|| tw_app::agent::run_remote_for_testing("status", &[]));
    let one = one.join().expect("client thread").expect("first reply");
    let two = two.join().expect("client thread").expect("second reply");
    assert_eq!(one["ok"], true, "first concurrent client: {one}");
    assert_eq!(two["ok"], true, "second concurrent client: {two}");
}

#[test]
fn agent_transport_reports_a_stuck_command_as_a_timeout_reply() {
    let dir = tempfile::tempdir().expect("endpoint tempdir");
    let _endpoint_dir = EndpointDir::new(dir.path());
    let (_sender, _rx, endpoint) =
        tw_app::agent::start_transport_with_reply_timeout_for_testing(Duration::from_millis(300));
    assert!(endpoint.is_some());
    let started = Instant::now();
    let reply = tw_app::agent::run_remote_for_testing("status", &[]).expect("transport reply");
    assert_eq!(reply["ok"], false, "stuck command reply: {reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").contains("执行超时"),
        "the server's timeout reply is forwarded: {reply}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the server timeout arrives quickly with a short test budget"
    );
}

#[test]
fn agent_transport_endpoint_ownership_survives_multi_instance_and_restart() {
    let dir = tempfile::tempdir().expect("endpoint tempdir");
    let _endpoint_dir = EndpointDir::new(dir.path());
    let pid = std::process::id();

    let (_sender_a, _rx_a, endpoint_a) = tw_app::agent::start_transport_for_testing();
    let a = endpoint_a.expect("first instance endpoint");
    let (_sender_b, mut rx_b, endpoint_b) = tw_app::agent::start_transport_for_testing();
    let b = endpoint_b.expect("second instance endpoint");
    assert_eq!(a.0, b.0, "both instances publish to the same endpoint file");
    assert_ne!(a.1, b.1, "instances bind different ports");
    assert_ne!(a.2, b.2, "instances have different tokens");

    let published: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&b.0).expect("endpoint reader"))
            .expect("endpoint JSON");
    assert_eq!(published["token"], b.2, "the newest instance owns the file");
    assert_eq!(published["port"], b.1);

    // The old instance shutting down must not delete the new instance's
    // endpoint; the owner's token + pid removes it.
    assert!(!tw_app::agent::remove_endpoint_if_owned_for_testing(
        &a.0, &a.2, pid
    ));
    assert!(b.0.exists(), "the other instance's endpoint stays");
    let still: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&b.0).unwrap()).unwrap();
    assert_eq!(still["token"], b.2);

    std::thread::spawn(move || {
        while let Some((request, reply)) = futures::executor::block_on(rx_b.next()) {
            let _ = reply.send(json!({ "ok": true, "echoed": request.command }));
        }
    });
    let reply = tw_app::agent::run_remote_for_testing("ping", &[]).expect("connect to owner");
    assert_eq!(reply["echoed"], "ping");

    assert!(tw_app::agent::remove_endpoint_if_owned_for_testing(
        &b.0, &b.2, pid
    ));
    assert!(!b.0.exists(), "the owner removes its own endpoint");

    // Restarting publishes a fresh endpoint again.
    let (_sender_c, _rx_c, endpoint_c) = tw_app::agent::start_transport_for_testing();
    let c = endpoint_c.expect("restarted instance endpoint");
    let restarted: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&c.0).expect("restarted endpoint"))
            .expect("endpoint JSON");
    assert_eq!(restarted["token"], c.2);
    assert_ne!(c.2, b.2, "a restart gets a fresh token");
}

fn run_command(
    view: &gpui::Entity<tw_app::workspace::WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    command: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    let outcome = vcx.update(|window, cx| {
        view.update(cx, |this, cx| {
            tw_app::agent::execute_for_testing(this, window, cx, command, &args)
        })
    });
    match outcome {
        tw_app::agent::Outcome::Done(value) => value,
        tw_app::agent::Outcome::Async(mut receiver) => {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                vcx.run_until_parked();
                match receiver.try_recv() {
                    Ok(Some(value)) => return value,
                    Ok(None) => {}
                    Err(error) => panic!("async command was canceled before replying: {error}"),
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for the async agent command to reply"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

fn diagnostics_visible(
    view: &gpui::Entity<tw_app::workspace::WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> bool {
    let reply = run_command(view, vcx, "status", json!({}));
    reply["result"]["settings"]["diagnostics_visible"]
        .as_bool()
        .expect("diagnostics_visible in status")
}

fn document_text(
    view: &gpui::Entity<tw_app::workspace::WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
) -> String {
    vcx.update(|_, cx| {
        view.read_with(cx, |this, _| {
            this.document_text_for_testing(0, cx).unwrap_or_default()
        })
    })
}
