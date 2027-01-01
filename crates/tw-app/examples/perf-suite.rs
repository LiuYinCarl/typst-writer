//! The project's performance test suite.
//!
//! Runs a fixed set of workload scenarios in a release build, reports
//! median/p95/min/max timings per scenario, checks generous absolute budgets
//! so order-of-magnitude regressions fail the run, and can write or compare a
//! JSON baseline for tracking a machine's own numbers over time.
//!
//! Run via `make bench` / `scripts/bench.sh` or directly:
//! `cargo run --release -p tw-app --example perf-suite -- [options]`.
//!
//! Scenarios:
//! - `edit.*`: the pure main-thread components of one keystroke (rope
//!   materialization, document statistics, dirty hash, outline parse,
//!   UTF-16 position lookup, didChange JSON) for 10 KB / 100 KB / 1 MB (1 MB
//!   only with `--full`).
//! - `markup.*`: formatting/edit plans on a 100 KB mixed document.
//! - `engine.*`: cold and warm compile-and-render landings, font family
//!   enumeration and PDF export.
//! - `preview.*`: RGBA-to-BGRA swizzle and GPUI RenderImage construction for
//!   an A4 page at 2 px/pt.
//! - `font_picker.*`: filtering the engine's real font family list.
//!
//! The suite does not measure GPUI frame timing or the editor's own paint
//! pass; those need a running display and are outside a headless benchmark.
//! A debug build is refused by default because typst layout is orders of
//! magnitude slower without optimizations.

// Printing the report is the whole point of this example.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::collections::hash_map::DefaultHasher;
use std::env;
use std::fs;
use std::hash::{Hash, Hasher};
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_component::Rope;
use serde_json::{Map, Value, json};
use tw_text::DocStats;
use tw_typst_engine::{Engine, EngineConfig, PageImage};

const KB: usize = 1024;
const MB: usize = 1024 * 1024;
const DEFAULT_SIZES: [usize; 2] = [10 * KB, 100 * KB];
const FULL_SIZES: [usize; 3] = [10 * KB, 100 * KB, MB];

const USAGE: &str = "\
typst-writer performance test suite (release build)

USAGE:
    cargo run --release -p tw-app --example perf-suite -- [OPTIONS]
    scripts/bench.sh [OPTIONS]
    make bench [ARGS=\"--full\"]

OPTIONS:
    --full                  also run the 1 MB document stress scenarios
    --only <substring>      run only scenarios whose group/name contains it
    --json <path>           also write the full report as JSON
    --write-baseline <path> record this machine's medians as a JSON baseline
    --baseline <path>       compare medians against a JSON baseline
    --tolerance <factor>    allowed median ratio vs baseline (default 2.0)
    --allow-debug           allow running a non-release build (not meaningful)
    -h, --help              show this help

Each scenario has an absolute budget; exceeding it exits with status 1.
With --baseline, a median above baseline * tolerance also exits with status 1.
";

#[derive(Debug, Clone)]
struct Stats {
    median_ms: f64,
    p95_ms: f64,
    min_ms: f64,
    max_ms: f64,
    samples: usize,
}

impl Stats {
    fn from_samples(mut samples: Vec<Duration>) -> Self {
        samples.sort();
        let n = samples.len();
        let ms = |duration: Duration| duration.as_secs_f64() * 1_000.0;
        let median = if n % 2 == 1 {
            ms(samples[n / 2])
        } else {
            (ms(samples[n / 2 - 1]) + ms(samples[n / 2])) / 2.0
        };
        let p95_index = (((n as f64) * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(n.saturating_sub(1));
        Self {
            median_ms: median,
            p95_ms: ms(samples[p95_index]),
            min_ms: ms(samples[0]),
            max_ms: ms(samples[n - 1]),
            samples: n,
        }
    }
}

#[derive(Debug)]
struct Scenario {
    group: &'static str,
    name: String,
    stats: Stats,
    budget_ms: f64,
    meta: Option<Value>,
}

struct Runner {
    scenarios: Vec<Scenario>,
    filter: Option<String>,
}

impl Runner {
    fn new(filter: Option<String>) -> Self {
        Self {
            scenarios: Vec::new(),
            filter,
        }
    }

    fn wants(&self, group: &str, name: &str) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|needle| group.contains(needle) || name.contains(needle))
    }

    /// Warm up, run `iterations` timed calls, keep the last meta returned by
    /// the closure, and record one scenario.
    fn measure<F>(
        &mut self,
        group: &'static str,
        name: impl Into<String>,
        budget_ms: f64,
        warmup: usize,
        iterations: usize,
        mut body: F,
    ) where
        F: FnMut() -> Option<Value>,
    {
        let name = name.into();
        if !self.wants(group, &name) || iterations == 0 {
            return;
        }
        for _ in 0..warmup {
            let _ = body();
        }
        let mut samples = Vec::with_capacity(iterations);
        let mut meta = None;
        for _ in 0..iterations {
            let start = Instant::now();
            let result = body();
            samples.push(start.elapsed());
            if result.is_some() {
                meta = result;
            }
        }
        let stats = Stats::from_samples(samples);
        self.scenarios.push(Scenario {
            group,
            name,
            stats,
            budget_ms,
            meta,
        });
    }
}

fn size_label(bytes: usize) -> String {
    if bytes >= MB && bytes.is_multiple_of(MB) {
        format!("{}mb", bytes / MB)
    } else {
        format!("{}kb", bytes / KB)
    }
}

fn middle_boundary(text: &str) -> usize {
    let mut index = text.len() / 2;
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// A synthetic document of roughly `target` bytes: headings, prose with CJK
/// and latin words, math and lists, repeated until the size is reached.
fn synthetic_document(target: usize) -> String {
    let chunk = "= 基准文档\n\n这是 typst-writer 的性能基准段落，混合中文与 latin words，\
        以覆盖分词与统计的真实成本。Inline math: $integral_0^oo e^(-x^2) dif x$。\n\n\
        - 列表项 alpha\n- 列表项 beta\n- 列表项 gamma\n\n\
        == 小节\n\n正文行：*强调*、_斜体_、`代码`，以及行内公式 $x + y = z$ 的混排。\n\n";
    let mut doc = String::with_capacity(target + chunk.len());
    while doc.len() < target {
        doc.push_str(chunk);
    }
    doc
}

fn text_iterations(target: usize) -> usize {
    match target {
        size if size >= MB => 3,
        size if size >= 100 * KB => 12,
        _ => 30,
    }
}

fn compile_cold_iterations(target: usize) -> usize {
    match target {
        size if size >= MB => 1,
        size if size >= 100 * KB => 2,
        _ => 3,
    }
}

fn compile_warm_iterations(target: usize) -> usize {
    match target {
        size if size >= MB => 1,
        size if size >= 100 * KB => 2,
        _ => 5,
    }
}

fn edit_budget_ms(target: usize) -> f64 {
    if target >= MB {
        150.0
    } else if target >= 100 * KB {
        25.0
    } else {
        5.0
    }
}

fn cold_landing_budget_ms(target: usize) -> f64 {
    if target >= MB {
        45_000.0
    } else if target >= 100 * KB {
        8_000.0
    } else {
        3_000.0
    }
}

fn warm_landing_budget_ms(target: usize) -> f64 {
    if target >= MB {
        30_000.0
    } else if target >= 100 * KB {
        5_000.0
    } else {
        1_500.0
    }
}

fn run_edit_path(runner: &mut Runner, sizes: &[usize]) {
    for &target in sizes {
        let label = size_label(target);
        let budget = edit_budget_ms(target);
        let iterations = text_iterations(target);
        let text = synthetic_document(target);
        let rope = Rope::from_str(&text);
        let mid = middle_boundary(&text);
        let warmup = 2.min(iterations);

        runner.measure(
            "edit",
            format!("edit.rope_to_string.{label}"),
            budget,
            warmup,
            iterations,
            || {
                let materialized = rope.to_string();
                let _ = black_box(materialized.len());
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.stats.{label}"),
            budget,
            warmup,
            iterations,
            || {
                let stats = DocStats::of_str(black_box(&text));
                let _ = black_box(stats.bytes);
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.dirty_hash.{label}"),
            budget,
            warmup,
            iterations,
            || {
                let mut hasher = DefaultHasher::new();
                black_box(&text).hash(&mut hasher);
                let _ = black_box(hasher.finish());
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.outline.{label}"),
            budget,
            warmup,
            iterations,
            || {
                let outline = tw_markup::outline::outline(black_box(&text));
                let _ = black_box(outline.len());
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.position_utf16.{label}"),
            budget,
            warmup,
            iterations,
            || {
                let position = tw_text::byte_to_utf16_pos(black_box(&text), mid);
                let _ = black_box(position);
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.did_change_json.{label}"),
            budget,
            warmup,
            iterations,
            || {
                let payload = json!({
                    "textDocument": { "uri": "file:///bench.typ", "version": 1 },
                    "contentChanges": [ { "text": text } ]
                });
                let bytes = payload.to_string().len();
                Some(json!({ "json_bytes": bytes }))
            },
        );
    }
}

fn run_markup(runner: &mut Runner) {
    let target = 100 * KB;
    let text = synthetic_document(target);
    let mid = middle_boundary(&text);
    let start = text[mid..].find("正文").map_or(0, |offset| mid + offset);
    let end = start + "正文".len();
    let selection = start..end;
    let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let line_end = text[start..]
        .find('\n')
        .map_or(text.len(), |index| start + index);

    runner.measure("markup", "markup.wrap_bold.100kb", 20.0, 2, 12, || {
        let plan = tw_markup::format::wrap_selection_plan(
            black_box(&text),
            selection.clone(),
            tw_markup::format::CharStyle::Bold,
        );
        let _ = black_box(plan.replacement.len());
        None
    });
    runner.measure("markup", "markup.wrap_font.100kb", 20.0, 2, 12, || {
        let plan = tw_markup::format::wrap_font_plan(
            black_box(&text),
            selection.clone(),
            "Libertinus Serif",
        );
        let _ = black_box(plan.replacement.len());
        None
    });
    runner.measure("markup", "markup.wrap_color.100kb", 20.0, 2, 12, || {
        let plan = tw_markup::format::wrap_color_plan(
            black_box(&text),
            selection.clone(),
            tw_markup::format::ColorValue::Named("red"),
        );
        let _ = black_box(plan.replacement.len());
        None
    });
    runner.measure("markup", "markup.heading_line.100kb", 20.0, 2, 12, || {
        let plan = tw_markup::format::transform_lines_plan(
            black_box(&text),
            line_start..line_end,
            tw_markup::format::LineOp::Heading(1),
        );
        let _ = black_box(plan.replacement.len());
        None
    });
}

fn run_engine(runner: &mut Runner, sizes: &[usize]) {
    for &target in sizes {
        let label = size_label(target);
        let text = synthetic_document(target);

        // Cold landing: a fresh Engine per sample, so each sample pays a
        // full compile and render with no warm world re-use.
        let cold_iterations = compile_cold_iterations(target);
        let cold_warmup = if target >= MB { 0 } else { 1 };
        let engine_count = cold_iterations + cold_warmup;
        let engines: Vec<Engine> = (0..engine_count)
            .map(|_| Engine::new(EngineConfig::default()).expect("engine creation"))
            .collect();
        let engines = std::cell::RefCell::new(engines);
        runner.measure(
            "engine",
            format!("engine.cold_landing.{label}"),
            cold_landing_budget_ms(target),
            cold_warmup,
            cold_iterations,
            || {
                let engine = engines.borrow_mut().pop().expect("prepared engine");
                engine.submit(text.clone());
                let output = engine
                    .compile_blocking(Duration::from_secs(600))
                    .expect("cold compile");
                Some(json!({
                    "pages": output.pages.len(),
                    "typst_compile_ms": output.compile_ms,
                }))
            },
        );

        // Warm landing: one engine, one warm-up compile, then a one-letter
        // edit before every measured compile (the real keystroke pattern).
        let toggle_pos = {
            let mid = middle_boundary(&text);
            text[mid..]
                .find("latin")
                .map(|offset| mid + offset)
                .or_else(|| text.find("latin"))
                .expect("synthetic document contains the prose word `latin`")
        };
        let engine = Engine::new(EngineConfig::default()).expect("engine creation");
        let mut source = text.clone();
        engine.submit(source.clone());
        let _ = engine
            .compile_blocking(Duration::from_secs(600))
            .expect("warm-up compile");
        let warm_iterations = compile_warm_iterations(target);
        let warm_warmup = if target >= MB { 0 } else { 1 };
        runner.measure(
            "engine",
            format!("engine.warm_landing.{label}"),
            warm_landing_budget_ms(target),
            warm_warmup,
            warm_iterations,
            || {
                let current = source.as_bytes()[toggle_pos];
                let next = if current == b'l' { b'm' } else { b'l' };
                source.replace_range(toggle_pos..toggle_pos + 1, &(next as char).to_string());
                engine.submit(source.clone());
                let output = engine
                    .compile_blocking(Duration::from_secs(600))
                    .expect("warm compile");
                Some(json!({
                    "pages": output.pages.len(),
                    "typst_compile_ms": output.compile_ms,
                }))
            },
        );
    }

    // Font family enumeration: the engine's font book is immutable once
    // loaded; this measures the listing work the picker performs on open.
    let font_engine = Engine::new(EngineConfig::default()).expect("engine creation");
    runner.measure("engine", "engine.font_families", 50.0, 3, 30, || {
        let families = font_engine.font_families();
        Some(json!({ "families": families.len() }))
    });

    // PDF export on the small demo document (compile + PDF serialization).
    let pdf_engine = Engine::new(EngineConfig::default()).expect("engine creation");
    let pdf_source = synthetic_document(4 * KB);
    pdf_engine.submit(pdf_source.clone());
    let _ = pdf_engine
        .compile_blocking(Duration::from_secs(120))
        .expect("pdf warm-up compile");
    runner.measure("engine", "engine.pdf_export.small", 5_000.0, 1, 2, || {
        pdf_engine.submit(pdf_source.clone());
        let pdf = pdf_engine
            .export_pdf(Duration::from_secs(60))
            .expect("pdf export");
        Some(json!({ "pdf_bytes": pdf.len() }))
    });
}

fn run_preview(runner: &mut Runner) {
    // A4 at 2 px/pt, the engine's production render scale.
    const WIDTH: usize = 1_190;
    const HEIGHT: usize = 1_684;
    let page = PageImage {
        rgba: vec![0x80; WIDTH * HEIGHT * 4],
        width_px: WIDTH as u32,
        height_px: HEIGHT as u32,
        width_pt: 595.0,
        height_pt: 842.0,
    };
    runner.measure("preview", "preview.rgba_to_bgra.a4", 200.0, 1, 4, || {
        let bgra = tw_app::bridge::rgba_to_bgra(&page.rgba);
        Some(json!({ "bytes": bgra.len() }))
    });
    runner.measure(
        "preview",
        "preview.page_to_render_image.a4",
        400.0,
        1,
        4,
        || {
            let image = tw_app::bridge::page_to_render_image(&page).expect("page image");
            let _ = black_box(image);
            Some(json!({ "pixels": WIDTH * HEIGHT }))
        },
    );
}

fn run_font_picker(runner: &mut Runner) {
    let engine = Engine::new(EngineConfig::default()).expect("engine creation");
    let fonts = engine.font_families();
    let family_count = fonts.len();
    runner.measure(
        "font_picker",
        "font_picker.filter_fonts.empty",
        10.0,
        3,
        30,
        || {
            let hits = tw_app::font_picker::filter_fonts(&fonts, "");
            Some(json!({ "fonts": family_count, "matches": hits.len() }))
        },
    );
    runner.measure(
        "font_picker",
        "font_picker.filter_fonts.query",
        10.0,
        3,
        30,
        || {
            let hits = tw_app::font_picker::filter_fonts(&fonts, "sans mono");
            Some(json!({ "fonts": family_count, "matches": hits.len() }))
        },
    );
    runner.measure(
        "font_picker",
        "font_picker.filter_fonts.miss",
        10.0,
        3,
        30,
        || {
            let hits = tw_app::font_picker::filter_fonts(&fonts, "no-such-font-zz");
            Some(json!({ "fonts": family_count, "matches": hits.len() }))
        },
    );
}

#[derive(Debug)]
struct Options {
    full: bool,
    only: Option<String>,
    json_out: Option<PathBuf>,
    baseline: Option<PathBuf>,
    write_baseline: Option<PathBuf>,
    tolerance: f64,
    allow_debug: bool,
    help: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        full: false,
        only: None,
        json_out: None,
        baseline: None,
        write_baseline: None,
        tolerance: 2.0,
        allow_debug: false,
        help: false,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| -> Result<String, String> {
            args.next()
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match arg.as_str() {
            "--full" => options.full = true,
            "--only" => options.only = Some(value("--only")?),
            "--json" => options.json_out = Some(PathBuf::from(value("--json")?)),
            "--baseline" => options.baseline = Some(PathBuf::from(value("--baseline")?)),
            "--write-baseline" => {
                options.write_baseline = Some(PathBuf::from(value("--write-baseline")?))
            }
            "--tolerance" => {
                let raw = value("--tolerance")?;
                let parsed: f64 = raw
                    .parse()
                    .map_err(|_| format!("--tolerance expects a number, got `{raw}`"))?;
                if !parsed.is_finite() || parsed <= 0.0 {
                    return Err(format!(
                        "--tolerance must be a positive finite number, got {raw}"
                    ));
                }
                options.tolerance = parsed;
            }
            "--allow-debug" => options.allow_debug = true,
            "-h" | "--help" => options.help = true,
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    if options.baseline.is_some() && options.write_baseline.is_some() {
        return Err("--baseline and --write-baseline cannot be combined".to_owned());
    }
    Ok(options)
}

fn metadata() -> Value {
    let created_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    json!({
        "suite": "typst-writer-perf",
        "schema": 1,
        "os": env::consts::OS,
        "arch": env::consts::ARCH,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "package_version": env!("CARGO_PKG_VERSION"),
        "created_at_unix": created_at_unix,
    })
}

fn results_object(scenarios: &[Scenario]) -> Value {
    let mut results = Map::new();
    for scenario in scenarios {
        results.insert(
            scenario.name.clone(),
            json!({
                "group": scenario.group,
                "median_ms": scenario.stats.median_ms,
                "p95_ms": scenario.stats.p95_ms,
                "min_ms": scenario.stats.min_ms,
                "max_ms": scenario.stats.max_ms,
                "samples": scenario.stats.samples,
                "budget_ms": scenario.budget_ms,
                "passed_budget": scenario.stats.median_ms <= scenario.budget_ms,
                "meta": scenario.meta,
            }),
        );
    }
    Value::Object(results)
}

fn load_baseline(path: &Path) -> Result<Map<String, Value>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|error| format!("cannot read baseline {}: {error}", path.display()))?;
    let value: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|error| format!("invalid baseline JSON {}: {error}", path.display()))?;
    value
        .get("results")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| format!("baseline {} has no `results` object", path.display()))
}

fn main() {
    let options = match parse_args() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("perf-suite: {error}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if options.help {
        print!("{USAGE}");
        return;
    }
    if cfg!(debug_assertions) && !options.allow_debug {
        eprintln!(
            "perf-suite: refusing a debug build; run with --release (or pass --allow-debug to measure anyway)"
        );
        std::process::exit(2);
    }

    let sizes: &[usize] = if options.full {
        &FULL_SIZES
    } else {
        &DEFAULT_SIZES
    };
    let mut runner = Runner::new(options.only.clone());
    run_edit_path(&mut runner, sizes);
    run_markup(&mut runner);
    run_engine(&mut runner, sizes);
    run_preview(&mut runner);
    run_font_picker(&mut runner);
    let scenarios = runner.scenarios;
    if scenarios.is_empty() {
        eprintln!("perf-suite: no scenarios matched --only {:?}", options.only);
        std::process::exit(2);
    }

    let meta = metadata();
    println!(
        "typst-writer perf suite  |  {} {}  |  {} build  |  {} scenarios{}",
        meta["os"].as_str().unwrap_or("?"),
        meta["arch"].as_str().unwrap_or("?"),
        meta["profile"].as_str().unwrap_or("?"),
        scenarios.len(),
        if options.full { "  |  +1MB stress" } else { "" },
    );
    println!(
        "{:<36} {:>10} {:>10} {:>10} {:>10} {:>9} {:>6}  meta",
        "scenario", "median", "p95", "min", "max", "budget", "result"
    );
    let mut current_group = "";
    let mut budget_failures = Vec::new();
    for scenario in &scenarios {
        if scenario.group != current_group {
            current_group = scenario.group;
            println!("[{current_group}]");
        }
        let passed = scenario.stats.median_ms <= scenario.budget_ms;
        if !passed {
            budget_failures.push(format!(
                "{}: {:.3}ms > budget {:.1}ms",
                scenario.name, scenario.stats.median_ms, scenario.budget_ms
            ));
        }
        let meta_text = scenario
            .meta
            .as_ref()
            .map(Value::to_string)
            .unwrap_or_default();
        println!(
            "{:<36} {:>8.3}ms {:>8.3}ms {:>8.3}ms {:>8.3}ms {:>7.1}ms {:>6}  {}",
            scenario.name,
            scenario.stats.median_ms,
            scenario.stats.p95_ms,
            scenario.stats.min_ms,
            scenario.stats.max_ms,
            scenario.budget_ms,
            if passed { "PASS" } else { "FAIL" },
            meta_text,
        );
    }

    let mut baseline_regressions = Vec::new();
    if let Some(path) = &options.baseline {
        let baseline = match load_baseline(path) {
            Ok(results) => results,
            Err(error) => {
                eprintln!("perf-suite: {error}");
                std::process::exit(2);
            }
        };
        let mut compared = 0usize;
        let mut missing = 0usize;
        for scenario in &scenarios {
            let Some(median) = baseline
                .get(&scenario.name)
                .and_then(|entry| entry.get("median_ms"))
                .and_then(Value::as_f64)
            else {
                missing += 1;
                continue;
            };
            compared += 1;
            let limit = median * options.tolerance;
            if scenario.stats.median_ms > limit {
                baseline_regressions.push(format!(
                    "{}: {:.3}ms vs baseline {:.3}ms ({:.2}x > {:.2}x)",
                    scenario.name,
                    scenario.stats.median_ms,
                    median,
                    scenario.stats.median_ms / median.max(1e-9),
                    options.tolerance,
                ));
            }
        }
        println!(
            "\nbaseline {}  |  compared {compared}, not-in-baseline {missing}, tolerance {:.2}x",
            path.display(),
            options.tolerance
        );
        for regression in &baseline_regressions {
            println!("REGRESSION {regression}");
        }
    }

    if let Some(path) = &options.write_baseline {
        let document = json!({
            "metadata": meta,
            "results": results_object(&scenarios),
        });
        if let Err(error) = fs::write(
            path,
            serde_json::to_string_pretty(&document).unwrap_or_default(),
        ) {
            eprintln!(
                "perf-suite: cannot write baseline {}: {error}",
                path.display()
            );
            std::process::exit(2);
        }
        println!("\nbaseline written to {}", path.display());
    }

    let failed = !budget_failures.is_empty() || !baseline_regressions.is_empty();
    if let Some(path) = &options.json_out {
        let document = json!({
            "metadata": meta,
            "results": results_object(&scenarios),
            "budget_failures": budget_failures,
            "baseline_regressions": baseline_regressions,
            "passed": !failed,
        });
        if let Err(error) = fs::write(
            path,
            serde_json::to_string_pretty(&document).unwrap_or_default(),
        ) {
            eprintln!(
                "perf-suite: cannot write report {}: {error}",
                path.display()
            );
            std::process::exit(2);
        }
        println!("report written to {}", path.display());
    }

    println!();
    for failure in &budget_failures {
        println!("BUDGET FAIL {failure}");
    }
    if failed {
        eprintln!(
            "perf-suite: {} budget failure(s), {} baseline regression(s)",
            budget_failures.len(),
            baseline_regressions.len()
        );
        std::process::exit(1);
    }
    println!(
        "perf-suite: {} scenario(s) passed all budgets",
        scenarios.len()
    );
}
