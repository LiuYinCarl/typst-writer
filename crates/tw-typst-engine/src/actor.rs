//! The dedicated compile thread.
//!
//! All `typst` / `typst-ide` / `typst-pdf` calls happen on this single
//! thread, which satisfies typst's thread-local `comemo` memoization model.
//! `Submit` requests are coalesced: at most one compilation runs per drain
//! cycle and it always uses the most recently submitted source.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, TrySendError};
use typst::diag::SourceResult;
use typst::utils::Scalar;
use typst_layout::PagedDocument;

use crate::EngineError;
use crate::output::{CompileOutput, EngineEvent, PageImage, convert_diagnostics};
use crate::world::{FontStore, TwWorld};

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

/// Spawn the compile thread; returns once the thread is running. The thread
/// exits on its own when all command senders are dropped.
pub(crate) fn spawn(actor: Actor) {
    let _ = std::thread::Builder::new()
        .name("tw-typst-engine".to_owned())
        .spawn(move || run(actor));
}

/// A queued compile request: submission token, entry source, and the shadow
/// buffers overlaying the entry's project files.
type PendingSubmit = (u64, String, Vec<(String, String)>);

fn run(actor: Actor) {
    let Actor {
        fonts,
        root_dir,
        pixel_per_pt,
        cmd_rx,
        events_tx,
        events_rx,
        last,
        package_cache_dirs,
    } = actor;

    let mut world = TwWorld::new(fonts, root_dir, package_cache_dirs, String::new());
    let mut pending: Option<PendingSubmit> = None;
    let mut pending_root: Option<Option<PathBuf>> = None;
    let mut waiters: Vec<Sender<Arc<CompileOutput>>> = Vec::new();
    let mut pdf_replies: Vec<Sender<Result<Vec<u8>, EngineError>>> = Vec::new();
    let mut version: u64 = 0;
    let mut current_submission: u64 = 0;

    let drain = |pending: &mut Option<PendingSubmit>,
                 pending_root: &mut Option<Option<PathBuf>>,
                 waiters: &mut Vec<Sender<Arc<CompileOutput>>>,
                 pdf_replies: &mut Vec<Sender<Result<Vec<u8>, EngineError>>>,
                 cmd: Cmd| {
        match cmd {
            Cmd::Submit {
                source,
                buffers,
                submission,
            } => *pending = Some((submission, source, buffers)),
            Cmd::SetRoot { root_dir } => *pending_root = Some(root_dir),
            Cmd::Compile { reply } => waiters.push(reply),
            Cmd::ExportPdf { reply } => pdf_replies.push(reply),
        }
    };

    while let Ok(cmd) = cmd_rx.recv() {
        drain(
            &mut pending,
            &mut pending_root,
            &mut waiters,
            &mut pdf_replies,
            cmd,
        );
        // Coalesce everything already queued: only the newest submit
        // survives; all waiters ride along on the single next compile.
        while let Ok(cmd) = cmd_rx.try_recv() {
            drain(
                &mut pending,
                &mut pending_root,
                &mut waiters,
                &mut pdf_replies,
                cmd,
            );
        }

        if let Some(root_dir) = pending_root.take() {
            world.set_root_dir(root_dir);
        }

        let has_source = pending.is_some();
        if let Some((submission, source, buffers)) = pending.take() {
            world.set_source(source);
            world.set_overrides(buffers.into_iter().collect());
            current_submission = submission;
        }

        // A root-only update has no new work to compile. Applying it lazily
        // on the next source submission avoids publishing a stale preview
        // between `set_root_dir` and the accompanying `submit`.
        if !has_source && waiters.is_empty() && pdf_replies.is_empty() {
            continue;
        }

        let output = Arc::new(compile_once(
            &world,
            pixel_per_pt,
            &mut version,
            current_submission,
        ));
        *last.lock().expect("engine last_output lock") = Some(Arc::clone(&output));
        publish(
            &events_tx,
            &events_rx,
            EngineEvent::Compiled(Arc::clone(&output)),
        );
        for reply in waiters.drain(..) {
            let _ = reply.try_send(Arc::clone(&output));
        }

        if !pdf_replies.is_empty() {
            let result = export_pdf(&output);
            for reply in pdf_replies.drain(..) {
                let _ = reply.try_send(result.clone());
            }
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
                rgba: pixmap.data().to_vec(),
                width_px: pixmap.width(),
                height_px: pixmap.height(),
                width_pt: page.frame.size().x.to_pt(),
                height_pt: page.frame.size().y.to_pt(),
            }
        })
        .collect()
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
}
