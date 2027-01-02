//! The project's performance test suite.
//!
//! Runs a fixed set of workload scenarios in a release build, reports
//! median/p95/min/max timings per scenario, checks absolute budgets sized as
//! a small multiple of current release medians so order-of-magnitude
//! regressions fail the run, and can write or compare a JSON baseline for
//! tracking a machine's own numbers over time.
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
const SUITE: &str = "typst-writer-perf";
const SCHEMA: u64 = 1;
const DEFAULT_SIZES: [usize; 2] = [10 * KB, 100 * KB];
const FULL_SIZES: [usize; 3] = [10 * KB, 100 * KB, MB];

const USAGE: &str = "\
typst-writer performance test suite (release build)

USAGE:
    cargo run --release -p tw-app --example perf-suite -- [OPTIONS]
    scripts/bench.sh [OPTIONS]
    make bench [ARGS=\"--full\"]

OPTIONS:
    --full                    also run the 1 MB document stress scenarios
    --only <substring>        run only scenarios whose group/name contains it
                              (skips document/engine setup for other scenarios)
    --json <path>             also write the full report as JSON (atomically)
    --write-baseline <path>   record this machine's medians as a JSON baseline
                              (refused with --only or any budget/baseline failure;
                              written atomically only on a clean run)
    --baseline <path>         compare medians against a JSON baseline
    --allow-cross-platform    compare a baseline whose os/arch/profile/version differ
    --tolerance <factor>      allowed median ratio vs baseline (default 2.0)
    --allow-debug             allow running a non-release build (not meaningful)
    -h, --help                show this help

Each scenario has an absolute budget (median only); exceeding it exits with
status 1. With --baseline, a median above baseline * tolerance also exits 1,
and a baseline with no comparable scenarios (compared == 0) fails too. Baseline
metadata is checked against this run (suite/schema always, os/arch/profile/
package_version unless --allow-cross-platform). p95 is reported for observation;
with the small sample counts of the engine scenarios it is not a gate.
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

// Budgets are sized from current release medians measured on the project's
// Windows x86_64 development machine as roughly 4-10x headroom, with a 1 ms
// floor for sub-millisecond operations so timer resolution and scheduler
// noise do not dominate. The checked-in baseline predates some outline/
// wrapping/engine changes and is not the anchor for these numbers. They are
// regression gates, not performance targets; tight machine-relative tracking
// belongs to --baseline.
fn at_size(target: usize, small: f64, medium: f64, large: f64) -> f64 {
    if target >= MB {
        large
    } else if target >= 100 * KB {
        medium
    } else {
        small
    }
}

/// Per-operation edit-path budgets. Sized from the current release medians
/// as roughly 4-15x headroom, with a 1 ms floor for sub-millisecond work so
/// timer resolution and scheduler noise do not dominate.
fn edit_budget_ms(target: usize, operation: &str) -> f64 {
    match operation {
        "rope_to_string" => at_size(target, 1.0, 1.0, 5.0),
        "stats" => at_size(target, 2.0, 10.0, 100.0),
        "dirty_hash" => at_size(target, 1.0, 1.0, 2.0),
        "outline" => at_size(target, 2.0, 20.0, 400.0),
        "position_utf16" => at_size(target, 1.0, 1.0, 4.0),
        "did_change_json" => at_size(target, 1.0, 2.0, 15.0),
        _ => 1.0,
    }
}

fn cold_landing_budget_ms(target: usize) -> f64 {
    // ~6x the current release medians (79 ms / 0.84 s / 9.2 s).
    at_size(target, 500.0, 5_000.0, 50_000.0)
}

fn warm_landing_budget_ms(target: usize) -> f64 {
    // ~6-8x the current release medians (29 ms / 0.26 s / 8.3 s).
    at_size(target, 200.0, 2_000.0, 50_000.0)
}

fn run_edit_path(runner: &mut Runner, sizes: &[usize]) {
    for &target in sizes {
        let label = size_label(target);
        // Skip the document/rope construction entirely when --only excludes
        // every scenario of this size; only the requested work runs.
        let wants_any = [
            "rope_to_string",
            "stats",
            "dirty_hash",
            "outline",
            "position_utf16",
            "did_change_json",
        ]
        .iter()
        .any(|operation| runner.wants("edit", &format!("edit.{operation}.{label}")));
        if !wants_any {
            continue;
        }
        let iterations = text_iterations(target);
        let text = synthetic_document(target);
        let rope = Rope::from_str(&text);
        let mid = middle_boundary(&text);
        let warmup = 2.min(iterations);

        runner.measure(
            "edit",
            format!("edit.rope_to_string.{label}"),
            edit_budget_ms(target, "rope_to_string"),
            warmup,
            iterations,
            || {
                let materialized = black_box(rope.to_string());
                let _ = black_box(materialized.len());
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.stats.{label}"),
            edit_budget_ms(target, "stats"),
            warmup,
            iterations,
            || {
                let stats = black_box(DocStats::of_str(black_box(&text)));
                let _ = black_box(stats.bytes);
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.dirty_hash.{label}"),
            edit_budget_ms(target, "dirty_hash"),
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
            edit_budget_ms(target, "outline"),
            warmup,
            iterations,
            || {
                let outline = black_box(tw_markup::outline::outline(black_box(&text)));
                let _ = black_box(outline.len());
                None
            },
        );
        runner.measure(
            "edit",
            format!("edit.position_utf16.{label}"),
            edit_budget_ms(target, "position_utf16"),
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
            edit_budget_ms(target, "did_change_json"),
            warmup,
            iterations,
            || {
                let payload = black_box(json!({
                    "textDocument": { "uri": "file:///bench.typ", "version": 1 },
                    "contentChanges": [ { "text": text } ]
                }));
                let serialized = black_box(payload.to_string());
                let bytes = serialized.len();
                Some(json!({ "json_bytes": bytes }))
            },
        );
    }
}

fn run_markup(runner: &mut Runner) {
    if ![
        "markup.wrap_bold.100kb",
        "markup.wrap_font.100kb",
        "markup.wrap_color.100kb",
        "markup.heading_line.100kb",
    ]
    .iter()
    .any(|name| runner.wants("markup", name))
    {
        return;
    }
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

    runner.measure("markup", "markup.wrap_bold.100kb", 15.0, 2, 12, || {
        let plan = black_box(tw_markup::format::wrap_selection_plan(
            black_box(&text),
            selection.clone(),
            tw_markup::format::CharStyle::Bold,
        ));
        let _ = black_box(plan.replacement.len());
        None
    });
    runner.measure("markup", "markup.wrap_font.100kb", 15.0, 2, 12, || {
        let plan = black_box(tw_markup::format::wrap_font_plan(
            black_box(&text),
            selection.clone(),
            "Libertinus Serif",
        ));
        let _ = black_box(plan.replacement.len());
        None
    });
    runner.measure("markup", "markup.wrap_color.100kb", 1.0, 2, 12, || {
        let plan = black_box(tw_markup::format::wrap_color_plan(
            black_box(&text),
            selection.clone(),
            tw_markup::format::ColorValue::Named("red"),
        ));
        let _ = black_box(plan.replacement.len());
        None
    });
    runner.measure("markup", "markup.heading_line.100kb", 1.0, 2, 12, || {
        let plan = black_box(tw_markup::format::transform_lines_plan(
            black_box(&text),
            line_start..line_end,
            tw_markup::format::LineOp::Heading(1),
        ));
        let _ = black_box(plan.replacement.len());
        None
    });
}

fn run_engine(runner: &mut Runner, sizes: &[usize]) {
    for &target in sizes {
        let label = size_label(target);
        let cold_name = format!("engine.cold_landing.{label}");
        let warm_name = format!("engine.warm_landing.{label}");
        let wants_cold = runner.wants("engine", &cold_name);
        let wants_warm = runner.wants("engine", &warm_name);
        if !wants_cold && !wants_warm {
            continue;
        }
        let text = synthetic_document(target);

        if wants_cold {
            // Cold landing: each sample compiles on an Engine that has never
            // seen this document, so there is no comemo cache of the source.
            // The engines (and their font-loading Engine::new cost) are built
            // here, before timing; the sample measures submit -> compile ->
            // render only. The docs say so explicitly.
            let cold_iterations = compile_cold_iterations(target);
            let cold_warmup = if target >= MB { 0 } else { 1 };
            let engine_count = cold_iterations + cold_warmup;
            let engines: Vec<Engine> = (0..engine_count)
                .map(|_| Engine::new(EngineConfig::default()).expect("engine creation"))
                .collect();
            let engines = std::cell::RefCell::new(engines);
            runner.measure(
                "engine",
                cold_name,
                cold_landing_budget_ms(target),
                cold_warmup,
                cold_iterations,
                || {
                    let engine = engines.borrow_mut().pop().expect("prepared engine");
                    engine.submit(text.clone());
                    let output = black_box(
                        engine
                            .compile_blocking(Duration::from_secs(600))
                            .expect("cold compile"),
                    );
                    Some(json!({
                        "pages": output.pages.len(),
                        "typst_compile_ms": output.compile_ms,
                    }))
                },
            );
        }

        if wants_warm {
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
                warm_name,
                warm_landing_budget_ms(target),
                warm_warmup,
                warm_iterations,
                || {
                    let current = source.as_bytes()[toggle_pos];
                    let next = if current == b'l' { b'm' } else { b'l' };
                    source.replace_range(toggle_pos..toggle_pos + 1, &(next as char).to_string());
                    engine.submit(source.clone());
                    let output = black_box(
                        engine
                            .compile_blocking(Duration::from_secs(600))
                            .expect("warm compile"),
                    );
                    Some(json!({
                        "pages": output.pages.len(),
                        "typst_compile_ms": output.compile_ms,
                    }))
                },
            );
        }
    }

    // Font family enumeration: the engine's font book is immutable once
    // loaded; this measures the listing work the picker performs on open.
    if runner.wants("engine", "engine.font_families") {
        let font_engine = Engine::new(EngineConfig::default()).expect("engine creation");
        runner.measure("engine", "engine.font_families", 1.0, 3, 30, || {
            let families = black_box(font_engine.font_families());
            Some(json!({ "families": families.len() }))
        });
    }

    // PDF export on the small demo document (compile + PDF serialization).
    if runner.wants("engine", "engine.pdf_export.small") {
        let pdf_engine = Engine::new(EngineConfig::default()).expect("engine creation");
        let pdf_source = synthetic_document(4 * KB);
        pdf_engine.submit(pdf_source.clone());
        let _ = pdf_engine
            .compile_blocking(Duration::from_secs(120))
            .expect("pdf warm-up compile");
        runner.measure("engine", "engine.pdf_export.small", 150.0, 1, 2, || {
            pdf_engine.submit(pdf_source.clone());
            let pdf = black_box(
                pdf_engine
                    .export_pdf(Duration::from_secs(60))
                    .expect("pdf export"),
            );
            Some(json!({ "pdf_bytes": pdf.len() }))
        });
    }
}

fn run_preview(runner: &mut Runner) {
    if !runner.wants("preview", "preview.rgba_to_bgra.a4")
        && !runner.wants("preview", "preview.page_to_render_image.a4")
    {
        return;
    }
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
    runner.measure("preview", "preview.rgba_to_bgra.a4", 25.0, 1, 4, || {
        let bgra = black_box(tw_app::bridge::rgba_to_bgra(&page.rgba));
        Some(json!({ "bytes": bgra.len() }))
    });
    runner.measure(
        "preview",
        "preview.page_to_render_image.a4",
        20.0,
        1,
        4,
        || {
            let _image =
                black_box(tw_app::bridge::page_to_render_image(&page).expect("page image"));
            Some(json!({ "pixels": WIDTH * HEIGHT }))
        },
    );
}

fn run_font_picker(runner: &mut Runner) {
    if ![
        "font_picker.filter_fonts.empty",
        "font_picker.filter_fonts.query",
        "font_picker.filter_fonts.miss",
    ]
    .iter()
    .any(|name| runner.wants("font_picker", name))
    {
        return;
    }
    let engine = Engine::new(EngineConfig::default()).expect("engine creation");
    let fonts = engine.font_families();
    let family_count = fonts.len();
    runner.measure(
        "font_picker",
        "font_picker.filter_fonts.empty",
        1.0,
        3,
        30,
        || {
            let hits = black_box(tw_app::font_picker::filter_fonts(&fonts, ""));
            Some(json!({ "fonts": family_count, "matches": hits.len() }))
        },
    );
    runner.measure(
        "font_picker",
        "font_picker.filter_fonts.query",
        1.0,
        3,
        30,
        || {
            let hits = black_box(tw_app::font_picker::filter_fonts(&fonts, "sans mono"));
            Some(json!({ "fonts": family_count, "matches": hits.len() }))
        },
    );
    runner.measure(
        "font_picker",
        "font_picker.filter_fonts.miss",
        1.0,
        3,
        30,
        || {
            let hits = black_box(tw_app::font_picker::filter_fonts(&fonts, "no-such-font-zz"));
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
    allow_cross_platform: bool,
    allow_debug: bool,
    help: bool,
}

fn parse_args() -> Result<Options, String> {
    parse_args_from(env::args().skip(1))
}

fn parse_args_from(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        full: false,
        only: None,
        json_out: None,
        baseline: None,
        write_baseline: None,
        tolerance: 2.0,
        allow_cross_platform: false,
        allow_debug: false,
        help: false,
    };
    let mut args = args;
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
            "--allow-cross-platform" => options.allow_cross_platform = true,
            "--allow-debug" => options.allow_debug = true,
            "-h" | "--help" => options.help = true,
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    if options.baseline.is_some() && options.write_baseline.is_some() {
        return Err("--baseline and --write-baseline cannot be combined".to_owned());
    }
    if options.allow_cross_platform && options.baseline.is_none() {
        return Err("--allow-cross-platform only makes sense with --baseline".to_owned());
    }
    if options.write_baseline.is_some() && options.only.is_some() {
        return Err(
            "--write-baseline cannot be combined with --only: a filtered run is not a full baseline"
                .to_owned(),
        );
    }
    Ok(options)
}

fn metadata() -> Value {
    let created_at_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    json!({
        "suite": SUITE,
        "schema": SCHEMA,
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

#[derive(Debug)]
struct Baseline {
    metadata: Value,
    results: Map<String, Value>,
}

fn load_baseline(path: &Path) -> Result<Baseline, String> {
    let raw = fs::read_to_string(path)
        .map_err(|error| format!("cannot read baseline {}: {error}", path.display()))?;
    let value: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|error| format!("invalid baseline JSON {}: {error}", path.display()))?;
    let metadata = value
        .get("metadata")
        .filter(|metadata| metadata.is_object())
        .cloned()
        .ok_or_else(|| format!("baseline {} has no `metadata` object", path.display()))?;
    let results = value
        .get("results")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| format!("baseline {} has no `results` object", path.display()))?;
    Ok(Baseline { metadata, results })
}

/// A baseline is only comparable within the same suite/schema; the
/// machine/version fields must match unless the caller explicitly opts into
/// a cross-platform comparison.
fn validate_baseline_metadata(
    baseline_metadata: &Value,
    current: &Value,
    allow_cross_platform: bool,
) -> Result<(), String> {
    let expected_suite = current
        .get("suite")
        .and_then(Value::as_str)
        .unwrap_or(SUITE);
    match baseline_metadata.get("suite").and_then(Value::as_str) {
        Some(suite) if suite == expected_suite => {}
        Some(suite) => {
            return Err(format!(
                "baseline suite `{suite}` does not match `{expected_suite}`; regenerate the baseline"
            ));
        }
        None => return Err("baseline metadata has no `suite` field".to_owned()),
    }
    let expected_schema = current
        .get("schema")
        .and_then(Value::as_u64)
        .unwrap_or(SCHEMA);
    match baseline_metadata.get("schema").and_then(Value::as_u64) {
        Some(schema) if schema == expected_schema => {}
        Some(schema) => {
            return Err(format!(
                "baseline schema `{schema}` does not match `{expected_schema}`; regenerate the baseline"
            ));
        }
        None => return Err("baseline metadata has no `schema` field".to_owned()),
    }
    if allow_cross_platform {
        return Ok(());
    }
    for key in ["os", "arch", "profile", "package_version"] {
        let expected = current.get(key).and_then(Value::as_str).unwrap_or("");
        match baseline_metadata.get(key).and_then(Value::as_str) {
            Some(actual) if actual == expected => {}
            Some(actual) => {
                return Err(format!(
                    "baseline metadata `{key}` is `{actual}` but this run is `{expected}`; pass --allow-cross-platform to compare anyway"
                ));
            }
            None => {
                return Err(format!(
                    "baseline metadata has no `{key}` field; regenerate the baseline or pass --allow-cross-platform"
                ));
            }
        }
    }
    Ok(())
}

fn budget_failures(scenarios: &[Scenario]) -> Vec<String> {
    scenarios
        .iter()
        .filter(|scenario| scenario.stats.median_ms > scenario.budget_ms)
        .map(|scenario| {
            format!(
                "{}: {:.3}ms > budget {:.1}ms",
                scenario.name, scenario.stats.median_ms, scenario.budget_ms
            )
        })
        .collect()
}

fn compare_baseline(
    scenarios: &[Scenario],
    baseline: &Map<String, Value>,
    tolerance: f64,
) -> (usize, usize, Vec<String>) {
    let mut compared = 0usize;
    let mut missing = 0usize;
    let mut regressions = Vec::new();
    for scenario in scenarios {
        let Some(median) = baseline
            .get(&scenario.name)
            .and_then(|entry| entry.get("median_ms"))
            .and_then(Value::as_f64)
        else {
            missing += 1;
            continue;
        };
        compared += 1;
        let limit = median * tolerance;
        if scenario.stats.median_ms > limit {
            regressions.push(format!(
                "{}: {:.3}ms vs baseline {:.3}ms ({:.2}x > {:.2}x)",
                scenario.name,
                scenario.stats.median_ms,
                median,
                scenario.stats.median_ms / median.max(1e-9),
                tolerance,
            ));
        }
    }
    if compared == 0 {
        regressions.push(
            "no comparable scenarios (compared == 0): the baseline shares none of this run's scenario names"
                .to_owned(),
        );
    }
    (compared, missing, regressions)
}

/// Whether a run may be recorded as a baseline. Only a complete, passing run
/// is allowed: --only (partial), budget failures, baseline regressions or an
/// empty result set all refuse.
fn baseline_write_refusal(
    options: &Options,
    budget_failures: &[String],
    baseline_regressions: &[String],
    scenarios: &[Scenario],
) -> Option<String> {
    options.write_baseline.as_ref()?;
    if options.only.is_some() {
        return Some(
            "--write-baseline cannot be combined with --only: a filtered run is not a full baseline"
                .to_owned(),
        );
    }
    if !budget_failures.is_empty() || !baseline_regressions.is_empty() {
        return Some(format!(
            "refusing to write baseline: {} budget failure(s), {} baseline failure(s)",
            budget_failures.len(),
            baseline_regressions.len()
        ));
    }
    if scenarios.is_empty() || scenarios.iter().any(|scenario| scenario.stats.samples == 0) {
        return Some(
            "refusing to write baseline: the run has no complete scenario results".to_owned(),
        );
    }
    None
}

fn write_json_atomic(path: &Path, document: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(document)
        .map_err(|error| format!("cannot serialize {}: {error}", path.display()))?;
    tw_text::atomic_write(path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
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
    for scenario in &scenarios {
        if scenario.group != current_group {
            current_group = scenario.group;
            println!("[{current_group}]");
        }
        let passed = scenario.stats.median_ms <= scenario.budget_ms;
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
    let budget_failures = budget_failures(&scenarios);

    let mut baseline_regressions = Vec::new();
    if let Some(path) = &options.baseline {
        let baseline = match load_baseline(path) {
            Ok(baseline) => baseline,
            Err(error) => {
                eprintln!("perf-suite: {error}");
                std::process::exit(2);
            }
        };
        if let Err(error) =
            validate_baseline_metadata(&baseline.metadata, &meta, options.allow_cross_platform)
        {
            eprintln!("perf-suite: {error}");
            std::process::exit(2);
        }
        let (compared, missing, regressions) =
            compare_baseline(&scenarios, &baseline.results, options.tolerance);
        baseline_regressions = regressions;
        println!(
            "\nbaseline {}  |  compared {compared}, not-in-baseline {missing}, tolerance {:.2}x",
            path.display(),
            options.tolerance
        );
        for regression in &baseline_regressions {
            println!("REGRESSION {regression}");
        }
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
        if let Err(error) = write_json_atomic(path, &document) {
            eprintln!("perf-suite: {error}");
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
    if let Some(path) = &options.write_baseline {
        if let Some(reason) = baseline_write_refusal(
            &options,
            &budget_failures,
            &baseline_regressions,
            &scenarios,
        ) {
            eprintln!("perf-suite: {reason}");
            std::process::exit(2);
        }
        let document = json!({
            "metadata": meta,
            "results": results_object(&scenarios),
        });
        if let Err(error) = write_json_atomic(path, &document) {
            eprintln!("perf-suite: {error}");
            std::process::exit(2);
        }
        println!("\nbaseline written to {}", path.display());
    }
    println!(
        "perf-suite: {} scenario(s) passed all budgets",
        scenarios.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        parse_args_from(args.iter().map(|arg| (*arg).to_owned()))
    }

    fn scenario(name: &str, median_ms: f64, budget_ms: f64) -> Scenario {
        Scenario {
            group: "test",
            name: name.to_owned(),
            stats: Stats {
                median_ms,
                p95_ms: median_ms,
                min_ms: median_ms,
                max_ms: median_ms,
                samples: 3,
            },
            budget_ms,
            meta: None,
        }
    }

    fn options(args: &[&str]) -> Options {
        parse(args).expect("options parse")
    }

    #[test]
    fn cli_parses_only_tolerance_and_cross_platform() {
        let options = options(&[
            "--full",
            "--only",
            "edit",
            "--json",
            "report.json",
            "--baseline",
            "base.json",
            "--allow-cross-platform",
            "--tolerance",
            "1.5",
        ]);
        assert!(options.full);
        assert_eq!(options.only.as_deref(), Some("edit"));
        assert_eq!(options.json_out, Some(PathBuf::from("report.json")));
        assert_eq!(options.baseline, Some(PathBuf::from("base.json")));
        assert!(options.allow_cross_platform);
        assert_eq!(options.tolerance, 1.5);

        assert!(parse(&["--tolerance", "0"]).is_err());
        assert!(parse(&["--tolerance", "NaN"]).is_err());
        assert!(parse(&["--baseline", "a", "--write-baseline", "b"]).is_err());
        assert!(parse(&["--allow-cross-platform"]).is_err());
        assert!(parse(&["--unknown"]).is_err());
    }

    #[test]
    fn write_baseline_refuses_partial_or_failed_runs() {
        assert!(parse(&["--write-baseline", "b.json", "--only", "edit"]).is_err());

        let mut filtered = options(&["--write-baseline", "b.json"]);
        filtered.only = Some("edit".to_owned());
        let ok = vec![scenario("a", 1.0, 2.0)];
        assert!(
            baseline_write_refusal(&filtered, &[], &[], &ok)
                .expect("filtered run refuses")
                .contains("--only")
        );

        let complete = options(&["--write-baseline", "b.json"]);
        assert!(baseline_write_refusal(&complete, &[], &[], &ok).is_none());
        assert!(
            baseline_write_refusal(&complete, &["budget".to_owned()], &[], &ok)
                .expect("budget failure refuses")
                .contains("refusing")
        );
        assert!(
            baseline_write_refusal(&complete, &[], &["regression".to_owned()], &ok)
                .expect("baseline regression refuses")
                .contains("refusing")
        );
        assert!(baseline_write_refusal(&complete, &[], &[], &[]).is_some());
    }

    #[test]
    fn baseline_metadata_rejects_mismatches_unless_cross_platform_is_allowed() {
        let current = metadata();
        assert!(validate_baseline_metadata(&current, &current, false).is_ok());

        let mut different_os = current.clone();
        different_os["os"] = json!("some-other-os");
        let error = validate_baseline_metadata(&different_os, &current, false)
            .expect_err("os mismatch rejects");
        assert!(error.contains("--allow-cross-platform"), "{error}");
        assert!(validate_baseline_metadata(&different_os, &current, true).is_ok());

        for key in ["arch", "profile", "package_version"] {
            let mut different = current.clone();
            different[key] = json!("different");
            assert!(
                validate_baseline_metadata(&different, &current, false).is_err(),
                "{key} mismatch rejects"
            );
            assert!(
                validate_baseline_metadata(&different, &current, true).is_ok(),
                "{key} mismatch allowed with --allow-cross-platform"
            );
        }

        let mut other_suite = current.clone();
        other_suite["suite"] = json!("another-suite");
        assert!(validate_baseline_metadata(&other_suite, &current, true).is_err());
        let mut other_schema = current.clone();
        other_schema["schema"] = json!(99);
        assert!(validate_baseline_metadata(&other_schema, &current, true).is_err());
        assert!(validate_baseline_metadata(&json!({}), &current, true).is_err());
    }

    #[test]
    fn baseline_comparison_reports_regressions_and_empty_overlap() {
        let mut baseline = Map::new();
        baseline.insert("a".to_owned(), json!({ "median_ms": 10.0 }));

        let (compared, missing, failures) =
            compare_baseline(&[scenario("a", 5.0, 100.0)], &baseline, 2.0);
        assert_eq!((compared, missing), (1, 0));
        assert!(failures.is_empty());

        let (compared, _, failures) =
            compare_baseline(&[scenario("a", 25.0, 100.0)], &baseline, 2.0);
        assert_eq!(compared, 1);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains("vs baseline"));

        let (compared, missing, failures) =
            compare_baseline(&[scenario("other", 1.0, 100.0)], &baseline, 2.0);
        assert_eq!((compared, missing), (0, 1));
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains("compared == 0"), "{failures:?}");

        let (compared, missing, failures) = compare_baseline(
            &[scenario("a", 1.0, 100.0), scenario("other", 1.0, 100.0)],
            &baseline,
            2.0,
        );
        assert_eq!((compared, missing), (1, 1));
        assert!(failures.is_empty());
    }

    #[test]
    fn budget_failures_only_flag_scenarios_over_their_budget() {
        let scenarios = [
            scenario("under", 4.9, 5.0),
            scenario("at", 5.0, 5.0),
            scenario("over", 6.0, 5.0),
        ];
        let failures = budget_failures(&scenarios);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains("over"), "{failures:?}");
    }

    #[test]
    fn budgets_are_positive_finite_and_ordered_by_size() {
        for operation in [
            "rope_to_string",
            "stats",
            "dirty_hash",
            "outline",
            "position_utf16",
            "did_change_json",
        ] {
            for size in [10 * KB, 100 * KB, MB] {
                let budget = edit_budget_ms(size, operation);
                assert!(
                    budget.is_finite() && budget > 0.0,
                    "{operation}@{size}: {budget}"
                );
            }
        }
        for budget in [
            cold_landing_budget_ms(10 * KB),
            cold_landing_budget_ms(100 * KB),
            cold_landing_budget_ms(MB),
            warm_landing_budget_ms(10 * KB),
            warm_landing_budget_ms(100 * KB),
            warm_landing_budget_ms(MB),
        ] {
            assert!(budget.is_finite() && budget > 0.0, "{budget}");
        }
        assert!(edit_budget_ms(10 * KB, "outline") < edit_budget_ms(100 * KB, "outline"));
        assert!(edit_budget_ms(100 * KB, "outline") < edit_budget_ms(MB, "outline"));
        assert!(cold_landing_budget_ms(100 * KB) < cold_landing_budget_ms(MB));
        assert!(warm_landing_budget_ms(100 * KB) < warm_landing_budget_ms(MB));
    }
}
