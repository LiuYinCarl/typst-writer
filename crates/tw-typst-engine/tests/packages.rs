//! Package-cache resolution: documents importing `@preview/...` packages
//! compile when the package exists in one of the configured cache roots,
//! and fail gracefully with a package-not-found diagnostic otherwise.

use std::path::PathBuf;
use std::time::Duration;

use tempfile::TempDir;
use tw_typst_engine::{Engine, EngineConfig, Severity};

const MANIFEST: &str = r#"
[package]
name = "fake-pkg"
version = "0.1.0"
entrypoint = "src/lib.typ"
compiler = "0.15.0"
"#;

const LIB: &str = "#let greet = \"Hello from fake package\"\n";

const DOC: &str = "#import \"@preview/fake-pkg:0.1.0\": greet\n\n#greet\n";

/// Lay out a fake package in `cache` following the standard Typst storage
/// layout (`<cache>/preview/fake-pkg/0.1.0/...`).
fn install_fake_package(cache: &TempDir) {
    install_package_with(cache, LIB, None);
}

/// Lay out a fake package with a custom entrypoint source and an optional
/// extra file next to it under `src/`.
fn install_package_with(cache: &TempDir, lib: &str, extra: Option<&str>) {
    let root = cache.path().join("preview").join("fake-pkg").join("0.1.0");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("typst.toml"), MANIFEST).unwrap();
    std::fs::write(root.join("src/lib.typ"), lib).unwrap();
    if let Some(extra) = extra {
        std::fs::write(root.join("src/extra.typ"), extra).unwrap();
    }
}

/// An engine whose package cache roots are `roots`, with the document
/// submitted and compiled through to its output.
fn compile_with_caches(
    roots: &[std::path::PathBuf],
) -> std::sync::Arc<tw_typst_engine::CompileOutput> {
    let engine = Engine::new(EngineConfig {
        package_cache_dirs: roots.to_vec(),
        ..Default::default()
    })
    .unwrap();
    engine.submit(DOC.to_string());
    engine
        .compile_blocking(Duration::from_secs(30))
        .expect("compile returns an output, with or without the package")
}

/// The package's text reached the page: at least one page, every page
/// carrying non-white pixels, and no error diagnostic. The contrast is the
/// blank output of `missing_package_yields_graceful_diagnostic`.
fn assert_package_text_rendered(output: &tw_typst_engine::CompileOutput) {
    assert!(
        !output.pages.is_empty(),
        "the import resolved: the document renders pages"
    );
    for (i, page) in output.pages.iter().enumerate() {
        let white = [255_u8, 255, 255, 255];
        assert!(
            page.rgba.as_chunks::<4>().0.iter().any(|px| px != &white),
            "page {i} should carry the package's text pixels"
        );
    }
    assert!(
        output
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "unexpected error diagnostics: {:?}",
        output.diagnostics
    );
}

/// All error diagnostic messages joined for substring assertions.
fn error_text(output: &tw_typst_engine::CompileOutput) -> String {
    output
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn package_from_cache_compiles() {
    let cache = TempDir::new().unwrap();
    install_fake_package(&cache);

    assert_package_text_rendered(&compile_with_caches(&[cache.path().to_path_buf()]));
}

#[test]
fn missing_package_yields_graceful_diagnostic() {
    let output = compile_with_caches(&[TempDir::new().unwrap().path().to_path_buf()]);

    assert!(output.pages.is_empty(), "no pages without the package");
    let text = error_text(&output);
    assert!(
        text.contains("package not found"),
        "only a truly absent package may report package-not-found, got: {text}"
    );
    assert!(
        text.contains("@preview/fake-pkg:0.1.0"),
        "the missing-package error must name the spec, got: {text}"
    );
}

#[test]
fn second_cache_root_is_searched() {
    let empty = TempDir::new().unwrap();
    let populated = TempDir::new().unwrap();
    install_fake_package(&populated);

    // The first root alone yields nothing; only the second one has the
    // package, so a rendered page proves the engine went on to search it.
    assert_package_text_rendered(&compile_with_caches(&[
        empty.path().to_path_buf(),
        populated.path().to_path_buf(),
    ]));
}

// The package directory exists, so its manifest and entrypoint are read from
// it. A missing entrypoint is a file error, not a report that the package is
// absent.
#[test]
fn existing_package_with_missing_entrypoint_is_a_file_error() {
    let cache = TempDir::new().unwrap();
    install_fake_package(&cache);
    std::fs::remove_file(cache.path().join("preview/fake-pkg/0.1.0/src/lib.typ")).unwrap();

    let output = compile_with_caches(&[cache.path().to_path_buf()]);
    assert!(output.pages.is_empty());
    let text = error_text(&output);
    assert!(
        text.contains("file not found") && text.contains("lib.typ"),
        "a missing file inside an existing package must be a file error naming the path, got: {text}"
    );
    assert!(
        !text.contains("package not found"),
        "the package itself exists; its missing entrypoint must not be reported as a missing package: {text}"
    );
}

// The first root that contains the package owns every file of that package.
// A file missing there must not be filled in from another cache root that
// also holds a copy of the package.
#[test]
fn package_files_are_never_stitched_across_cache_roots() {
    let first = TempDir::new().unwrap();
    let second = TempDir::new().unwrap();
    // First root: the package exists, but its entrypoint imports a file that
    // only the second root's copy provides.
    install_package_with(
        &first,
        "#import \"extra.typ\": value\n#let greet = value\n",
        None,
    );
    install_package_with(
        &second,
        "#let greet = \"from the second root\"\n",
        Some("#let value = \"FROM-SECOND-ROOT\"\n"),
    );

    let roots: Vec<PathBuf> = vec![first.path().to_path_buf(), second.path().to_path_buf()];
    let output = compile_with_caches(&roots);
    assert!(
        output.pages.is_empty(),
        "files from the second root's package must not complete the first root's package"
    );
    let text = error_text(&output);
    assert!(
        text.contains("extra.typ") && text.contains("file not found"),
        "the missing file must be reported as a file error from the first root, got: {text}"
    );
    assert!(
        !text.contains("package not found"),
        "the package exists in the first root, got: {text}"
    );
}

// The chosen package root is stable within one package: a file present in
// the first root is read from there, never shadowed by the second root.
#[test]
fn first_package_root_wins_for_every_file() {
    let first = TempDir::new().unwrap();
    let second = TempDir::new().unwrap();
    install_package_with(
        &first,
        "#import \"extra.typ\": value\n#let greet = value\n",
        Some("#let value = \"FROM-FIRST-ROOT\"\n"),
    );
    install_package_with(
        &second,
        // Invalid on purpose: if the second root's entrypoint were ever used,
        // this would surface as an error even though the first root is valid.
        "#let greet = unknown-function()\n",
        Some("#let value = \"FROM-SECOND-ROOT\"\n"),
    );

    let engine = Engine::new(EngineConfig {
        package_cache_dirs: vec![first.path().to_path_buf(), second.path().to_path_buf()],
        ..Default::default()
    })
    .unwrap();
    engine.submit(DOC.to_string());
    let output = engine
        .compile_blocking(Duration::from_secs(30))
        .expect("compile returns an output");
    assert!(
        error_text(&output).is_empty(),
        "unexpected diagnostics: {:?}",
        output.diagnostics
    );
    assert!(!output.pages.is_empty(), "the first root's package renders");

    // The package's own source is the first root's file; the entry's
    // diagnostics, if any, must not point at the second root.
    let first_root = first.path().to_path_buf();
    let second_root = second.path().to_path_buf();
    assert!(
        !output
            .diagnostics
            .iter()
            .filter_map(|d| d.file.as_ref())
            .any(|file| file.starts_with(&second_root)),
        "no diagnostic may come from the unused second root: {:?}",
        output.diagnostics
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .filter_map(|d| d.file.as_ref())
            .any(|file| file.starts_with(&first_root)),
        "package diagnostic files use the spec display path, not a cache root: {:?}",
        output.diagnostics
    );
}
