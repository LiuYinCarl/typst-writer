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

#[test]
fn package_from_cache_compiles() {
    let cache = TempDir::new().unwrap();
    install_fake_package(&cache);

    let engine = Engine::new(EngineConfig {
        package_cache_dirs: vec![cache.path().to_path_buf()],
        ..Default::default()
    })
    .unwrap();

    engine.submit(DOC.to_string());
    let output = engine
        .compile_blocking(Duration::from_secs(30))
        .expect("compile should succeed");

    assert!(
        output.pages.iter().all(|p| !p.rgba.is_empty()),
        "rendered pages must contain pixels"
    );
    assert!(
        output
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "unexpected error diagnostics: {:?}",
        output.diagnostics
    );
    let text = String::from_utf8_lossy(&output.pages[0].rgba).to_string();
    assert!(!text.is_empty());
}

#[test]
fn missing_package_yields_graceful_diagnostic() {
    let engine = Engine::new(EngineConfig {
        package_cache_dirs: vec![TempDir::new().unwrap().path().to_path_buf()],
        ..Default::default()
    })
    .unwrap();

    engine.submit(DOC.to_string());
    let output = engine
        .compile_blocking(Duration::from_secs(30))
        .expect("compile returns an output even on failure");

    assert!(output.pages.is_empty(), "no pages without the package");
    let has_package_error = output.diagnostics.iter().any(|d| {
        d.severity == Severity::Error
            && (d.message.contains("fake-pkg") || d.message.contains("package"))
    });
    assert!(
        has_package_error,
        "expected a package-related error, got: {:?}",
        output.diagnostics
    );
}

#[test]
fn second_cache_root_is_searched() {
    let empty = TempDir::new().unwrap();
    let populated = TempDir::new().unwrap();
    install_fake_package(&populated);

    let engine = Engine::new(EngineConfig {
        package_cache_dirs: vec![empty.path().to_path_buf(), populated.path().to_path_buf()],
        ..Default::default()
    })
    .unwrap();

    engine.submit(DOC.to_string());
    let output = engine
        .compile_blocking(Duration::from_secs(30))
        .expect("compile should search all cache roots");

    assert!(
        output
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "unexpected error diagnostics: {:?}",
        output.diagnostics
    );
}
