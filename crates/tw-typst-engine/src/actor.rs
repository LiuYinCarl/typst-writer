//! The dedicated compile thread.
//!
//! All `typst` compile / `typst-render` / `typst-pdf` calls happen on this
//! single thread, which satisfies typst's thread-local `comemo` memoization
//! model. (`typst-ide` jump queries run on the caller's thread against
//! immutable snapshots; see the crate docs.) `Submit` requests are coalesced:
//! at most one compilation runs per drain cycle and it always uses the most
//! recently submitted source together with the root and entry location that
//! were submitted with it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, TrySendError};
use typst::diag::SourceResult;
use typst::syntax::FileId;
use typst::utils::Scalar;
use typst_layout::PagedDocument;

use crate::EngineError;
use crate::output::{CompileOutput, EngineEvent, PageImage, convert_diagnostics};
use crate::world::{self, FontStore, TwWorld};

/// Bounded queue of events handed to consumers via [`crate::Engine::events`].
pub(crate) const EVENT_CAPACITY: usize = 16;

/// Hand an event to the consumers. The queue is bounded so a stalled
/// consumer cannot pile up outputs; when it is full anyway, the oldest
/// queued event gives way to the newest -- a preview must settle on the
/// latest compile, never stay on an older one for want of room. `rx` is the
/// actor's own copy of the consumer side, used only to drop that oldest
/// event.
fn publish<T>(tx: &Sender<T>, rx: &Receiver<T>, event: T) {
    if let Err(TrySendError::Full(event)) = tx.try_send(event) {
        let _ = rx.try_recv();
        let _ = tx.try_send(event);
    }
}

pub(crate) enum Cmd {
    /// Replace the main source. `buffers` are in-memory replacements for
    /// project files (virtual path, text), letting unsaved editor buffers
    /// take part in the compile. Multiple pending submits collapse into one
    /// compile of the newest source and its buffers.
    Submit {
        source: String,
        buffers: Vec<(String, String)>,
        submission: u64,
        /// `None` keeps the current root; `Some(root)` replaces it in the
        /// same queue slot, so the source and its root commit together.
        root_dir: Option<Option<PathBuf>>,
        /// `None` keeps the current entry location; `Some(id)` replaces it
        /// together with the source.
        entry_id: Option<Option<FileId>>,
    },
    /// Change the disk root used to resolve includes, images and other
    /// relative resources.
    SetRoot { root_dir: Option<PathBuf> },
    /// Compile the newest source and deliver the output to the requester(s)
    /// in addition to the regular event stream.
    Compile { reply: Sender<Arc<CompileOutput>> },
    /// Ensure a document exists (compiling if needed) and export it as PDF.
    ExportPdf {
        reply: Sender<Result<Vec<u8>, EngineError>>,
    },
}

pub(crate) struct Actor {
    pub fonts: Arc<FontStore>,
    pub root_dir: Option<PathBuf>,
    pub entry_id: FileId,
    pub pixel_per_pt: f64,
    pub cmd_rx: Receiver<Cmd>,
    pub events_tx: Sender<EngineEvent>,
    /// The actor's copy of the event queue's consumer side; only
    /// [`publish`] reads from it, to drop the oldest event when the queue
    /// is full.
    pub events_rx: Receiver<EngineEvent>,
    pub last: Arc<Mutex<Option<Arc<CompileOutput>>>>,
    pub package_cache_dirs: Arc<Vec<PathBuf>>,
}

/// Spawn the compile thread. Thread-creation failure is reported to the
/// caller instead of leaving an engine whose commands go nowhere. The thread
/// exits on its own when all command senders are dropped.
pub(crate) fn spawn(actor: Actor) -> Result<(), EngineError> {
    spawn_with(actor, |task| {
        std::thread::Builder::new()
            .name("tw-typst-engine".to_owned())
            .spawn(task)
            .map(|_handle| ())
    })
}

/// The injectable core of [`spawn`], so tests can exercise the failure path
/// without depending on the operating system refusing a real thread.
fn spawn_with(
    actor: Actor,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<()>,
) -> Result<(), EngineError> {
    let task: Box<dyn FnOnce() + Send + 'static> = Box::new(move || run(actor));
    spawn(task).map_err(|err| EngineError::ThreadSpawn(err.to_string()))
}

/// A queued compile request: submission token, entry source, the shadow
/// buffers overlaying the entry's project files, and the optional root and
/// entry update submitted with them.
type PendingSubmit = (
    u64,
    String,
    Vec<(String, String)>,
    Option<Option<PathBuf>>,
    Option<Option<FileId>>,
);

/// Editor-side commands coalesced between compiles: the newest pending
/// submit (and root change), plus the reply channels riding along on the
/// single next compile.
struct Inbox {
    pending: Option<PendingSubmit>,
    pending_root: Option<Option<PathBuf>>,
    /// Entry-location update carried by an earlier pending submit that was
    /// replaced by a newer one. The newer submit's own entry update, if any,
    /// is applied after this one.
    pending_entry: Option<Option<FileId>>,
    /// A root change received after the pending submit. It takes effect
    /// after that submit has been compiled, never before it.
    root_after_compile: Option<Option<PathBuf>>,
    waiters: Vec<Sender<Arc<CompileOutput>>>,
    pdf_replies: Vec<Sender<Result<Vec<u8>, EngineError>>>,
}

impl Inbox {
    /// Queue one command; a new submit replaces the previous pending one.
    fn drain(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Submit {
                source,
                buffers,
                submission,
                root_dir,
                entry_id,
            } => {
                // A replaced submit's root and entry updates already
                // happened even though its source is dropped: keep them as
                // pending state so the newer submit inherits them.
                if let Some((_old_submission, _old_source, _old_buffers, old_root, old_entry)) =
                    self.pending.take()
                {
                    if let Some(root) = old_root {
                        self.pending_root = Some(root);
                    }
                    if let Some(entry) = old_entry {
                        self.pending_entry = Some(entry);
                    }
                }
                // A separate root change queued between the old pending
                // submit and this one is newer than the old submit's root.
                if let Some(root) = self.root_after_compile.take() {
                    self.pending_root = Some(root);
                }
                self.pending = Some((submission, source, buffers, root_dir, entry_id));
            }
            Cmd::SetRoot { root_dir } => {
                if self.pending.is_some() {
                    self.root_after_compile = Some(root_dir);
                } else {
                    self.pending_root = Some(root_dir);
                }
            }
            Cmd::Compile { reply } => self.waiters.push(reply),
            Cmd::ExportPdf { reply } => self.pdf_replies.push(reply),
        }
    }
}

/// `Some(id)` selects a prepared entry id; `None` means the default
/// synthetic root-level entry, which gets a fresh unique id.
fn resolve_entry_id(entry_id: Option<FileId>) -> FileId {
    entry_id.unwrap_or_else(|| world::entry_file_id(None).expect("the default entry path is valid"))
}

fn run(actor: Actor) {
    let Actor {
        fonts,
        root_dir,
        entry_id,
        pixel_per_pt,
        cmd_rx,
        events_tx,
        events_rx,
        last,
        package_cache_dirs,
    } = actor;

    let mut world =
        TwWorld::new_with_entry_id(fonts, root_dir, package_cache_dirs, String::new(), entry_id);
    let mut inbox = Inbox {
        pending: None,
        pending_root: None,
        pending_entry: None,
        root_after_compile: None,
        waiters: Vec::new(),
        pdf_replies: Vec::new(),
    };
    let mut version: u64 = 0;
    let mut current_submission: u64 = 0;
    let mut latest: Option<Arc<CompileOutput>> = None;
    // True while the world holds source/root/entry changes that no compile
    // has consumed yet. `export_pdf` must compile when this is set (or when
    // no output exists) and otherwise reuses the latest output untouched.
    let mut dirty = false;

    while let Ok(cmd) = cmd_rx.recv() {
        inbox.drain(cmd);
        // Coalesce everything already queued: only the newest submit
        // survives; all waiters ride along on the single next compile.
        while let Ok(cmd) = cmd_rx.try_recv() {
            inbox.drain(cmd);
        }

        if let Some(root_dir) = inbox.pending_root.take() {
            world.set_root_dir(root_dir);
            dirty = true;
        }
        if let Some(entry_id) = inbox.pending_entry.take() {
            world.set_entry_id(resolve_entry_id(entry_id));
            dirty = true;
        }

        let pending = inbox.pending.take();
        let has_source = pending.is_some();
        if let Some((submission, source, buffers, root_dir, entry_id)) = pending {
            if let Some(root_dir) = root_dir {
                world.set_root_dir(root_dir);
            }
            if let Some(entry_id) = entry_id {
                world.set_entry_id(resolve_entry_id(entry_id));
            }
            world.set_source(source);
            world.set_overrides(buffers.into_iter().collect());
            current_submission = submission;
            dirty = true;
        }

        // A root-only update has no new work to compile. It stays dirty so
        // the next export or blocking compile picks it up, but it must not
        // publish a preview event by itself.
        if !has_source && inbox.waiters.is_empty() && inbox.pdf_replies.is_empty() {
            if let Some(root_dir) = inbox.root_after_compile.take() {
                world.set_root_dir(root_dir);
                dirty = true;
            }
            continue;
        }

        let must_compile = has_source || !inbox.waiters.is_empty() || dirty || latest.is_none();
        let output = if must_compile {
            let output = Arc::new(compile_once(
                &world,
                pixel_per_pt,
                &mut version,
                current_submission,
            ));
            *last.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&output));
            publish(
                &events_tx,
                &events_rx,
                EngineEvent::Compiled(Arc::clone(&output)),
            );
            latest = Some(Arc::clone(&output));
            dirty = false;
            output
        } else {
            // An export with nothing pending re-encodes the last output
            // directly: no compile, no render, no version bump, no event.
            latest
                .clone()
                .expect("latest output exists when no compile is needed")
        };

        for reply in inbox.waiters.drain(..) {
            let _ = reply.try_send(Arc::clone(&output));
        }

        if !inbox.pdf_replies.is_empty() {
            let result = export_pdf(&output);
            for reply in inbox.pdf_replies.drain(..) {
                let _ = reply.try_send(result.clone());
            }
        }

        if let Some(root_dir) = inbox.root_after_compile.take() {
            world.set_root_dir(root_dir);
            dirty = true;
        }
    }
}

/// Compile the current world source, render all pages, and collect
/// diagnostics. A failed compile yields an output with no pages and the
/// error diagnostics attached; `document` stays `None` in that case.
fn compile_once(
    world: &TwWorld,
    pixel_per_pt: f64,
    version: &mut u64,
    submission: u64,
) -> CompileOutput {
    *version += 1;
    let started = Instant::now();
    let warned = typst::compile::<PagedDocument>(&world);
    let compile_ms = started.elapsed().as_millis() as u64;

    let mut diagnostics = convert_diagnostics(world, warned.warnings.iter().cloned());
    if let SourceResult::Err(errors) = &warned.output {
        let errors = convert_diagnostics(world, errors.iter().cloned());
        diagnostics.splice(..0, errors);
    }

    let document = warned.output.ok().map(Arc::new);

    let pages = match &document {
        Some(doc) => render_pages(doc, pixel_per_pt),
        None => Vec::new(),
    };

    CompileOutput {
        version: *version,
        submission,
        pages,
        diagnostics,
        compile_ms,
        document,
        world: Arc::new(world.clone()),
        pixel_per_pt,
    }
}

fn render_pages(document: &PagedDocument, pixel_per_pt: f64) -> Vec<PageImage> {
    let options = typst_render::RenderOptions {
        pixel_per_pt: Scalar::new(pixel_per_pt),
        render_bleed: false,
    };
    document
        .pages()
        .iter()
        .map(|page| {
            let pixmap = typst_render::render(page, &options);
            PageImage {
                // tiny-skia hands back premultiplied RGBA; the public
                // PageImage contract is straight alpha so preview and PNG
                // consumers do not need to know the renderer's storage form.
                rgba: unpremultiply_rgba(pixmap.data()),
                width_px: pixmap.width(),
                height_px: pixmap.height(),
                width_pt: page.frame.size().x.to_pt(),
                height_pt: page.frame.size().y.to_pt(),
            }
        })
        .collect()
}

/// Convert premultiplied RGBA8 pixels (as stored by tiny-skia) to straight
/// alpha. Fully transparent pixels carry no colour; fully opaque pixels are
/// unchanged.
fn unpremultiply_rgba(premultiplied: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(premultiplied.len());
    let (pixels, tail) = premultiplied.as_chunks::<4>();
    for pixel in pixels {
        let alpha = pixel[3];
        if alpha == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if alpha == 255 {
            out.extend_from_slice(pixel);
        } else {
            let scale = |channel: u8| -> u8 {
                ((u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255)
                    as u8
            };
            out.push(scale(pixel[0]));
            out.push(scale(pixel[1]));
            out.push(scale(pixel[2]));
            out.push(alpha);
        }
    }
    // A malformed buffer (not a whole number of pixels) keeps its tail
    // bytes so the length invariant of the caller is not silently changed.
    out.extend_from_slice(tail);
    out
}

fn export_pdf(output: &CompileOutput) -> Result<Vec<u8>, EngineError> {
    let document = output.document.as_ref().ok_or(EngineError::NoOutput)?;
    typst_pdf::pdf(document, &typst_pdf::PdfOptions::default()).map_err(|errors| {
        let messages: Vec<String> = errors.iter().map(|diag| diag.message.to_string()).collect();
        EngineError::Pdf(messages.join("; "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stalled consumer must not make the preview settle on an older
    /// compile: once the queue is full, each new event displaces the oldest
    /// one, and the consumer still meets the events in order.
    #[test]
    fn a_full_queue_drops_its_oldest_event_for_the_newest() {
        let (tx, rx) = crossbeam_channel::bounded::<u64>(2);
        for version in 0..5 {
            publish(&tx, &rx, version);
        }
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![3, 4]);
        // With room again, nothing is dropped.
        for version in 5..7 {
            publish(&tx, &rx, version);
        }
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![5, 6]);
    }

    /// A consumer that went away is not an error: the event is dropped
    /// and the actor thread goes on.
    #[test]
    fn publishing_without_a_consumer_is_harmless() {
        let (tx, rx) = crossbeam_channel::bounded::<u64>(2);
        drop(rx);
        publish(&tx, &crossbeam_channel::bounded::<u64>(1).1, 1);
    }

    fn test_actor() -> Actor {
        let (_cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (events_tx, events_rx) = crossbeam_channel::bounded(EVENT_CAPACITY);
        Actor {
            fonts: crate::world::load_fonts(&[]),
            root_dir: None,
            entry_id: crate::world::entry_file_id(None).expect("default entry"),
            pixel_per_pt: 2.0,
            cmd_rx,
            events_tx,
            events_rx,
            last: Arc::new(Mutex::new(None)),
            package_cache_dirs: Arc::new(Vec::new()),
        }
    }

    #[test]
    fn inbox_coalesces_submits_and_keeps_every_reply() {
        let mut inbox = Inbox {
            pending: None,
            pending_root: None,
            pending_entry: None,
            root_after_compile: None,
            waiters: Vec::new(),
            pdf_replies: Vec::new(),
        };
        let (compile_tx, _compile_rx) = crossbeam_channel::bounded(1);
        let (pdf_tx, _pdf_rx) = crossbeam_channel::bounded(1);
        inbox.drain(Cmd::Submit {
            source: "old".to_owned(),
            buffers: Vec::new(),
            submission: 1,
            root_dir: None,
            entry_id: None,
        });
        inbox.drain(Cmd::Submit {
            source: "new".to_owned(),
            buffers: vec![("a.typ".to_owned(), "buffer".to_owned())],
            submission: 2,
            root_dir: Some(Some(PathBuf::from("/new-root"))),
            entry_id: None,
        });
        inbox.drain(Cmd::Compile { reply: compile_tx });
        inbox.drain(Cmd::ExportPdf { reply: pdf_tx });

        let pending = inbox.pending.as_ref().expect("a submit is pending");
        assert_eq!(pending.0, 2, "the newest submission token wins");
        assert_eq!(pending.1, "new", "the newest source wins");
        assert_eq!(pending.2.len(), 1, "the newest buffers travel with it");
        assert!(
            matches!(pending.3, Some(Some(ref root)) if root == &PathBuf::from("/new-root")),
            "the root travels atomically with its submit"
        );
        assert_eq!(inbox.waiters.len(), 1);
        assert_eq!(inbox.pdf_replies.len(), 1);
    }

    #[test]
    fn a_root_change_after_a_submit_waits_for_the_next_compile() {
        let mut inbox = Inbox {
            pending: None,
            pending_root: None,
            pending_entry: None,
            root_after_compile: None,
            waiters: Vec::new(),
            pdf_replies: Vec::new(),
        };
        let first_root = PathBuf::from("/first");
        let second_root = PathBuf::from("/second");

        inbox.drain(Cmd::SetRoot {
            root_dir: Some(first_root.clone()),
        });
        assert_eq!(inbox.pending_root, Some(Some(first_root.clone())));

        inbox.drain(Cmd::Submit {
            source: "first".to_owned(),
            buffers: Vec::new(),
            submission: 1,
            root_dir: None,
            entry_id: None,
        });
        inbox.drain(Cmd::SetRoot {
            root_dir: Some(second_root.clone()),
        });
        assert!(
            inbox.root_after_compile.is_some(),
            "the later root must not be applied before the pending submit"
        );

        // A newer submit replaces the pending one, and the root change that
        // sat between them becomes that submit's starting root.
        inbox.drain(Cmd::Submit {
            source: "second".to_owned(),
            buffers: Vec::new(),
            submission: 2,
            root_dir: None,
            entry_id: None,
        });
        assert_eq!(inbox.pending_root, Some(Some(second_root)));
        assert!(inbox.root_after_compile.is_none());
        assert_eq!(inbox.pending.as_ref().expect("pending").1, "second");
    }

    #[test]
    fn coalescing_keeps_root_and_entry_updates_from_dropped_submits() {
        let mut inbox = Inbox {
            pending: None,
            pending_root: None,
            pending_entry: None,
            root_after_compile: None,
            waiters: Vec::new(),
            pdf_replies: Vec::new(),
        };
        let first_root = PathBuf::from("/first");
        let entry = crate::world::entry_file_id(Some(std::path::Path::new("book/main.typ")))
            .expect("entry id");

        inbox.drain(Cmd::Submit {
            source: "old".to_owned(),
            buffers: Vec::new(),
            submission: 1,
            root_dir: Some(Some(first_root.clone())),
            entry_id: Some(Some(entry)),
        });
        // The newer submit changes neither root nor entry, but it replaces
        // the old source, not the updates that came with it.
        inbox.drain(Cmd::Submit {
            source: "new".to_owned(),
            buffers: Vec::new(),
            submission: 2,
            root_dir: None,
            entry_id: None,
        });
        assert_eq!(inbox.pending_root, Some(Some(first_root)));
        assert_eq!(inbox.pending_entry, Some(Some(entry)));
        let pending = inbox.pending.as_ref().expect("pending");
        assert_eq!(pending.1, "new");
        assert!(pending.3.is_none());
        assert!(pending.4.is_none());

        // A later SetRoot wins over the inherited root, and a newer submit
        // with its own root still wins over both.
        let second_root = PathBuf::from("/second");
        let third_root = PathBuf::from("/third");
        inbox.drain(Cmd::SetRoot {
            root_dir: Some(second_root.clone()),
        });
        inbox.drain(Cmd::Submit {
            source: "third".to_owned(),
            buffers: Vec::new(),
            submission: 3,
            root_dir: Some(Some(third_root.clone())),
            entry_id: None,
        });
        assert_eq!(inbox.pending_root, Some(Some(second_root)));
        let pending = inbox.pending.as_ref().expect("pending");
        assert!(matches!(pending.3, Some(Some(ref root)) if root == &third_root));
        assert_eq!(
            inbox.pending_entry,
            Some(Some(entry)),
            "the entry update is still inherited"
        );
    }

    #[test]
    fn thread_creation_failure_is_reported_as_an_error() {
        let error = spawn_with(test_actor(), |_task| {
            Err(std::io::Error::other("thread budget exhausted"))
        })
        .expect_err("a failed spawn must not be swallowed");
        match error {
            EngineError::ThreadSpawn(message) => {
                assert!(message.contains("thread budget exhausted"), "{message}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn premultiplied_pixels_become_straight_rgba() {
        // Half-transparent red is stored as (128, 0, 0, 128) by tiny-skia.
        assert_eq!(unpremultiply_rgba(&[128, 0, 0, 128]), vec![255, 0, 0, 128]);
        // Fully transparent pixels carry no colour.
        assert_eq!(unpremultiply_rgba(&[0, 0, 0, 0]), vec![0, 0, 0, 0]);
        // Opaque pixels pass through bit for bit.
        assert_eq!(
            unpremultiply_rgba(&[10, 20, 30, 255, 40, 50, 60, 255]),
            vec![10, 20, 30, 255, 40, 50, 60, 255]
        );
        // Quarter-transparent blue: 64 premultiplied becomes 255 straight.
        assert_eq!(unpremultiply_rgba(&[0, 0, 64, 64]), vec![0, 0, 255, 64]);
        // A truncated tail is preserved rather than dropped.
        assert_eq!(
            unpremultiply_rgba(&[128, 0, 0, 128, 7, 8]),
            vec![255, 0, 0, 128, 7, 8]
        );
    }
}
