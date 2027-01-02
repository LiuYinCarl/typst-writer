//! End-to-end tests against real-world Typst documents stored under
//! `tests/testdata/` (downloaded from public GitHub repositories, cut down
//! to what the compiled documents themselves import).
//!
//! These documents exercise the whole pipeline -- multi-file projects,
//! `@preview` packages, project-local fonts, images, CJK text and heavy
//! math -- wherever the local package cache holds the packages they import
//! (tinymist populates that cache alongside the editor). Where it does not,
//! as on CI runners, each `@preview` test explicitly reports that it skipped
//! its full assertions and pins only the fallback contract: the compile
//! returns, every error is a missing-package diagnostic naming the package,
//! and no page is rendered. An unrelated compile error fails the test
//! instead of being mistaken for a missing package.
//!
//! [`self_contained_project_compiles_without_any_packages`] uses no
//! external package at all and always runs its full assertions, so CI still
//! covers a real multi-file project with a local font, an image, CJK text,
//! math, PDF export and source jumps.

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
            .map(|meta| format!("{} bytes, modified {:?}", meta.len(), meta.modified().ok()))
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

/// The error diagnostics that report a `@preview` import as unavailable.
/// The match is deliberately narrow: a missing file inside an existing
/// package, a malformed manifest or an unrelated syntax error must not be
/// mistaken for "this machine has no package cache".
fn package_errors(output: &CompileOutput) -> Vec<&tw_typst_engine::Diagnostic> {
    let is_missing_package = |message: &str| {
        message.contains("@preview/")
            && (message.contains("package not found")
                || message.contains("failed to load package")
                || message.contains("package found, but version"))
    };
    output
        .diagnostics
        .iter()
        .filter(|diag| diag.severity == Severity::Error && is_missing_package(&diag.message))
        .collect()
}

/// Compile a real document that imports `@preview` packages, resolved from
/// the local package cache. `Some(output)` when they resolved. `None` when
/// they did not -- CI runners have no cache -- after pinning the contract
/// for that case: the compile returns (the unwrap here is part of the
/// check: no hang, no panic), every error names the missing package and
/// nothing else, and no page is rendered. The calling test's full assertions
/// then only run where tinymist has compiled the same document before.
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
    let all_errors: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|diag| diag.severity == Severity::Error)
        .collect();
    assert!(
        all_errors.len() == missing.len(),
        "{label}: unrelated errors must not be hidden by a missing package: {all_errors:?}"
    );
    eprintln!(
        "{label}: SKIPPED full assertions because @preview packages are not in the local cache; \
         asserted the fallback contract only (missing package reported, no pages): {}",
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

/// A complete real project that needs no package cache: an entry in a
/// subdirectory imports helpers, includes a chapter that reaches a parent
/// directory, uses a project-local font, a project image, CJK text and math,
/// and then exports a PDF and answers both jump directions.
#[test]
fn self_contained_project_compiles_without_any_packages() {
    let project = tempfile::tempdir().expect("project tempdir");
    let root = project.path();
    for dir in ["book", "chapters", "lib", "images", "fonts"] {
        std::fs::create_dir_all(root.join(dir)).expect("project dir");
    }

    let testdata = testdata_dir();
    std::fs::copy(
        testdata.join("nudt-paper/font/texgyretermes-math.otf"),
        root.join("fonts/texgyretermes-math.otf"),
    )
    .expect("copy local font");
    std::fs::copy(
        testdata.join("nudt-paper/images/sichuan-highway.jpg"),
        root.join("images/photo.jpg"),
    )
    .expect("copy image");

    std::fs::write(
        root.join("lib/helpers.typ"),
        "#let highlight(body) = text(fill: rgb(\"#1f4e79\"), body)\n\
         #let formula = $ integral_0^infinity e^(-x^2) dif x = sqrt(pi) / 2 $\n",
    )
    .expect("write helpers");
    std::fs::write(
        root.join("chapters/chapter.typ"),
        "#import \"../lib/helpers.typ\": highlight, formula\n\
         = 章节\n\
         #highlight[中文正文与 English text]\n\
         $ sum_(n=1)^infinity 1 / n^2 = pi^2 / 6 $\n\
         #formula\n\
         #figure(image(\"../images/photo.jpg\", width: 30%), caption: [本地图片])\n",
    )
    .expect("write chapter");
    std::fs::write(
        root.join("book/main.typ"),
        "#import \"../lib/helpers.typ\": highlight\n\
         #set page(width: 16cm, height: 24cm)\n\
         #set text(font: \"TeX Gyre Termes Math\", size: 11pt)\n\
         = 自包含项目\n\
         这是中文段落 with some English text.\n\
         #highlight[高亮文本]\n\
         #include \"../chapters/chapter.typ\"\n",
    )
    .expect("write entry");

    let mut font_dirs = EngineConfig::default().font_dirs;
    font_dirs.push(root.join("fonts"));
    let engine = Engine::new(EngineConfig {
        root_dir: Some(root.to_path_buf()),
        entry_path: Some(PathBuf::from("book/main.typ")),
        font_dirs,
        // No external package is involved; do not make the test depend on
        // whatever cache happens to exist on this machine.
        package_cache_dirs: Vec::new(),
        ..EngineConfig::default()
    })
    .expect("engine");
    assert!(
        engine
            .font_families()
            .iter()
            .any(|family| family.eq_ignore_ascii_case("TeX Gyre Termes Math")),
        "the project-local font must be discovered"
    );

    let entry_path = root.join("book/main.typ");
    let text = source_of(&entry_path);
    engine.submit(text.clone());
    let output = engine
        .compile_blocking(COMPILE_TIMEOUT)
        .unwrap_or_else(|error| panic!("self-contained project compile failed: {error:?}"));
    assert!(
        !output.pages.is_empty(),
        "the self-contained project must render pages"
    );
    // No package is available here, so every diagnostic must be absent:
    // the project may not depend on the cache at all.
    let errors: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|diag| diag.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
    for (index, page) in output.pages.iter().enumerate() {
        assert!(
            page.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel != &[255, 255, 255, 255]),
            "page {index} must contain rendered ink"
        );
    }

    // Source jumps: the entry heading maps to the page and the page position
    // maps back to the entry source (not to an included chapter).
    let marker = text.find("自包含项目").expect("entry heading");
    let point = output
        .jump_from_cursor(marker)
        .expect("entry heading maps to a page position");
    // `jump_from_cursor` reports the glyph's baseline-left corner. Click a
    // little inside the glyph instead of exactly on the frame boundary: a
    // group transform inverted for the hit test can move an exact boundary
    // point by a floating-point ulp on some platforms (macOS/arm64), which
    // would turn a real in-text click into an apparent miss.
    let click_x = point.x_px + 1.0;
    let click_y = point.y_px - 1.0;
    let range = output
        .jump_from_click(point.page, click_x, click_y)
        .unwrap_or_else(|| {
            panic!(
                "heading maps back to the entry source (point {:?}, click {click_x}, {click_y})",
                point
            )
        });
    assert!(
        range.start <= marker && marker <= range.end,
        "round trip returned {range:?} for the marker at {marker}"
    );

    let pdf = engine
        .export_pdf(PDF_TIMEOUT)
        .unwrap_or_else(|error| panic!("self-contained project PDF export failed: {error:?}"));
    assert!(pdf.starts_with(b"%PDF"), "exported bytes must be a PDF");
    assert!(
        pdf.len() > 1024,
        "the exported PDF must contain the rendered project"
    );
}
