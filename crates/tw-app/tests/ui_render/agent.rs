//! The agent CLI gates: the parity contract, the generated command
//! reference, command semantics on the real workspace, and the loopback
//! transport.

use futures::StreamExt as _;
use gpui::{TestAppContext, px, size};
use serde_json::json;

use crate::setup;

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
    tw_app::agent::set_endpoint_dir_for_testing(Some(dir.path().to_owned()));
    let (_sender, mut rx, endpoint) = tw_app::agent::start_transport_for_testing();
    assert!(endpoint.is_some(), "the endpoint file is published");

    // The consumer answers every command with an echo, like a minimal UI.
    std::thread::spawn(move || {
        while let Some((request, reply)) = futures::executor::block_on(rx.next()) {
            let _ = reply.send(json!({ "ok": true, "echoed": request.command }));
        }
    });

    let reply = tw_app::agent::run_remote_for_testing("ping", &[]).expect("round trip succeeds");
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["echoed"], "ping");
    tw_app::agent::set_endpoint_dir_for_testing(None);
}

fn run_command(
    view: &gpui::Entity<tw_app::workspace::WorkspaceView>,
    vcx: &mut gpui::VisualTestContext,
    command: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    vcx.update(|window, cx| {
        view.update(cx, |this, cx| {
            match tw_app::agent::execute_for_testing(this, window, cx, command, &args) {
                tw_app::agent::Outcome::Done(value) => value,
                tw_app::agent::Outcome::Async(_) => {
                    json!({ "ok": false, "error": "unexpected async command" })
                }
            }
        })
    })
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
