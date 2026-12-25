//! Package-cache resolution: documents importing `@preview/...` packages
//! compile when the package exists in one of the configured cache roots,
//! and fail gracefully with a package-not-found diagnostic otherwise.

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
    let root = cache.path().join("preview").join("fake-pkg").join("0.1.0");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("typst.toml"), MANIFEST).unwrap();
    std::fs::write(root.join("src/lib.typ"), LIB).unwrap();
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
    let names_the_package = output
        .diagnostics
        .iter()
        .any(|d| d.severity == Severity::Error && d.message.contains("fake-pkg"));
    assert!(
        names_the_package,
        "expected an error naming the missing package, got: {:?}",
        output.diagnostics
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
