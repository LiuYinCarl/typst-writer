//! typst-writer application entry point.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    tw_app::logger::init_logging();
    tw_app::run(|_cx| {});
}
