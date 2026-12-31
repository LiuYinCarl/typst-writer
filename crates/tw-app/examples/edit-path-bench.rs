//! Quantitative baseline for the per-keystroke work and the compile
//! landing, sized 10 KB / 100 KB / 1 MB.
//!
//! Measures the pure components the editor path runs on the main thread
//! per edit (rope materialization, document statistics, dirty-check hash,
//! outline extraction, one UTF-16 position conversion) plus the full
//! engine compile-and-render landing. GPUI editor internals are not
//! included; the numbers are the upper bound of the work the app itself
//! adds per keystroke, and the engine landing runs on the engine thread.
//!
//! Built only on request; run via scripts/bench.sh
//! (cargo run --release -p tw-app --example edit-path-bench).

// Printing the measured table is the whole point of this example.
#![allow(clippy::print_stdout)]

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use gpui_component::Rope;
use tw_text::DocStats;

/// The document sizes the baseline covers, in bytes.
const SIZES: [usize; 3] = [10 * 1024, 100 * 1024, 1024 * 1024];

/// Iterations per size for the per-keystroke text components, scaled so the
/// whole run stays in the minutes range.
fn text_iterations(size: usize) -> usize {
    match size {
        s if s <= 10 * 1024 => 50,
        s if s <= 100 * 1024 => 20,
        _ => 5,
    }
}

/// Compile iterations per size; typst layout cost grows superlinearly.
fn compile_iterations(size: usize) -> usize {
    match size {
        s if s <= 10 * 1024 => 3,
        s if s <= 100 * 1024 => 2,
        _ => 1,
    }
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

/// Median of a finished measurement list.
fn median(samples: &[Duration]) -> f64 {
    let mut samples: Vec<_> = samples.to_vec();
    samples.sort();
    let mid = samples.len() / 2;
    let sample = if samples.len() % 2 == 1 {
        samples[mid]
    } else {
        (samples[mid - 1] + samples[mid]) / 2
    };
    sample.as_secs_f64() * 1_000.0
}

/// Run `body` `iterations` times and report the median in milliseconds.
fn measure(iterations: usize, mut body: impl FnMut()) -> f64 {
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        body();
        samples.push(start.elapsed());
    }
    median(&samples)
}

/// One document size: per-keystroke components, then the engine landing.
struct Baseline {
    size_kb: usize,
    stats_ms: f64,
    rope_to_string_ms: f64,
    hash_ms: f64,
    outline_ms: f64,
    position_ms: f64,
    did_change_json_ms: f64,
    compile_ms: f64,
    landing_ms: f64,
    pages: usize,
}

fn measure_size(target: usize) -> Baseline {
    let text = synthetic_document(target);
    let size_kb = text.len() / 1024;
    let rope = Rope::from_str(&text);

    let stats_ms = measure(text_iterations(target), || {
        let _ = DocStats::of_str(&text);
    });
    let rope_to_string_ms = measure(text_iterations(target), || {
        let _ = rope.to_string();
    });
    let hash_ms = measure(text_iterations(target), || {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let _ = hasher.finish();
    });
    let outline_ms = measure(text_iterations(target), || {
        let _ = tw_markup::outline::outline(&text);
    });
    let position_ms = measure(text_iterations(target), || {
        let _ = tw_text::byte_to_utf16_pos(&text, text.len() / 2);
    });
    // The full-text didChange payload the LSP path builds per edit.
    let did_change_json_ms = measure(text_iterations(target), || {
        let payload = serde_json::json!({
            "textDocument": { "uri": "file:///bench.typ", "version": 1 },
            "contentChanges": [ { "text": text } ]
        });
        let _ = payload.to_string();
    });

    // Engine landing: submit + compile + render all pages.
    let engine_iterations = compile_iterations(target);
    let mut compile_samples = Vec::with_capacity(engine_iterations);
    let mut landing_samples = Vec::with_capacity(engine_iterations);
    let mut pages = 0;
    for _ in 0..engine_iterations {
        let engine = tw_typst_engine::Engine::new(Default::default()).expect("engine");
        let start = Instant::now();
        engine.submit(text.clone());
        let output = engine
            .compile_blocking(Duration::from_secs(600))
            .expect("compile");
        landing_samples.push(start.elapsed());
        compile_samples.push(Duration::from_millis(output.compile_ms));
        pages = output.pages.len();
    }
    Baseline {
        size_kb,
        stats_ms,
        rope_to_string_ms,
        hash_ms,
        outline_ms,
        position_ms,
        did_change_json_ms,
        compile_ms: median(&compile_samples),
        landing_ms: median(&landing_samples),
        pages,
    }
}

fn main() {
    println!("typst-writer performance baseline (release build, median of runs)\n");
    println!(
        "{:>9}  {:>10}  {:>10}  {:>9}  {:>9}  {:>9}  {:>11}  {:>10}  {:>11}  {:>6}",
        "size",
        "stats",
        "rope->str",
        "hash",
        "outline",
        "position",
        "didChange",
        "compile",
        "landing",
        "pages"
    );
    for target in SIZES {
        let b = measure_size(target);
        println!(
            "{:>7}KB  {:>8.2}ms  {:>8.2}ms  {:>7.2}ms  {:>7.2}ms  {:>7.2}ms  {:>9.2}ms  {:>8.1}ms  {:>9.1}ms  {:>6}",
            b.size_kb,
            b.stats_ms,
            b.rope_to_string_ms,
            b.hash_ms,
            b.outline_ms,
            b.position_ms,
            b.did_change_json_ms,
            b.compile_ms,
            b.landing_ms,
            b.pages,
        );
    }
    println!("\nper-keystroke columns are the app-side main-thread components per edit;");
    println!("compile / landing are the engine landing (compile + render on the engine thread).");
}
