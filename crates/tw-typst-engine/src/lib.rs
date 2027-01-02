//! In-process Typst engine for typst-writer.
//!
//! Owns a dedicated compile thread: compilation, page rendering with
//! `typst-render` and PDF export with `typst-pdf` all run on that one thread,
//! because typst's `comemo` memoization is thread-local and a world must not
//! be compiled concurrently. Jump queries exposed by [`CompileOutput`] are
//! the exception: they run on the calling thread against immutable snapshots
//! of the world and document taken by the compile that produced the output.
//! They never mutate compiler state, so calling `typst-ide` there is safe.
//!
//! Jump support is deliberately limited to the submitted entry source:
//! clicking a rendered page returns a byte range in that entry source (or
//! `None` for links, URL annotations and content that belongs to another
//! file), and a cursor offset in the entry source maps to a page point.
//! Cross-file jump targets are not resolved.
//!
//! The public API never panics: all failures surface as [`EngineError`] or
//! as diagnostics inside [`CompileOutput`].

mod actor;
mod config;
mod error;
mod output;
mod world;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};

pub use config::{EngineConfig, MAX_PIXEL_PER_PT, MIN_PIXEL_PER_PT};
pub use error::EngineError;
pub use output::{CompileOutput, Diagnostic, EngineEvent, PageImage, PagePoint, Severity};
pub use world::refresh_font_cache;

/// Options for [`Engine::submit_with_options`].
///
/// Both paths are applied together with the submitted source, so a compile
/// can never combine one document's source with another document's root or
/// entry location.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmitOptions {
    /// In-memory replacements for project files, as `(project-relative path,
    /// text)` pairs. See [`Engine::submit_with_buffers`] for the key rules.
    pub buffers: Vec<(String, String)>,
    /// Disk root used for this and all later compiles. `None` clears the
    /// root, so external files resolve as not found.
    pub root_dir: Option<PathBuf>,
    /// Entry location relative to `root_dir`, using either path separator.
    /// `None` places the entry at the root under the synthetic name.
    pub entry_path: Option<PathBuf>,
}

/// Compile-render-jump engine. `Send` (usable from the owning thread of the
/// app loop); all compiler state lives on the internal thread.
#[derive(Debug)]
pub struct Engine {
    cmd_tx: Sender<actor::Cmd>,
    events_rx: Receiver<EngineEvent>,
    last: Arc<Mutex<Option<Arc<CompileOutput>>>>,
    fonts: Arc<world::FontStore>,
    next_submission: AtomicU64,
    /// Serializes submission numbering with queueing. Without it two threads
    /// could number and enqueue in opposite orders, letting an older source
    /// overwrite a newer pending one.
    submit_lock: Mutex<()>,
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
    /// Drop the process-wide font cache so engines created afterwards
    /// rescan their font directories. Engines already created keep their
    /// snapshot. Alias of the free [`crate::refresh_font_cache`] function.
    pub fn refresh_font_cache() {
        crate::refresh_font_cache();
    }

    /// Create an engine: load fonts (cached per normalized directory list;
    /// call [`refresh_font_cache`] to make later engines rescan) and spawn
    /// the dedicated compile thread. Returns [`EngineError::InvalidConfig`]
    /// for an out-of-range `pixel_per_pt` or an `entry_path` outside the
    /// root, and [`EngineError::ThreadSpawn`] if the thread cannot start.
    pub fn new(config: EngineConfig) -> Result<Self, EngineError> {
        if !config.pixel_per_pt.is_finite()
            || !(MIN_PIXEL_PER_PT..=MAX_PIXEL_PER_PT).contains(&config.pixel_per_pt)
        {
            return Err(EngineError::InvalidConfig(format!(
                "pixel_per_pt must be within {MIN_PIXEL_PER_PT}..={MAX_PIXEL_PER_PT}, got {}",
                config.pixel_per_pt,
            )));
        }
        let main_id = world::entry_file_id(config.entry_path.as_deref())
            .map_err(EngineError::InvalidConfig)?;

        let fonts = world::load_fonts(&config.font_dirs);

        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<actor::Cmd>();
        let (events_tx, events_rx) =
            crossbeam_channel::bounded::<EngineEvent>(actor::EVENT_CAPACITY);
        let last = Arc::new(Mutex::new(None));

        actor::spawn(actor::Actor {
            fonts: Arc::clone(&fonts),
            root_dir: config.root_dir,
            entry_id: main_id,
            pixel_per_pt: f64::from(config.pixel_per_pt),
            cmd_rx,
            events_tx,
            events_rx: events_rx.clone(),
            last: Arc::clone(&last),
            package_cache_dirs: Arc::new(config.package_cache_dirs),
        })?;

        Ok(Self {
            cmd_tx,
            events_rx,
            last,
            fonts,
            next_submission: AtomicU64::new(0),
            submit_lock: Mutex::new(()),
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
    /// The root and entry location stay as they are; use
    /// [`Engine::submit_with_root`] or [`Engine::submit_with_options`] to
    /// change either atomically with the source.
    pub fn submit(&self, source: String) -> u64 {
        self.submit_with_buffers(source, Vec::new())
    }

    /// [`Engine::submit`] with in-memory replacements for project files, as
    /// `(project-relative path, text)` pairs. A pinned-entry compile uses
    /// this so files imported by the entry reflect the live editor buffers
    /// instead of their last saved disk state. Keys accept either path
    /// separator; `.` segments, `..` segments and a missing leading slash are
    /// normalized, and a key that escapes the project root is ignored. An
    /// empty list clears all replacements. The root and entry location stay
    /// as they are.
    pub fn submit_with_buffers(&self, source: String, buffers: Vec<(String, String)>) -> u64 {
        self.enqueue_submit(source, buffers, None, None)
    }

    /// [`Engine::submit_with_buffers`] with a new disk root applied in the
    /// same queue slot as the source. The previous root is replaced even
    /// when two submits coalesce, and the last submit in a burst is always
    /// compiled against the root it was submitted with. `None` clears the
    /// root. The entry location stays as configured.
    pub fn submit_with_root(
        &self,
        source: String,
        buffers: Vec<(String, String)>,
        root_dir: Option<PathBuf>,
    ) -> u64 {
        self.enqueue_submit(source, buffers, Some(root_dir), None)
    }

    /// Submit a source with its root and entry location as one atomic
    /// update. Returns [`EngineError::InvalidConfig`] when `entry_path`
    /// escapes the root or cannot name a project file; the submission is
    /// then not queued.
    pub fn submit_with_options(
        &self,
        source: String,
        options: SubmitOptions,
    ) -> Result<u64, EngineError> {
        let entry_id = match options.entry_path.as_deref() {
            Some(path) => {
                Some(world::entry_file_id(Some(path)).map_err(EngineError::InvalidConfig)?)
            }
            None => None,
        };
        Ok(self.enqueue_submit(
            source,
            options.buffers,
            Some(options.root_dir),
            Some(entry_id),
        ))
    }

    /// Number and enqueue one submit while holding the submission lock, so
    /// concurrent callers cannot interleave numbering and queueing.
    fn enqueue_submit(
        &self,
        source: String,
        buffers: Vec<(String, String)>,
        root_dir: Option<Option<PathBuf>>,
        entry_id: Option<Option<typst::syntax::FileId>>,
    ) -> u64 {
        let _guard = self
            .submit_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let submission = self.next_submission.fetch_add(1, Ordering::Relaxed) + 1;
        // `send` fails only when the engine thread is gone; the engine is
        // then inert and the error can be safely ignored.
        let _ = self.cmd_tx.send(actor::Cmd::Submit {
            source,
            buffers,
            submission,
            root_dir,
            entry_id,
        });
        submission
    }

    /// Update the root directory used to resolve relative resources such as
    /// includes and images. Pass `None` for an unsaved/untitled document.
    /// Takes effect on the next submitted source or blocking compile. Prefer
    /// [`Engine::submit_with_root`] for a document switch, which cannot
    /// apply the new root to a source submitted before it.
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
    /// [`EngineError::Timeout`] if no output arrives within `timeout`; the
    /// compile keeps running and the engine stays usable afterwards.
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

    /// Export the latest compiled document as PDF bytes. When a source, root
    /// or buffer change is still pending, it is compiled and published as a
    /// new [`EngineEvent::Compiled`] first. When nothing is pending, the
    /// latest output is encoded directly: no compile, no page re-render and
    /// no event, so the version and event stream do not move. Runs on the
    /// engine thread.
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
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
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
        for bad in [
            0.0,
            -1.0,
            f32::NAN,
            f32::INFINITY,
            MIN_PIXEL_PER_PT - 0.01,
            MAX_PIXEL_PER_PT + 0.01,
        ] {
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
    fn accepts_pixel_per_pt_bounds() {
        for good in [MIN_PIXEL_PER_PT, 2.0, MAX_PIXEL_PER_PT] {
            Engine::new(EngineConfig {
                pixel_per_pt: good,
                ..Default::default()
            })
            .unwrap_or_else(|error| panic!("{good} must be accepted: {error:?}"));
        }
    }

    #[test]
    fn rejects_an_entry_path_escaping_the_root() {
        let error = Engine::new(EngineConfig {
            entry_path: Some(PathBuf::from("../main.typ")),
            ..Default::default()
        })
        .expect_err("an entry outside the root is invalid");
        assert!(
            matches!(error, EngineError::InvalidConfig(_)),
            "unexpected error: {error:?}"
        );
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
