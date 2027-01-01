//! typst-writer application entry point.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    tw_app::logger::init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `typst-writer agent <命令>` drives the running instance (or runs the
    // one headless command) and never opens a window.
    if args.first().map(String::as_str) == Some("agent") {
        std::process::exit(tw_app::agent::run_client(&args[1..]));
    }
    tw_app::run(|_cx| {});
}
