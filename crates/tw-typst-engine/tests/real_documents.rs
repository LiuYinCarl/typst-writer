//! End-to-end tests against real-world Typst documents stored under
//! `tests/testdata/` (downloaded from public GitHub repositories, cut down
//! to what the compiled documents themselves import).
//!
//! These documents exercise the whole pipeline -- multi-file projects,
//! `@preview` packages, project-local fonts, images, CJK text and heavy
//! math -- wherever the local package cache holds the packages they import
//! (tinymist populates that cache alongside the editor). Where it does not,
//! as on CI runners, each test pins the fallback contract instead and says
//! so: the compile returns a package error and no page. The full
//! assertions therefore only run on a machine that has compiled the same
//! documents in the editor first.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tw_typst_engine::{CompileOutput, Engine, EngineConfig, Severity};

/// Ceiling for one compile of a heavy real document.
const COMPILE_TIMEOUT: Duration = Duration::from_secs(300);
const PDF_TIMEOUT: Duration = Duration::from_secs(60);

fn testdata_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("testdata")
}

/// Read a test source. The test data is part of the repository, so a
/// missing file is a broken checkout rather than a reason to skip.
///
/// A transient read failure once made this panic without evidence of why,
/// so the failure report spells out everything that distinguishes the
/// causes: the exact path, the io error kind, and the file's observable
/// state at the moment of the failure.
fn source_of(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| {
        let metadata = std::fs::metadata(path)
            .map(|meta| {
                format!(
                    "{} bytes, modified {:?}",
                    meta.len(),
                    meta.modified().ok()
                )
            })
            .unwrap_or_else(|meta_error| {
                format!(
                    "not stat-able ({meta_error}); parent exists: {}, is dir: {}",
                    path.parent().is_some_and(|p| p.exists()),
                    path.is_dir(),
                )
            });
        panic!(
            "failed to read {}: kind={:?}: {e}; state at failure: {metadata}",
            path.display(),
            e.kind()
        )
    })
}

/// An engine compiling under `root`, scanning `extra_font_dirs` in
/// addition to the system font directories.
fn engine_under(root: PathBuf, extra_font_dirs: impl IntoIterator<Item = PathBuf>) -> Engine {
    let mut font_dirs = EngineConfig::default().font_dirs;
    font_dirs.extend(extra_font_dirs);
    Engine::new(EngineConfig {
        root_dir: Some(root),
        font_dirs,
        ..Default::default()
    })
    .unwrap()
}

/// The error diagnostics that report a package as missing or unknown: the
/// sign that a document's `@preview` imports did not resolve.
fn package_errors(output: &CompileOutput) -> Vec<&tw_typst_engine::Diagnostic> {
    output
        .diagnostics
        .iter()
        .filter(|diag| diag.severity == Severity::Error && diag.message.contains("package"))
        .collect()
}

/// Compile a real document that imports `@preview` packages, resolved from
/// the local package cache. `Some(output)` when they resolved. `None` when
/// they did not -- CI runners have no cache -- after pinning the contract
/// for that case: the compile returns (the unwrap here is part of the
/// check: no hang, no panic), names a package in its error diagnostics and
/// renders no page. The calling test's full assertions then only run where
/// tinymist has compiled the same document before.
#[allow(clippy::print_stderr)]
fn compiled_with_local_packages(engine: &Engine, label: &str) -> Option<Arc<CompileOutput>> {
    let output = engine
        .compile_blocking(COMPILE_TIMEOUT)
        .unwrap_or_else(|e| panic!("{label}: compile failed: {e:?}"));
    let missing = package_errors(&output);
    if missing.is_empty() {
        return Some(output);
    }
    assert!(
        output.pages.is_empty(),
        "{label}: no pages when a package is missing"
    );
    eprintln!(
        "{label}: @preview packages missing from the local cache; only the fallback contract is asserted ({})",
        missing[0].message
    );
    None
}

/// Assert the success path on an already compiled document: no error
/// diagnostics, at least one page with actual pixels, and a valid PDF
/// export. Returns the page count.
fn assert_successful_compile(engine: &Engine, output: &CompileOutput, label: &str) -> usize {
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
        .export_pdf(PDF_TIMEOUT)
        .unwrap_or_else(|e| panic!("{label}: pdf export failed: {e:?}"));
    assert!(
        pdf.starts_with(b"%PDF"),
        "{label}: exported pdf has wrong magic"
    );
    output.pages.len()
}

#[test]
fn equation_sheet_compiles_or_reports_missing_packages() {
    let root = testdata_dir();
    let engine = engine_under(root.clone(), []);
    let text = source_of(&root.join("eq-sheet.typ"));
    engine.submit(text.clone());
    let Some(output) = compiled_with_local_packages(&engine, "eq-sheet") else {
        return;
    };
    assert_successful_compile(&engine, &output, "eq-sheet");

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
}

#[test]
fn differential_equations_notes_compile_or_report_missing_packages() {
    let root = testdata_dir().join("diff-eq");
    let engine = engine_under(root.clone(), []);
    engine.submit(source_of(&root.join("diff-eq.typ")));
    let Some(output) = compiled_with_local_packages(&engine, "diff-eq") else {
        return;
    };
    assert_successful_compile(&engine, &output, "diff-eq");
}

#[test]
fn chinese_thesis_compiles_or_reports_missing_packages() {
    let root = testdata_dir().join("nudt-paper");
    assert!(
        root.join("thesis.typ").is_file(),
        "thesis test data missing at {}",
        root.display()
    );
    // The template's own fonts sit next to the document.
    let engine = engine_under(root.clone(), [root.join("font")]);
    engine.submit(source_of(&root.join("thesis.typ")));
    let Some(output) = compiled_with_local_packages(&engine, "thesis") else {
        return;
    };
    assert_successful_compile(&engine, &output, "thesis");
    // A real thesis spans several pages.
    assert!(output.pages.len() >= 2, "thesis: expected multiple pages");
}
