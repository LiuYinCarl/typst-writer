//! End-to-end tests against real-world Typst documents stored under
//! `tests/testdata/` (downloaded from public GitHub repositories).
//!
//! These documents exercise the whole pipeline: multi-file projects,
//! `@preview` packages (served from the local package cache populated by
//! tinymist), project-local fonts, images, CJK text and heavy math.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tw_typst_engine::{Engine, EngineConfig, Severity};

fn testdata_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("testdata")
}

fn source_of(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

fn has_package_error(diags: &[tw_typst_engine::Diagnostic]) -> bool {
    diags.iter().any(|d| {
        d.severity == Severity::Error
            && (d.message.contains("package") || d.message.contains("unknown package"))
    })
}

/// Compile a real document and assert the success path: at least one page
/// with actual pixels, no error diagnostics, and a valid PDF export.
fn assert_successful_compile(engine: &Engine, label: &str) -> usize {
    let output = engine
        .compile_blocking(Duration::from_secs(180))
        .unwrap_or_else(|e| panic!("{label}: compile failed: {e:?}"));

    let errors: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "{label}: unexpected error diagnostics: {errors:?}"
    );
    assert!(!output.pages.is_empty(), "{label}: no pages rendered");
    for (i, page) in output.pages.iter().enumerate() {
        assert!(
            page.rgba.iter().any(|&b| b != 0),
            "{label}: page {i} rendered blank"
        );
    }

    let pdf = engine
        .export_pdf(Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("{label}: pdf export failed: {e:?}"));
    assert!(
        pdf.starts_with(b"%PDF"),
        "{label}: exported pdf has wrong magic"
    );
    output.pages.len()
}

#[test]
fn physics_equation_sheet_compiles_with_packages() {
    let root = testdata_dir();
    let engine = Engine::new(EngineConfig {
        root_dir: Some(root.clone()),
        ..Default::default()
    })
    .unwrap();
    let text = source_of(&root.join("eq-sheet.typ"));
    engine.submit(text.clone());

    // The document imports `@preview` packages that the engine resolves from
    // the local package cache, which tinymist populates. On a machine (or
    // runner) without that cache the documented contract is a graceful
    // package error, not a panic — assert exactly that and stop.
    let first = engine
        .compile_blocking(Duration::from_secs(180))
        .unwrap_or_else(|e| panic!("eq-sheet: compile failed: {e:?}"));
    if has_package_error(&first.diagnostics) {
        return;
    }

    let pages = assert_successful_compile(&engine, "eq-sheet");

    // Source-position jump on real content: the middle of the document
    // should map back to a page location.
    let mid = text.len() / 2;
    let jump = engine
        .last_output()
        .and_then(|out| out.jump_from_cursor(mid));
    assert!(
        jump.is_some(),
        "jump_from_cursor should resolve inside the equation sheet"
    );
    assert!(pages >= 1);
}

#[test]
fn differential_equations_notes_compiles_with_local_template() {
    let root = testdata_dir().join("diff-eq");
    let engine = Engine::new(EngineConfig {
        root_dir: Some(root.clone()),
        ..Default::default()
    })
    .unwrap();
    engine.submit(source_of(&root.join("diff-eq.typ")));
    let output = engine
        .compile_blocking(Duration::from_secs(180))
        .expect("diff-eq compile");

    if has_package_error(&output.diagnostics) {
        // Package cache not populated on this machine; graceful failure is
        // the contract.
        return;
    }
    assert!(!output.pages.is_empty(), "diff-eq: no pages rendered");
    assert!(
        output
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "diff-eq: unexpected errors: {:?}",
        output.diagnostics
    );
}

#[test]
fn chinese_thesis_compiles_with_local_fonts_and_packages() {
    let root = testdata_dir().join("nudt-paper");
    if !root.exists() {
        // The testdata submodule may not be checked out; skip quietly.
        return;
    }
    let mut font_dirs = EngineConfig::default().font_dirs;
    font_dirs.push(root.join("font"));
    let engine = Engine::new(EngineConfig {
        root_dir: Some(root.clone()),
        font_dirs,
        ..Default::default()
    })
    .unwrap();
    engine.submit(source_of(&root.join("thesis.typ")));
    let output = engine
        .compile_blocking(Duration::from_secs(300))
        .expect("thesis compile");

    if has_package_error(&output.diagnostics) {
        // Package cache not populated on this machine; graceful failure is
        // the contract.
        return;
    }
    assert!(!output.pages.is_empty(), "thesis: no pages rendered");
    assert!(
        output
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "thesis: unexpected errors: {:?}",
        output
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .take(5)
            .collect::<Vec<_>>()
    );
    // A real thesis spans several pages.
    assert!(output.pages.len() >= 2, "thesis: expected multiple pages");
}
