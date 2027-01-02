//! Integration test against a real tinymist process.
//!
//! Excluded from the default `cargo test` run via `#[ignore]`; run explicitly
//! with `cargo test -p tw-lsp -- --ignored`. The test needs the platform's
//! tinymist binary (`tinymist` on Unix, `tinymist.exe` on Windows, as returned
//! by [`bundled_server_binary_name`]) on PATH. When it is absent the test
//! prints an explicit skip reason naming the missing binary instead of
//! silently passing; the `#[ignore]` marker keeps normal runs from counting
//! that skip as coverage.
//!
//! The opened document deliberately contains a compile error: tinymist only
//! pushes `publishDiagnostics` when a document actually has diagnostics, and a
//! fully clean document produces no notification at all.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tw_lsp::{
    ClientConfig, LspEvent, ServerCommand, bundled_server_binary_name, file_uri_from_path, spawn,
};

/// Document with one guaranteed compile error (`unknown variable: boom`).
const DOCUMENT: &str = "#set page(width: 10cm)\n= Heading\nHello #boom()\n";

fn find_tinymist() -> Option<PathBuf> {
    let binary = bundled_server_binary_name();
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(binary))
        .find(|candidate| candidate.is_file())
}

fn assert_diagnostics_arrive(
    events: &crossbeam_channel::Receiver<LspEvent>,
    uri: &str,
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(LspEvent::PublishDiagnostics {
                uri: pushed,
                version,
                diagnostics,
                ..
            }) if pushed == uri => {
                assert!(
                    version.is_none() || version == Some(1),
                    "unexpected diagnostics version {version:?}"
                );
                assert!(
                    diagnostics.iter().any(|diagnostic| diagnostic.severity
                        == Some(lsp_types::DiagnosticSeverity::ERROR)),
                    "expected at least one error diagnostic for {uri}, got: {diagnostics:?}"
                );
                return;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    panic!("no publishDiagnostics for {uri} within {timeout:?}");
}

#[test]
#[ignore = "requires the tinymist binary on PATH"]
fn real_server_handshake() {
    let Some(binary) = find_tinymist() else {
        #[allow(clippy::print_stderr)]
        {
            eprintln!(
                "skipping real_server_handshake: {} not found on PATH (install tinymist or \
                 run only the non-ignored tests)",
                bundled_server_binary_name()
            );
        }
        return;
    };

    let workspace_root: &Path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate lives in <root>/crates/tw-lsp");

    let config = ClientConfig {
        server_command: ServerCommand {
            program: binary.to_string_lossy().into_owned(),
            args: vec!["lsp".to_owned()],
        },
        ..ClientConfig::default()
    };
    let (handle, events) = spawn(config).expect("failed to spawn tinymist");

    let capabilities = handle
        .initialize(Some(
            workspace_root.to_str().expect("workspace root is utf-8"),
        ))
        .expect("initialize handshake");
    assert!(
        capabilities
            .get("capabilities")
            .is_some_and(|caps| caps.is_object()),
        "server capabilities must be an object: {capabilities}"
    );

    let document = tempfile::Builder::new()
        .prefix("tw_lsp_real_")
        .suffix(".typ")
        .tempfile()
        .expect("temp document");
    document
        .as_file()
        .write_all(DOCUMENT.as_bytes())
        .expect("write temp document");

    let uri = file_uri_from_path(document.path().to_str().expect("temp path is utf-8"));
    handle.did_open(&uri, DOCUMENT);
    assert_diagnostics_arrive(&events, &uri, Duration::from_secs(3));

    handle.did_change(&uri, 2, DOCUMENT);

    handle.shutdown_exit();
}
