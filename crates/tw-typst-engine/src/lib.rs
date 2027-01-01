//! In-process Typst engine for typst-writer.
//!
//! Owns a dedicated compile thread (typst's `comemo` memoization is
//! thread-local, so all compiler invocations must happen on one thread),
//! renders pages with `typst-render`, exposes bidirectional jumps via
//! `typst-ide`, and exports PDFs via `typst-pdf`.
//!
//! The public API never panics: all failures surface as [`EngineError`] or
//! as diagnostics inside [`CompileOutput`].

mod actor;
mod config;
mod error;
mod output;
mod world;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};

pub use config::EngineConfig;
pub use error::EngineError;
pub use output::{CompileOutput, Diagnostic, EngineEvent, PageImage, PagePoint, Severity};

/// Compile-render-jump engine. `Send` (usable from the owning thread of the
/// app loop); all compiler state lives on the internal thread.
#[derive(Debug)]
pub struct Engine {
    cmd_tx: Sender<actor::Cmd>,
    events_rx: Receiver<EngineEvent>,
    last: Arc<Mutex<Option<Arc<CompileOutput>>>>,
    fonts: Arc<world::FontStore>,
    next_submission: AtomicU64,
}

// CompileOutput snapshots are shared across threads; assert once that the
// typst types they embed are `Send + Sync` so the invariant is enforced by
// the compiler, not by convention.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<typst_layout::PagedDocument>();
    assert_send_sync::<typst::text::Font>();
    assert_send_sync::<typst::text::FontBook>();
    assert_send_sync::<typst::Library>();
    assert_send_sync::<typst::syntax::Source>();
    assert_send_sync::<typst::foundations::Bytes>();
    assert_send_sync::<CompileOutput>();
};

impl Engine {
    /// Create an engine: load fonts (cached per directory list) and spawn the
    /// dedicated compile thread.
    pub fn new(config: EngineConfig) -> Result<Self, EngineError> {
        if !config.pixel_per_pt.is_finite() || config.pixel_per_pt <= 0.0 {
            return Err(EngineError::InvalidConfig(format!(
                "pixel_per_pt must be a positive finite number, got {}",
                config.pixel_per_pt
            )));
        }

        let fonts = world::load_fonts(&config.font_dirs);

        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<actor::Cmd>();
        let (events_tx, events_rx) =
            crossbeam_channel::bounded::<EngineEvent>(actor::EVENT_CAPACITY);
        let last = Arc::new(Mutex::new(None));

        actor::spawn(actor::Actor {
            fonts: Arc::clone(&fonts),
            root_dir: config.root_dir,
            pixel_per_pt: f64::from(config.pixel_per_pt),
            cmd_rx,
            events_tx,
            events_rx: events_rx.clone(),
            last: Arc::clone(&last),
            package_cache_dirs: Arc::new(config.package_cache_dirs),
        });

        Ok(Self {
            cmd_tx,
            events_rx,
            last,
            fonts,
            next_submission: AtomicU64::new(0),
        })
    }

    /// Number of font files encountered during loading that could not be
    /// parsed and were skipped. Informational; never fatal.
    pub fn skipped_font_files(&self) -> usize {
        self.fonts.skipped_files
    }

    /// Every font family the compiler can resolve: the fonts embedded with
    /// typst-assets plus the system and user fonts discovered in the
    /// configured font directories. The names are exactly the family names
    /// Typst accepts in `#set text(font: "...")`, without duplicates.
    pub fn font_families(&self) -> Vec<String> {
        self.fonts
            .book
            .families()
            .map(|(family, _)| family.to_owned())
            .collect()
    }

    /// Update the main source file and wake the compile thread. Repeated
    /// submits merge: only the most recent source is compiled, and at most a
    /// handful of [`EngineEvent::Compiled`] events are produced per burst.
    pub fn submit(&self, source: String) -> u64 {
        self.submit_with_buffers(source, Vec::new())
    }

    /// [`Engine::submit`] with in-memory replacements for project files, as
    /// `(project-relative path, text)` pairs. A pinned-entry compile uses
    /// this so files imported by the entry reflect the live editor buffers
    /// instead of their last saved disk state; paths missing the leading
    /// slash are normalized. An empty list clears all replacements.
    pub fn submit_with_buffers(&self, source: String, buffers: Vec<(String, String)>) -> u64 {
        let submission = self.next_submission.fetch_add(1, Ordering::Relaxed) + 1;
        // `send` fails only when the engine thread is gone; the engine is
        // then inert and the error can be safely ignored.
        let _ = self.cmd_tx.send(actor::Cmd::Submit {
            source,
            buffers,
            submission,
        });
        submission
    }

    /// Update the root directory used to resolve relative resources such as
    /// includes and images. Pass `None` for an unsaved/untitled document.
    /// Takes effect on the next submitted source or blocking compile.
    pub fn set_root_dir(&self, root_dir: Option<std::path::PathBuf>) {
        let _ = self.cmd_tx.send(actor::Cmd::SetRoot { root_dir });
    }

    /// The bounded stream of compiled outputs. Multiple receivers share one
    /// queue: each event is delivered to exactly one of them.
    pub fn events(&self) -> Receiver<EngineEvent> {
        self.events_rx.clone()
    }

    /// Compile the newest submitted source and block until its output is
    /// ready. Guarantees a fresh compile (a new `version`), even when the
    /// source did not change since the last one. Returns
    /// [`EngineError::Timeout`] if no output arrives within `timeout`.
    pub fn compile_blocking(&self, timeout: Duration) -> Result<Arc<CompileOutput>, EngineError> {
        let (reply_tx, reply_rx) = crossbeam_channel::bounded(1);
        self.cmd_tx
            .send(actor::Cmd::Compile { reply: reply_tx })
            .map_err(|_| EngineError::ChannelClosed)?;
        match reply_rx.recv_timeout(timeout) {
            Ok(output) => Ok(output),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => Err(EngineError::Timeout),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err(EngineError::ChannelClosed)
            }
        }
    }

    /// Export the latest compiled document as PDF bytes. Compiles first when
    /// the pending source has not been compiled yet. Runs on the engine
    /// thread.
    pub fn export_pdf(&self, timeout: Duration) -> Result<Vec<u8>, EngineError> {
        let (reply_tx, reply_rx) = crossbeam_channel::bounded(1);
        self.cmd_tx
            .send(actor::Cmd::ExportPdf { reply: reply_tx })
            .map_err(|_| EngineError::ChannelClosed)?;
        match reply_rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => Err(EngineError::Timeout),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                Err(EngineError::ChannelClosed)
            }
        }
    }

    /// The most recent compiled output, if any compilation has finished.
    pub fn last_output(&self) -> Option<Arc<CompileOutput>> {
        self.last.lock().ok()?.clone()
    }

    // Shutdown: dropping `Engine` drops its command sender, the engine
    // thread's `recv` fails, and the thread exits on its own.
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile a source through a fresh engine and return the output.
    pub(crate) fn compile(source: &str) -> Arc<CompileOutput> {
        let engine = Engine::new(EngineConfig::default()).expect("engine creation");
        engine.submit(source.to_owned());
        engine
            .compile_blocking(Duration::from_secs(60))
            .expect("compile succeeds")
    }

    #[test]
    fn rejects_invalid_pixel_per_pt() {
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let error = Engine::new(EngineConfig {
                pixel_per_pt: bad,
                ..Default::default()
            })
            .expect_err("invalid config must be rejected");
            assert!(
                matches!(error, EngineError::InvalidConfig(_)),
                "unexpected error: {error:?}"
            );
        }
    }

    #[test]
    fn compile_output_snapshots_are_send_sync() {
        let output = compile("Hello");
        fn take<T: Send + Sync>(_: &T) {}
        take(&output);
    }

    #[test]
    fn font_families_lists_each_available_family_once() {
        let engine = Engine::new(EngineConfig::default()).expect("engine creation");
        let families = engine.font_families();
        assert!(
            families
                .iter()
                .any(|family| family.eq_ignore_ascii_case("Libertinus Serif")),
            "embedded fonts must be listed: {families:?}"
        );
        let mut unique = families.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(
            unique.len(),
            families.len(),
            "each family is listed once: {families:?}"
        );
    }

    #[test]
    fn submissions_are_monotonic_and_reported_in_output() {
        let engine = Engine::new(EngineConfig::default()).expect("engine creation");
        let first = engine.submit("First".to_owned());
        let first_output = engine
            .compile_blocking(Duration::from_secs(60))
            .expect("first compile");
        assert_eq!(first_output.submission, first);

        let second = engine.submit("Second".to_owned());
        assert!(second > first, "submission ids must increase");
        let second_output = engine
            .compile_blocking(Duration::from_secs(60))
            .expect("second compile");
        assert_eq!(second_output.submission, second);
    }
}
