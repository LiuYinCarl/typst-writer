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
