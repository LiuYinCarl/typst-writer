//! End-to-end stdio transport tests that run on every platform.
//!
//! These use the test-only `tw_lsp_test_child` binary instead of platform shell
//! commands (`cat`, `sh`, `cmd`), so the real reader/writer/teardown paths are
//! exercised on Windows as well as Unix.

use std::time::{Duration, Instant};

use tw_lsp::{ClientConfig, LspError, LspEvent, ServerCommand, spawn};

fn helper_command(mode: &str) -> ServerCommand {
    ServerCommand {
        program: env!("CARGO_BIN_EXE_tw_lsp_test_child").to_owned(),
        args: vec![mode.to_owned()],
    }
}

fn wait_event(
    events: &crossbeam_channel::Receiver<LspEvent>,
    predicate: impl Fn(&LspEvent) -> bool,
) -> LspEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(remaining) {
            Ok(event) if predicate(&event) => return event,
            Ok(_) => continue,
            Err(_) => panic!("timed out waiting for the expected LSP event"),
        }
    }
}

#[test]
fn echo_child_round_trip_and_clean_shutdown() {
    let config = ClientConfig {
        server_command: helper_command("echo"),
        request_timeout: Duration::from_secs(2),
        ..ClientConfig::default()
    };
    let (handle, events) = spawn(config).expect("spawn echo helper");

    // Echoing the initialize request makes the client treat it as a server
    // request and answer MethodNotFound; that reply comes back as the error
    // for the initialize request.
    let error = handle.initialize(None).unwrap_err();
    assert!(
        matches!(error, LspError::Server { code: -32601, .. }),
        "unexpected initialize result through echo server: {error:?}"
    );

    handle.did_open("file:///w/doc.typ", "= Doc\n");
    let event = wait_event(
        &events,
        |event| matches!(event, LspEvent::ServerMessage { method, .. } if method == "textDocument/didOpen"),
    );
    let LspEvent::ServerMessage { method, params } = event else {
        unreachable!("predicate guarantees the variant");
    };
    assert_eq!(method, "textDocument/didOpen");
    assert_eq!(params["textDocument"]["uri"], "file:///w/doc.typ");

    let started = Instant::now();
    handle.shutdown_exit();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "shutdown_exit took {:?} on an echo child",
        started.elapsed()
    );
    let event = wait_event(&events, |event| matches!(event, LspEvent::Exited(_)));
    let LspEvent::Exited(reason) = event else {
        unreachable!("predicate guarantees the variant");
    };
    assert!(
        reason
            .as_deref()
            .is_some_and(|text| text.contains("code 0")),
        "echo child should exit cleanly after stdin closes: {reason:?}"
    );
}

/// The child never reads stdin and never exits on its own. A large didOpen
/// frame fills the pipe and leaves the writer thread blocked in write_all;
/// shutdown_exit must still return promptly by killing the child after its
/// adaptive grace period instead of waiting forever for the writer or reader.
#[test]
fn shutdown_exit_is_bounded_when_the_child_never_reads_stdin() {
    let config = ClientConfig {
        server_command: helper_command("hang"),
        request_timeout: Duration::from_millis(100),
        ..ClientConfig::default()
    };
    let (handle, events) = spawn(config).expect("spawn hanging helper");
    let huge = "x".repeat(2 * 1024 * 1024);
    handle.did_open("file:///w/hang.typ", &huge);
    std::thread::sleep(Duration::from_millis(50));

    let started = Instant::now();
    handle.shutdown_exit();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "shutdown_exit must not hang on a child that ignores stdin: {elapsed:?}"
    );

    let event = wait_event(&events, |event| matches!(event, LspEvent::Exited(_)));
    let LspEvent::Exited(reason) = event else {
        unreachable!("predicate guarantees the variant");
    };
    assert!(
        reason.is_some(),
        "a killed child must report an exit reason, got {reason:?}"
    );
}

#[test]
fn dropping_the_last_handle_is_bounded_when_the_child_never_reads_stdin() {
    let config = ClientConfig {
        server_command: helper_command("hang"),
        request_timeout: Duration::from_millis(100),
        ..ClientConfig::default()
    };
    let (handle, events) = spawn(config).expect("spawn hanging helper");
    let huge = "x".repeat(2 * 1024 * 1024);
    handle.did_open("file:///w/hang.typ", &huge);
    std::thread::sleep(Duration::from_millis(50));

    let started = Instant::now();
    drop(handle);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "dropping the last handle must not hang on a child that ignores stdin: {elapsed:?}"
    );
    let event = wait_event(&events, |event| matches!(event, LspEvent::Exited(_)));
    assert!(matches!(event, LspEvent::Exited(Some(_))));
}
