//! Language-server startup: `with_storage` returns before `initialize`
//! finishes, and an unexpected server exit recovers through the bounded
//! automatic reconnect.
//!
//! The round trips talk to the real tinymist when it is on PATH and skip
//! otherwise (CI runners), the same convention as the completion tests.

use std::time::{Duration, Instant};

use gpui::TestAppContext;

use super::*;

fn tinymist_on_path() -> bool {
    std::process::Command::new("tinymist")
        .arg("--version")
        .output()
        .is_ok()
}

/// The first reconnect's wait. Mirrors the workspace's backoff start; the
/// test needs the value to advance the fake clock past the timer.
const LSP_RECONNECT_FIRST_WAIT: Duration = Duration::from_secs(1);

fn lsp_ready(view: &gpui::Entity<WorkspaceView>, vcx: &mut gpui::VisualTestContext) -> bool {
    vcx.update(|_, cx| view.read_with(cx, |view, _| view.lsp_ready()))
}

fn poll_until(
    vcx: &mut gpui::VisualTestContext,
    timeout: Duration,
    mut predicate: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        vcx.run_until_parked();
        if predicate(vcx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Startup must not block construction waiting for `initialize`: right
/// after `with_storage` returns the server is not ready yet (the old code
/// ran the blocking initialize inline, so this reads ready immediately),
/// and the server then comes up on its own.
#[gpui::test]
fn startup_does_not_block_and_becomes_ready(cx: &mut TestAppContext) {
    if !tinymist_on_path() {
        return;
    }

    let (view, vcx) = setup(cx);
    assert!(
        !lsp_ready(&view, vcx),
        "with_storage must return before initialize completes"
    );
    let ready = poll_until(vcx, Duration::from_secs(10), |vcx| lsp_ready(&view, vcx));
    assert!(ready, "tinymist should become ready on its own");
}

/// A clean server exit (the shutdown handshake, as a deliberate stop goes)
/// must be noticed and then recover through the automatic reconnect.
#[gpui::test]
fn server_exit_recovers_through_the_automatic_reconnect(cx: &mut TestAppContext) {
    if !tinymist_on_path() {
        return;
    }

    let (view, vcx) = setup(cx);
    let ready = poll_until(vcx, Duration::from_secs(10), |vcx| lsp_ready(&view, vcx));
    assert!(ready, "tinymist should become ready initially");

    vcx.update(|_, cx| view.read_with(cx, |view, _| view.shutdown_language_server()));
    let down = poll_until(vcx, Duration::from_secs(5), |vcx| !lsp_ready(&view, vcx));
    assert!(down, "the workspace should notice the server exit");

    // The reconnect waits on the executor's timer; the test scheduler only
    // moves its fake clock when told to (the external-change poll test
    // advances it the same way).
    vcx.executor().advance_clock(LSP_RECONNECT_FIRST_WAIT);

    // First reconnect waits one second, then a fresh tinymist has to come
    // up through the same startup path as the initial one.
    let recovered = poll_until(vcx, Duration::from_secs(15), |vcx| lsp_ready(&view, vcx));
    assert!(
        recovered,
        "the workspace should reconnect after the server exit"
    );
}
