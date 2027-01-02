//! Deterministic, GUI-free tests for the engine contract.
//!
//! All synchronization goes through `compile_blocking` and the `version`
//! field, never through sleeps, so the suite cannot be flaky.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tw_typst_engine::{
    CompileOutput, Engine, EngineConfig, EngineError, EngineEvent, Severity, SubmitOptions,
};

const TIMEOUT: Duration = Duration::from_secs(120);

/// A fresh engine with the default configuration (embedded + system fonts).
fn new_engine() -> Engine {
    Engine::new(EngineConfig::default()).expect("engine creation succeeds")
}

/// Submit a source and wait for its compiled output.
fn compile(source: &str) -> (Engine, std::sync::Arc<CompileOutput>) {
    let engine = new_engine();
    engine.submit(source.to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    (engine, output)
}

/// Receive events until one carries `predicate` output, returning all events
/// seen (including that one). Fails the test if nothing arrives within the
/// global timeout.
fn events_until(
    engine: &Engine,
    mut predicate: impl FnMut(&CompileOutput) -> bool,
) -> Vec<EngineEvent> {
    let events = engine.events();
    let mut seen = Vec::new();
    loop {
        match events.recv_timeout(TIMEOUT) {
            Ok(event) => {
                let reached = matches!(&event, EngineEvent::Compiled(output) if predicate(output));
                seen.push(event);
                if reached {
                    // Drain whatever is already queued (without waiting).
                    while let Ok(extra) = events.try_recv() {
                        seen.push(extra);
                    }
                    return seen;
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                panic!("expected compile event never arrived");
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                panic!("event channel disconnected before expected event");
            }
        }
    }
}

fn errors(output: &CompileOutput) -> Vec<&tw_typst_engine::Diagnostic> {
    output
        .diagnostics
        .iter()
        .filter(|diag| diag.severity == Severity::Error)
        .collect()
}

fn warnings(output: &CompileOutput) -> Vec<&tw_typst_engine::Diagnostic> {
    output
        .diagnostics
        .iter()
        .filter(|diag| diag.severity == Severity::Warning)
        .collect()
}

// 1. Hello world: one opaque page, no diagnostics, sane timing.
#[test]
fn hello_world_compiles_to_one_page() {
    let engine = new_engine();
    engine.submit("Hello, world!".to_owned());
    let started = Instant::now();
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    let wall_ms = started.elapsed().as_millis() as u64;

    // Versions only move forward; whether the submit woke the thread before
    // the blocking call is scheduler-dependent, so no exact version here.
    assert!(output.version >= 1);
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 1);

    let page = &output.pages[0];
    assert_eq!(
        page.rgba.len(),
        (page.width_px as usize) * (page.height_px as usize) * 4
    );
    let white = [255_u8, 255, 255, 255];
    assert!(
        page.rgba.as_chunks::<4>().0.iter().any(|px| px != &white),
        "page should contain non-white text pixels"
    );
    // A4 default page: ~595 x 842 pt.
    assert!((page.width_pt - 595.28).abs() < 1.0);
    assert!((page.height_pt - 841.89).abs() < 1.0);
    assert!(page.width_px >= 1190, "2x pixel-per-pt default");
    // `compile_ms` times the compile itself in whole milliseconds (zero is
    // legal: a comemo-cached recompile of a tiny document finishes in under
    // one), so it can never exceed the wall time of the call that produced
    // it. A unit mix-up, nanoseconds read as milliseconds, would.
    assert!(
        output.compile_ms <= wall_ms + 1,
        "compile_ms {} exceeds the {} ms the call took",
        output.compile_ms,
        wall_ms
    );
}

// 2. Unknown function: error diagnostic on the token's byte range.
#[test]
fn error_document_yields_error_diagnostic_on_token_range() {
    let (_engine, output) = compile("#fake-fn");

    let errors = errors(&output);
    assert!(!errors.is_empty(), "expected error diagnostics");

    let range = errors[0]
        .range
        .as_ref()
        .expect("error in main file carries a byte range");
    let source = "#fake-fn";
    assert_eq!(&source[range.clone()], "fake-fn");
    assert_eq!(
        errors[0].file, None,
        "main-file diagnostics have no file path"
    );
}

// 3. Deterministic warning: `show page` rules have no effect (typst 0.15
//    emits this warning unconditionally for that construct).
#[test]
fn warning_diagnostics_are_reported() {
    let (_engine, output) = compile("#show page: set text(red)\nHello");

    let warns = warnings(&output);
    assert!(!warns.is_empty(), "expected a warning diagnostic");
    assert!(
        warns.iter().all(|w| w.severity == Severity::Warning),
        "no error may be reported for this document"
    );
    assert!(
        warns.iter().any(|w| w.message.contains("show page")),
        "unexpected warning set: {:?}",
        warns.iter().map(|w| &w.message).collect::<Vec<_>>()
    );
    let with_range = warns.iter().find(|w| w.range.is_some());
    assert!(
        with_range.is_some(),
        "warning should resolve to a source range"
    );
}

// 4. Math mode.
#[test]
fn math_mode_compiles() {
    let (_engine, output) = compile("$alpha + beta$");

    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 1);
    assert!(!output.pages[0].rgba.is_empty());
}

// 5. CJK text with the default (system font directories) configuration.
#[test]
fn cjk_text_compiles_with_system_fonts() {
    let (_engine, output) = compile("你好，世界");

    assert!(
        errors(&output).is_empty(),
        "CJK compile failed: {:?}",
        output.diagnostics
    );
    assert_eq!(output.pages.len(), 1);
}

// 6. Rapid submits coalesce: the newest source always wins, and at most one
//    event per submit is emitted (no unbounded backlog).
#[test]
fn rapid_submits_coalesce_to_latest_source() {
    let engine = new_engine();

    let sources = [
        "#set page(width: 113pt, height: 20pt)\none",
        "#set page(width: 114pt, height: 20pt)\ntwo",
        "#set page(width: 115pt, height: 20pt)\nthree",
        "#set page(width: 116pt, height: 20pt)\nfour",
        // Unique final width: 117 pt -> 234 px at the default 2 px/pt.
        "#set page(width: 117pt, height: 20pt)\nfive",
    ];
    for source in &sources {
        engine.submit((*source).to_owned());
    }

    // Wait for the compile of the LAST source, observing every event that
    // comes out in between. No sleeps: the event stream is the sync point.
    let seen = events_until(&engine, |output| {
        output.pages.last().is_some_and(|page| page.width_px == 234)
    });

    assert!(
        seen.len() <= 5,
        "events must not pile up beyond one per submit: {}",
        seen.len()
    );
    // Once the newest source (117 pt width) has been compiled, no later
    // compile may go back to an older source: pending submits are merged
    // into a single slot that only ever holds the latest source.
    let first_final = seen
        .iter()
        .position(|event| match event {
            EngineEvent::Compiled(output) => {
                output.pages.last().is_some_and(|page| page.width_px == 234)
            }
        })
        .expect("the compile of the last source must appear in the event stream");
    assert!(
        seen[first_final..].iter().all(|event| match event {
            EngineEvent::Compiled(output) => {
                output.pages.last().is_some_and(|page| page.width_px == 234)
            }
        }),
        "an outdated source was compiled after the latest one"
    );

    // The same output is what a blocking call observes afterwards.
    let final_output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    let last_page = final_output.pages.last().expect("one page");
    assert_eq!(last_page.width_px, 234);
    assert!(
        errors(&final_output).is_empty(),
        "{:?}",
        final_output.diagnostics
    );
}

// 7. A zero deadline returns Timeout because the reply cannot be present
//    when the zero-deadline receive checks the channel. To make that
//    guarantee hold even under heavy machine load, a compile that takes
//    hundreds of milliseconds is queued first: the reply for the zero call
//    only materializes after that compile finishes, while the gap between
//    the command send and the deadline check is nanoseconds.
#[test]
fn compile_blocking_times_out_on_zero_deadline() {
    let engine = new_engine();
    engine.submit(
        (0..200)
            .map(|i| format!("= Section {i}\n#lorem(40)\n"))
            .collect::<String>(),
    );
    let error = engine
        .compile_blocking(Duration::ZERO)
        .expect_err("zero deadline must time out");
    assert_eq!(error, EngineError::Timeout);
    // The engine keeps compiling the queued heavy document in the
    // background (the dropped reply receiver is ignored by the actor). After
    // the timeout the engine must accept new work and produce a usable
    // output for it.
    engine.submit("Recovered after timeout".to_owned());
    let recovered = engine.compile_blocking(TIMEOUT).expect("recovers");
    assert!(errors(&recovered).is_empty(), "{:?}", recovered.diagnostics);
    assert_eq!(recovered.pages.len(), 1);
    let pdf = engine.export_pdf(TIMEOUT).expect("export recovers");
    assert!(pdf.starts_with(b"%PDF"));
}

// 8. Bidirectional jumps on a body-text document.
#[test]
fn jumps_map_clicks_and_cursors() {
    let source = "Hello, world! This is the tw-typst-engine preview.";
    let (_engine, output) = compile(source);
    assert_eq!(output.pages.len(), 1);

    let page = &output.pages[0];

    // Cursor inside the word "world" lands somewhere on the page.
    let cursor = source.find("world").expect("word present");
    let point = output
        .jump_from_cursor(cursor)
        .expect("text cursor maps to a page position");
    assert_eq!(point.page, 0);
    assert!(point.x_px >= 0.0 && point.x_px <= f64::from(page.width_px));
    assert!(point.y_px >= 0.0 && point.y_px <= f64::from(page.height_px));

    // Out-of-bounds cursor: None or a sane position, never a panic.
    let _ = output.jump_from_cursor(0);
    let _ = output.jump_from_cursor(source.len() + 1000);
    assert!(output.jump_from_cursor(source.len() + 1000).is_none());

    // Click in the text area near the top-left where "Hello, world!" sits.
    // A click on margin space is legitimately None; both outcomes are fine.
    if let Some(range) = output.jump_from_click(0, point.x_px, point.y_px) {
        assert!(
            range.start <= source.len() && range.end <= source.len(),
            "jump range {range:?} out of bounds"
        );
    }

    // Click far outside any page content and on an invalid page index.
    assert_eq!(output.jump_from_click(0, 1.0e6, 1.0e6), None);
    assert_eq!(output.jump_from_click(usize::MAX, 0.0, 0.0), None);
}

// 9. PDF export produces a PDF byte stream.
#[test]
fn export_pdf_returns_pdf_bytes() {
    let engine = new_engine();
    engine.submit("Hello, PDF!".to_owned());
    let bytes = engine.export_pdf(TIMEOUT).expect("pdf export succeeds");
    assert!(
        bytes.starts_with(b"%PDF"),
        "not a PDF: {:?}",
        &bytes[..8.min(bytes.len())]
    );
    assert!(bytes.len() > 100);
}

// 10. Multi-page document: two pages with correct second-page geometry.
#[test]
fn multipage_document_renders_two_pages() {
    let (_engine, output) = compile("= A\n#pagebreak()\n= B");

    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 2);

    let second = &output.pages[1];
    assert!((second.width_pt - 595.28).abs() < 1.0, "A4 width");
    assert!((second.height_pt - 841.89).abs() < 1.0, "A4 height");
    assert!(!second.rgba.is_empty());
}

// Versions strictly increase per compile (submit-triggered and
// blocking-triggered compiles alike); last_output tracks the newest.
#[test]
fn versions_increase_and_last_output_tracks_latest() {
    let engine = new_engine();
    assert!(engine.last_output().is_none());

    engine.submit("first".to_owned());
    let first = engine.compile_blocking(TIMEOUT).expect("first compile");
    assert!(first.version >= 1);

    engine.submit("second".to_owned());
    let second = engine.compile_blocking(TIMEOUT).expect("second compile");
    assert!(
        second.version > first.version,
        "every compile must bump the version (submit may also trigger one)"
    );

    let last = engine.last_output().expect("last output present");
    assert_eq!(last.version, second.version);
}

// Compile failures still produce an output (empty pages + diagnostics).
#[test]
fn failed_compile_publishes_diagnostics_without_pages() {
    let engine = new_engine();
    engine.submit("#fake-fn".to_owned());
    let output = engine
        .compile_blocking(TIMEOUT)
        .expect("output is published");
    assert!(output.pages.is_empty());
    assert!(!errors(&output).is_empty());
    assert!(engine.last_output().is_some());
}

// export_pdf on a failing document reports NoOutput instead of panicking.
#[test]
fn export_pdf_without_document_reports_no_output() {
    let engine = new_engine();
    engine.submit("#fake-fn".to_owned());
    let error = engine
        .export_pdf(TIMEOUT)
        .expect_err("no document to export");
    assert_eq!(error, EngineError::NoOutput);
}

// root_dir = None: every external file request is reported not found.
#[test]
fn missing_root_dir_reports_file_not_found() {
    let (_engine, output) = compile("#read(\"data.txt\")");
    let errors = errors(&output);
    assert!(!errors.is_empty(), "expected file-not-found error");
}

// root_dir = Some: relative resources resolve from disk.
#[test]
fn root_dir_resolves_external_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("data.txt"), "resolved from disk").expect("write data file");

    let config = EngineConfig {
        root_dir: Some(temp.path().to_path_buf()),
        ..EngineConfig::default()
    };
    let engine = Engine::new(config).expect("engine");
    engine.submit("#read(\"data.txt\")".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 1);
}

// Changing the document root updates resolution without rebuilding the engine.
#[test]
fn set_root_dir_updates_external_file_resolution() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("data.txt"), "updated root").expect("write data file");

    let engine = new_engine();
    engine.submit("#read(\"data.txt\")".to_owned());
    let missing = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(!errors(&missing).is_empty());

    engine.set_root_dir(Some(temp.path().to_path_buf()));
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 1);
}

// A font directory containing an unparseable file is skipped, not fatal.
#[test]
fn broken_font_file_is_skipped() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fonts_dir = temp.path().join("fonts");
    std::fs::create_dir_all(&fonts_dir).expect("fonts dir");
    std::fs::write(fonts_dir.join("garbage.ttf"), b"definitely not a font")
        .expect("write garbage font");
    std::fs::write(fonts_dir.join("also-broken.TTC"), b"\x00\x01\x02").expect("write garbage ttc");

    let config = EngineConfig {
        font_dirs: vec![fonts_dir],
        ..EngineConfig::default()
    };
    let engine = Engine::new(config).expect("engine creation ignores broken fonts");
    assert_eq!(
        engine.skipped_font_files(),
        2,
        "both garbage files are counted"
    );
    engine.submit("Hello".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert_eq!(output.pages.len(), 1);
}

// Channel-closed path: after the engine drops, the event channel disconnects
// (once the engine thread observed the closed command channel).
#[test]
fn channel_closed_after_engine_drop() {
    let engine = new_engine();
    engine.submit("Hello".to_owned());
    let _ = engine.compile_blocking(TIMEOUT).expect("compile");
    let events = engine.events();
    drop(engine);
    loop {
        match events.recv_timeout(Duration::from_secs(30)) {
            Ok(_) => continue,
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                panic!("engine thread did not exit after Engine drop");
            }
        }
    }
}

// EngineError Display messages for every variant.
#[test]
fn engine_error_display_messages() {
    let cases = [
        (EngineError::InvalidConfig("bad".to_owned()), "bad"),
        (EngineError::Timeout, "timed out"),
        (EngineError::ChannelClosed, "no longer running"),
        (
            EngineError::ThreadSpawn("no threads".to_owned()),
            "no threads",
        ),
        (EngineError::NoOutput, "no compiled document"),
        (EngineError::Pdf("boom".to_owned()), "boom"),
    ];
    for (error, needle) in &cases {
        let text = error.to_string();
        assert!(
            text.contains(needle),
            "display of {error:?} should mention {needle:?}: {text}"
        );
    }
}

// `datetime.today()` routes through World::today, both with and without an
// explicit offset.
#[test]
fn today_datetime_is_available() {
    let (_engine, output) = compile(
        "#datetime.today().display() \\\n #datetime.today(offset: duration(hours: 3)).display()",
    );
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 1);
}

// The entry identifier is unique, so a document next to a real main.typ
// reads the real file when it asks for "main.typ" by name.
#[test]
fn main_source_is_readable_from_document() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("main.typ"), "DISK-MAIN").expect("write real main.typ");
    let engine = Engine::new(EngineConfig {
        root_dir: Some(temp.path().to_path_buf()),
        ..EngineConfig::default()
    })
    .expect("engine");
    engine.submit("#assert.eq(str(read(\"main.typ\")), \"DISK-MAIN\")".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 1);
}

// An entry named book.typ that imports main.typ must see the real main.typ,
// not the entry source itself.
#[test]
fn book_entry_imports_the_real_main_typ() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        temp.path().join("main.typ"),
        "#let from-disk = \"REAL-MAIN\"\n",
    )
    .expect("write real main.typ");

    let entry = "#import \"main.typ\": from-disk\n#assert.eq(from-disk, \"REAL-MAIN\")\n";
    std::fs::write(temp.path().join("book.typ"), entry).expect("write book.typ");

    let engine = Engine::new(EngineConfig {
        root_dir: Some(temp.path().to_path_buf()),
        entry_path: Some(PathBuf::from("book.typ")),
        ..EngineConfig::default()
    })
    .expect("engine");
    engine.submit(entry.to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(
        errors(&output).is_empty(),
        "book.typ must import the real main.typ: {:?}",
        output.diagnostics
    );
    assert_eq!(output.pages.len(), 1);
}

// An entry in a subdirectory resolves imports relative to its own location,
// including paths that climb to the project root through `..`.
#[test]
fn subdirectory_entry_resolves_parent_imports() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(temp.path().join("chapters")).expect("chapters dir");
    std::fs::create_dir_all(temp.path().join("lib")).expect("lib dir");
    std::fs::write(
        temp.path().join("lib").join("shared.typ"),
        "#let banner = [= Shared Banner]\n",
    )
    .expect("write shared");

    let entry = "#import \"../lib/shared.typ\": banner\n#banner\n正文\n";
    std::fs::write(temp.path().join("chapters").join("intro.typ"), entry).expect("write entry");

    let engine = Engine::new(EngineConfig {
        root_dir: Some(temp.path().to_path_buf()),
        entry_path: Some(PathBuf::from("chapters/../chapters/intro.typ")),
        ..EngineConfig::default()
    })
    .expect("engine");
    engine.submit(entry.to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(
        errors(&output).is_empty(),
        "parent imports must resolve from the entry directory: {:?}",
        output.diagnostics
    );
    assert_eq!(output.pages.len(), 1);
}

// `submit_with_options` replaces root and entry together with the source, so
// switching between two projects can never pair one source with the other
// project's root or entry location.
#[test]
fn submit_with_options_switches_root_and_entry_atomically() {
    let first = tempfile::tempdir().expect("first root");
    let second = tempfile::tempdir().expect("second root");
    for (root, marker) in [(&first, "ROOT-ONE"), (&second, "ROOT-TWO")] {
        std::fs::create_dir_all(root.path().join("book")).expect("book dir");
        std::fs::write(root.path().join("shared.txt"), marker).expect("write shared");
    }

    let engine = new_engine();
    for (root, marker) in [(&first, "ROOT-ONE"), (&second, "ROOT-TWO")] {
        let source =
            format!("#assert.eq(str(read(\"../shared.txt\")), \"{marker}\")\n= {marker}\n");
        let submission = engine
            .submit_with_options(
                source,
                SubmitOptions {
                    buffers: Vec::new(),
                    root_dir: Some(root.path().to_path_buf()),
                    entry_path: Some(PathBuf::from("book/main.typ")),
                },
            )
            .expect("valid options");
        assert!(submission > 0);
        let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
        assert!(
            errors(&output).is_empty(),
            "{marker} must resolve its own shared file: {:?}",
            output.diagnostics
        );
        assert_eq!(output.submission, submission);
    }
}

#[test]
fn submit_with_options_rejects_an_entry_outside_the_root() {
    let engine = new_engine();
    let error = engine
        .submit_with_options(
            "Hello".to_owned(),
            SubmitOptions {
                buffers: Vec::new(),
                root_dir: None,
                entry_path: Some(PathBuf::from("../main.typ")),
            },
        )
        .expect_err("an escaping entry path is invalid");
    assert!(matches!(error, EngineError::InvalidConfig(_)), "{error:?}");
    // The rejected call must not have queued a submission.
    assert!(
        engine.last_output().is_none(),
        "a rejected submit with options must not compile anything"
    );
}

// `submit_with_root` carries the root in the same command as the source, so
// the pair is compiled together; a source submitted against the other root
// reports the mismatch instead of silently reading a stale root.
#[test]
fn submit_with_root_applies_the_root_with_its_source() {
    let first = tempfile::tempdir().expect("first root");
    let second = tempfile::tempdir().expect("second root");
    std::fs::write(first.path().join("data.txt"), "A").expect("write A");
    std::fs::write(second.path().join("data.txt"), "B").expect("write B");

    let source_a = "#assert.eq(str(read(\"data.txt\")), \"A\")\n= A\n";
    let source_b = "#assert.eq(str(read(\"data.txt\")), \"B\")\n= B\n";
    let engine = new_engine();

    let first_submission = engine.submit_with_root(
        source_a.to_owned(),
        Vec::new(),
        Some(first.path().to_path_buf()),
    );
    let first_output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(
        errors(&first_output).is_empty(),
        "{:?}",
        first_output.diagnostics
    );
    assert_eq!(first_output.submission, first_submission);

    let second_submission = engine.submit_with_root(
        source_b.to_owned(),
        Vec::new(),
        Some(second.path().to_path_buf()),
    );
    let second_output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(
        errors(&second_output).is_empty(),
        "{:?}",
        second_output.diagnostics
    );
    assert_eq!(second_output.submission, second_submission);
    assert!(second_submission > first_submission);

    // The atomic pair is not interchangeable: source A under root B fails.
    engine.submit_with_root(
        source_a.to_owned(),
        Vec::new(),
        Some(second.path().to_path_buf()),
    );
    let mismatch = engine.compile_blocking(TIMEOUT).expect("compile completes");
    assert!(
        !errors(&mismatch).is_empty(),
        "the source and root must be applied as one unit"
    );
}

// Root isolation is lexical: Typst paths that climb out of the configured
// root are rejected before any disk access.
#[test]
fn lexical_paths_cannot_escape_the_root() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    std::fs::create_dir_all(&root).expect("project dir");
    std::fs::write(temp.path().join("secret.txt"), "outside the root").expect("secret");

    let engine = Engine::new(EngineConfig {
        root_dir: Some(root),
        ..EngineConfig::default()
    })
    .expect("engine");
    engine.submit("#read(\"../secret.txt\")".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile finishes");
    assert!(
        !errors(&output).is_empty(),
        "a parent path must not resolve outside root_dir"
    );
}

// Buffer keys accept Windows separators and dot segments, normalizing to the
// same virtual path an import uses.
#[test]
fn buffer_keys_normalize_windows_separators_and_dot_segments() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(temp.path().join("chapter")).expect("chapter dir");
    std::fs::write(temp.path().join("chapter").join("b.typ"), "= Disk\n").expect("write disk");

    let engine = Engine::new(EngineConfig {
        root_dir: Some(temp.path().to_path_buf()),
        ..EngineConfig::default()
    })
    .expect("engine");
    let entry = "#set page(width: 200pt, height: 400pt, margin: 8pt)\n#include \"chapter/b.typ\"\n";
    let edited = "= Buffer\n\n#pagebreak()\nSecond page\n".to_owned();
    engine.submit_with_buffers(
        entry.to_owned(),
        vec![("chapter\\sub\\..\\b.typ".to_owned(), edited)],
    );
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(
        output.pages.len(),
        2,
        "the backslash/dot key must override chapter/b.typ"
    );
}

// Diagnostics originating in an included file carry that file's path.
#[test]
fn errors_in_included_files_carry_file_path() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("chapter.typ"), "#fake-fn").expect("write chapter");

    let config = EngineConfig {
        root_dir: Some(temp.path().to_path_buf()),
        ..EngineConfig::default()
    };
    let engine = Engine::new(config).expect("engine");
    engine.submit("#include \"chapter.typ\"".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile finishes");

    let chapter_error = output
        .diagnostics
        .iter()
        .find(|diag| diag.severity == Severity::Error)
        .expect("included file error is reported");
    assert_eq!(
        chapter_error.file.as_deref(),
        Some(temp.path().join("chapter.typ")).as_deref(),
        "non-main diagnostics carry the originating file path"
    );
}

// Clicking a URL link yields no main-file jump, while the same position
// still resolves from the cursor side.
#[test]
fn url_link_click_yields_no_file_jump() {
    let source = "Before #link(\"https://example.com\")[link text] after.";
    let (_engine, output) = compile(source);

    let cursor = source.find("link text").expect("link text present");
    let point = output
        .jump_from_cursor(cursor)
        .expect("link text is on the page");
    // The click lands on a URL link: no main-file byte range is returned.
    assert!(output.jump_from_click(0, point.x_px, point.y_px).is_none());
}

// Font scanning: non-font files and subdirectories are ignored, missing
// directories are skipped, garbage fonts are counted.
#[test]
fn font_scan_ignores_non_font_files_dirs_and_missing_dirs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let fonts_dir = temp.path().join("fonts");
    let nested = fonts_dir.join("nested");
    std::fs::create_dir_all(&nested).expect("nested dir");
    std::fs::write(fonts_dir.join("garbage.ttf"), b"not a font").expect("garbage");
    std::fs::write(fonts_dir.join("notes.txt"), b"not a font file").expect("notes");
    std::fs::write(nested.join("inner.otf"), b"also not a font").expect("inner");

    let config = EngineConfig {
        // The first directory does not exist at all.
        font_dirs: vec![temp.path().join("does-not-exist"), fonts_dir],
        ..EngineConfig::default()
    };
    let engine = Engine::new(config).expect("engine");
    assert!(
        engine.skipped_font_files() >= 2,
        "both garbage font files must be counted, got {}",
        engine.skipped_font_files()
    );
    engine.submit("Hello".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert_eq!(output.pages.len(), 1);
}

// Convenience re-imports used by doc comments and downstream crates compile.
#[test]
fn public_types_are_nameable() {
    let _: PathBuf = PathBuf::from("/tmp");
    let config = EngineConfig::default();
    assert_eq!(config.pixel_per_pt, 2.0);
    // Whatever the platform, its default directories are absolute paths,
    // ready for the filesystem. The per-platform lists themselves are pinned
    // by the `config` unit tests against a fake environment; Linux and
    // Windows lists are not empty either.
    assert!(
        config.font_dirs.iter().all(|dir| dir.is_absolute()),
        "font paths must be expanded before filesystem access: {:?}",
        config.font_dirs
    );
    #[cfg(target_os = "macos")]
    {
        assert_eq!(
            &config.font_dirs[..3],
            &[
                PathBuf::from("/System/Library/Fonts"),
                PathBuf::from("/System/Library/Fonts/Supplemental"),
                PathBuf::from("/Library/Fonts"),
            ]
        );
        let expected_user_dir =
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Fonts"));
        assert_eq!(config.font_dirs.get(3), expected_user_dir.as_ref());
    }
    assert_eq!(config.root_dir, None);
    assert_eq!(config.entry_path, None);
}

// Multi-file documents: imports of files next to the main document resolve
// against the configured disk root, the way a saved document's sibling files
// must for the preview to compile them.
#[test]
fn import_resolves_files_next_to_the_main_document() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("util.typ"), "#let banner = [= 来自 util]\n").unwrap();

    let engine = Engine::new(EngineConfig {
        root_dir: Some(dir.path().to_path_buf()),
        ..EngineConfig::default()
    })
    .expect("engine creation succeeds");
    engine.submit("#import \"util.typ\": banner\n= 正文\n\n#banner\n".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    let failures: Vec<_> = errors(&output)
        .into_iter()
        .map(|diag| diag.message.clone())
        .collect();
    assert!(
        failures.is_empty(),
        "unexpected compile errors: {failures:?}"
    );
    assert_eq!(output.pages.len(), 1, "the imported content renders");
}

// The same document compiled without a disk root reports the missing import
// instead of silently rendering a partial page.
#[test]
fn import_without_a_root_reports_the_missing_file() {
    let engine = new_engine();
    engine.submit("#import \"util.typ\": banner\n= 正文\n".to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    let failures = errors(&output);
    assert!(
        failures
            .iter()
            .any(|diag| diag.message.contains("util.typ")),
        "the missing import must be reported: {:?}",
        failures
            .iter()
            .map(|diag| &diag.message)
            .collect::<Vec<_>>()
    );
}

// Switching the root on a live engine re-targets sibling resolution, which
// is what moving between documents of different directories does.
#[test]
fn set_root_dir_redirects_sibling_imports() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("util.typ"), "#let banner = [= 来自 util]\n").unwrap();

    let engine = new_engine();
    engine.submit("#import \"util.typ\": banner\n= 正文\n".to_owned());
    let missing = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(!errors(&missing).is_empty(), "no root, no import");

    engine.set_root_dir(Some(dir.path().to_path_buf()));
    let resolved = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(
        errors(&resolved).is_empty(),
        "unexpected compile errors after the root moved: {:?}",
        errors(&resolved)
            .iter()
            .map(|diag| &diag.message)
            .collect::<Vec<_>>()
    );
    assert_eq!(resolved.pages.len(), 1, "the imported content renders");
}

// A pinned-entry compile: the entry imports a sibling whose editor buffer
// differs from disk. The buffer must win, and clearing the buffers (a plain
// submit) must fall back to the disk content again.
#[test]
fn buffers_override_imported_files_until_cleared() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("util.typ"), "= 磁盘版本\n正文\n").unwrap();

    let engine = Engine::new(EngineConfig {
        root_dir: Some(dir.path().to_path_buf()),
        ..EngineConfig::default()
    })
    .expect("engine creation succeeds");

    let entry = "#set page(width: 200pt, height: 400pt, margin: 8pt)\n#include \"util.typ\"\n";
    // The buffer turns the included file into two pages; the disk copy stays
    // at one, so the page count tells which content the compile saw.
    let edited = "= 缓冲版本\n\n#pagebreak()\n第二页\n".to_owned();
    engine.submit_with_buffers(
        entry.to_owned(),
        vec![("util.typ".to_owned(), edited.clone())],
    );
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(
        errors(&output).is_empty(),
        "unexpected compile errors: {:?}",
        errors(&output)
            .iter()
            .map(|diag| &diag.message)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        output.pages.len(),
        2,
        "the edited buffer, not the disk file, must be compiled"
    );

    // A plain submit carries no buffers: the disk content compiles again.
    engine.submit(entry.to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(
        errors(&output).is_empty(),
        "unexpected compile errors: {:?}",
        errors(&output)
            .iter()
            .map(|diag| &diag.message)
            .collect::<Vec<_>>()
    );
    assert_eq!(output.pages.len(), 1, "the disk content is back");
}

// Compiling a file that is not the previously submitted one as the entry
// works, and the jump data of the output resolves against that entry text:
// the cursor byte round-trips through the page position back to the same
// source line.
#[test]
fn pinned_entry_jump_data_matches_the_entry_source() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("util.typ"), "= 附页\n附页内容\n").unwrap();

    let engine = Engine::new(EngineConfig {
        root_dir: Some(dir.path().to_path_buf()),
        ..EngineConfig::default()
    })
    .expect("engine creation succeeds");

    // Some other document compiles first, like an active tab would.
    engine.submit("= 别的文档\n".to_owned());
    engine.compile_blocking(TIMEOUT).expect("compile succeeds");

    let entry = "#set page(width: 200pt, height: 400pt, margin: 8pt)\n= 入口标题\n入口正文\n\n#pagebreak()\n#include \"util.typ\"\n";
    engine.submit(entry.to_owned());
    let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.pages.len(), 2, "the entry plus the included page");

    let marker = entry.find("入口标题").expect("marker in the entry text");
    let point = output
        .jump_from_cursor(marker)
        .expect("the entry cursor maps onto a page");
    let range = output
        .jump_from_click(point.page, point.x_px, point.y_px)
        .expect("the rendered position maps back into the entry source");

    assert!(
        range.start <= marker && marker <= range.end,
        "the click must land back on the entry's marker node, got {range:?}"
    );
}

// A second export with no pending changes reuses the latest output: the
// version must not advance and no Compiled event may be published.
#[test]
fn export_pdf_reuses_the_latest_output_without_compiling() {
    let engine = new_engine();
    let events = engine.events();

    let first_pdf = engine.export_pdf(TIMEOUT).expect("first export compiles");
    assert!(first_pdf.starts_with(b"%PDF"));
    let first = engine.last_output().expect("first output");
    while events.try_recv().is_ok() {
        // Drain the event published by the first export (and any queued
        // submit event) so the next check only sees new work.
    }

    let second_pdf = engine.export_pdf(TIMEOUT).expect("second export reuses");
    assert!(second_pdf.starts_with(b"%PDF"));
    let second = engine.last_output().expect("second output");
    assert_eq!(
        first.version, second.version,
        "an export with nothing pending must not recompile or re-render"
    );
    assert!(
        events.try_recv().is_err(),
        "an export with nothing pending must not publish an event"
    );

    // A blocking compile still guarantees a fresh compile (and its event),
    // after which export again reuses the new output without moving it.
    let compiled = engine
        .compile_blocking(TIMEOUT)
        .expect("blocking compile succeeds");
    assert!(
        compiled.version > second.version,
        "compile_blocking always compiles fresh"
    );
    while events.try_recv().is_ok() {}
    let version = compiled.version;
    engine
        .export_pdf(TIMEOUT)
        .expect("export after blocking compile");
    assert_eq!(
        engine.last_output().expect("output").version,
        version,
        "export after a fresh compile must not compile again"
    );
    assert!(
        events.try_recv().is_err(),
        "export after a fresh compile must not publish another event"
    );
}

// A pending source is compiled (and published) before export, and the PDF
// reflects that newest content rather than an older document.
#[test]
fn export_pdf_compiles_pending_source_and_exports_the_newest_document() {
    let engine = new_engine();
    let events = engine.events();
    engine.submit_with_root(
        "#set page(width: 120pt, height: 40pt)\nFIRST".to_owned(),
        Vec::new(),
        None,
    );
    let first_pdf = engine.export_pdf(TIMEOUT).expect("first export");
    let first = engine.last_output().expect("first output");
    assert_eq!(first.pages[0].width_px, 240);
    while events.try_recv().is_ok() {}

    engine.submit("#set page(width: 210pt, height: 40pt)\nSECOND".to_owned());
    let second_pdf = engine.export_pdf(TIMEOUT).expect("second export");
    let second = engine.last_output().expect("second output");
    assert!(
        second.version > first.version,
        "a pending submit must be compiled before export"
    );
    assert_eq!(
        second.pages[0].width_px, 420,
        "the newest source's page geometry must be exported"
    );
    assert_ne!(
        first_pdf, second_pdf,
        "the exported PDF must reflect the newest content"
    );
    let mut saw_new_version = false;
    while let Ok(event) = events.try_recv() {
        let EngineEvent::Compiled(output) = event;
        if output.version == second.version {
            saw_new_version = true;
        }
    }
    assert!(
        saw_new_version,
        "compiling for export must publish the new version"
    );
}

// A root change is pending state too: the next export must compile against
// the new root, while a following export with nothing new does not.
#[test]
fn export_pdf_compiles_after_a_root_change() {
    let first_root = tempfile::tempdir().expect("first root");
    let second_root = tempfile::tempdir().expect("second root");
    std::fs::write(first_root.path().join("data.txt"), "A").expect("write A");
    std::fs::write(second_root.path().join("data.txt"), "B").expect("write B");

    let source = "#let data = str(read(\"data.txt\"))\n#set page(width: if data == \"B\" { 300pt } else { 100pt }, height: 50pt)\n#data";
    let engine = new_engine();
    let events = engine.events();
    engine.submit_with_root(
        source.to_owned(),
        Vec::new(),
        Some(first_root.path().to_path_buf()),
    );
    engine.export_pdf(TIMEOUT).expect("export under first root");
    let first = engine.last_output().expect("first output");
    assert_eq!(first.pages[0].width_px, 200);
    while events.try_recv().is_ok() {}

    engine.set_root_dir(Some(second_root.path().to_path_buf()));
    engine
        .export_pdf(TIMEOUT)
        .expect("export under second root");
    let second = engine.last_output().expect("second output");
    assert!(
        second.version > first.version,
        "a root change must be compiled before export"
    );
    assert!(errors(&second).is_empty(), "{:?}", second.diagnostics);
    assert_eq!(
        second.pages[0].width_px, 600,
        "the export must use the new root's file contents"
    );
    assert!(
        matches!(events.try_recv(), Ok(EngineEvent::Compiled(_))),
        "the compile forced by the root change publishes its new version"
    );
    while events.try_recv().is_ok() {}

    let version = second.version;
    engine.export_pdf(TIMEOUT).expect("third export reuses");
    assert_eq!(engine.last_output().expect("output").version, version);
    assert!(
        events.try_recv().is_err(),
        "nothing changed after the root compile: no new event"
    );
}

// Buffer replacements are part of the pending state exported by export_pdf.
#[test]
fn export_pdf_compiles_buffer_changes() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("b.typ"), "= Disk\n").expect("write disk");

    let engine = Engine::new(EngineConfig {
        root_dir: Some(temp.path().to_path_buf()),
        ..EngineConfig::default()
    })
    .expect("engine");
    let entry = "#set page(width: 200pt, height: 400pt, margin: 8pt)\n#include \"b.typ\"\n";
    let edited = "= Buffer\n\n#pagebreak()\nSecond page\n".to_owned();
    engine.submit_with_buffers(entry.to_owned(), vec![("b.typ".to_owned(), edited)]);
    engine.export_pdf(TIMEOUT).expect("export with buffer");
    let buffered = engine.last_output().expect("buffered output");
    assert!(errors(&buffered).is_empty(), "{:?}", buffered.diagnostics);
    assert_eq!(
        buffered.pages.len(),
        2,
        "the export must compile the buffered file, not the disk copy"
    );

    engine.submit(entry.to_owned());
    engine
        .export_pdf(TIMEOUT)
        .expect("export after clearing buffers");
    let disk = engine.last_output().expect("disk output");
    assert!(errors(&disk).is_empty(), "{:?}", disk.diagnostics);
    assert_eq!(
        disk.pages.len(),
        1,
        "clearing the buffers restores the disk copy"
    );
    assert!(disk.version > buffered.version);
}

// Page fills with alpha arrive as straight RGBA8: a translucent red page
// corner is (255, 0, 0, 128), not tiny-skia's premultiplied (128, 0, 0, 128).
#[test]
fn translucent_page_fill_is_exported_as_straight_rgba() {
    let (_engine, output) =
        compile("#set page(width: 100pt, height: 60pt, fill: rgb(255, 0, 0, 128), margin: 0pt)\n");
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    let page = &output.pages[0];
    assert_eq!(
        &page.rgba[..4],
        &[255, 0, 0, 128],
        "a half-transparent red fill must be stored as straight RGBA"
    );

    let (_engine, output) =
        compile("#set page(width: 100pt, height: 60pt, fill: rgb(255, 0, 0, 0), margin: 0pt)\n");
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
    assert_eq!(
        &output.pages[0].rgba[..4],
        &[0, 0, 0, 0],
        "a fully transparent fill must clear colour channels"
    );
}

// pixel_per_pt is the single scale factor for page bitmaps.
#[test]
fn pixel_per_pt_scales_page_bitmaps() {
    for (scale, width_px, height_px) in [(0.5_f32, 50_u32, 25_u32), (1.0, 100, 50), (2.0, 200, 100)]
    {
        let engine = Engine::new(EngineConfig {
            pixel_per_pt: scale,
            ..EngineConfig::default()
        })
        .expect("engine");
        engine.submit("#set page(width: 100pt, height: 50pt)\nHello".to_owned());
        let output = engine.compile_blocking(TIMEOUT).expect("compile succeeds");
        assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);
        let page = &output.pages[0];
        assert_eq!(page.width_px, width_px, "width at {scale} px/pt");
        assert_eq!(page.height_px, height_px, "height at {scale} px/pt");
        assert_eq!(
            page.rgba.len(),
            width_px as usize * height_px as usize * 4,
            "buffer size at {scale} px/pt"
        );
    }
}

// Concurrent submits must keep their submission numbers in enqueue order so
// the newest number always owns the newest source. Each output's page width
// encodes the marker of the source that produced it.
#[test]
fn concurrent_submits_keep_numbers_and_sources_together() {
    use std::collections::HashMap;
    use std::sync::{Arc, Barrier, Mutex};

    const THREADS: usize = 8;
    let engine = Arc::new(new_engine());
    let events = engine.events();
    let barrier = Arc::new(Barrier::new(THREADS));
    let markers = Arc::new(Mutex::new(HashMap::new()));

    let handles: Vec<_> = (1..=THREADS)
        .map(|marker| {
            let engine = Arc::clone(&engine);
            let barrier = Arc::clone(&barrier);
            let markers = Arc::clone(&markers);
            std::thread::spawn(move || {
                barrier.wait();
                let source = format!(
                    "#set page(width: {}pt, height: 20pt)\n{marker}",
                    100 + marker
                );
                let submission = engine.submit(source);
                markers.lock().expect("markers").insert(submission, marker);
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("submit thread");
    }

    let output = engine
        .compile_blocking(TIMEOUT)
        .expect("final compile succeeds");
    let markers = markers.lock().expect("markers");
    assert_eq!(markers.len(), THREADS, "every submit got a distinct number");
    assert_eq!(
        output.submission, THREADS as u64,
        "the final compile must use the highest submission token"
    );
    let marker = markers.get(&output.submission).expect("token has a marker");
    assert_eq!(output.pages[0].width_px, (*marker + 100) as u32 * 2);
    assert!(errors(&output).is_empty(), "{:?}", output.diagnostics);

    // Also check every still-queued event: no output may pair a submission
    // number with a source that belongs to another submission.
    while let Ok(EngineEvent::Compiled(event_output)) = events.try_recv() {
        let marker = markers
            .get(&event_output.submission)
            .expect("event token has a marker");
        assert_eq!(
            event_output.pages[0].width_px,
            (*marker + 100) as u32 * 2,
            "event {} mixed a submission with another source",
            event_output.submission
        );
    }
}
