//! Minimal stderr logging behind `TW_LOG`: without a backend the `log`
//! crate's records go nowhere, which makes server-side problems (completion
//! requests, LSP errors) impossible to diagnose from a release build. Set
//! `TW_LOG=1` to stream info-and-above records to stderr.

use std::io::Write as _;

struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(
            stderr,
            "{} [{}] {}",
            record.target(),
            record.level(),
            record.args()
        );
    }

    fn flush(&self) {
        let _ = std::io::stderr().lock().flush();
    }
}

/// Install the stderr logger when `TW_LOG` is set to anything but `0` or
/// `false`. Idempotent: later calls leave the first installation in place.
pub fn init_logging() {
    let enabled = std::env::var("TW_LOG")
        .map(|value| !matches!(value.as_str(), "0" | "false" | "off"))
        .unwrap_or(false);
    if !enabled {
        return;
    }
    let _ = log::set_boxed_logger(Box::new(StderrLogger));
    log::set_max_level(log::LevelFilter::Info);
}
