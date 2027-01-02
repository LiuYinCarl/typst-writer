//! The main workspace: a unified title bar, the directory tree column
//! anchored to the window's far left edge, a split of editor and preview
//! panes each with a footer, the diagnostics panel and the status bar.
//!
//! [`WorkspaceView`] is the hub every feature module plugs into. Its core
//! state (the [`OpenDocument`] pool, the active/secondary pane pointers and
//! the engine/language-server pipelines) lives in this file; the panel and
//! overlay modules extend the same type from their own files with
//! `impl WorkspaceView` blocks — `preview.rs` (preview rendering and the
//! cursor/scroll follow), `tree_panel.rs` (directory tree), `title_bar.rs`,
//! `status_bar.rs`, `diagnostics_panel.rs` and `symbols_panel.rs`. Editing
//! commands operate on the focused pane's document; preview and diagnostics
//! follow the compile entry, which a pin can point away from the active tab.
//!
//! The pure text transforms these handlers apply live in the `tw-markup`
//! crate (`format`, `insert`, `outline`), which deliberately touches no GPUI
//! types. The group handlers — tabs, save, pins, split, the language-server
//! link, view switches — live in the `workspace/` submodules through the
//! same `impl WorkspaceView` pattern.
//!
//! State with invariants of its own is gathered into sub-structures rather
//! than loose fields: `Generation` (`workspace/generation.rs`) guards every
//! scheduled follow-up that a newer event may supersede; `LspLink`
//! (`workspace/lsp_link.rs`) owns the language-server connection together
//! with the start-attempt bookkeeping that keeps a superseded attempt from
//! acting; and `CompileArtifacts` (`workspace/compile_artifacts.rs`) holds
//! what a finished compile produced for a pinned entry whose tab is closed,
//! lending it to the entry accessors in the same borrowed shape an open
//! document does.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, DragMoveEvent, ElementId, Entity, EventEmitter,
    Focusable as _, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, PromptButton, PromptLevel, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_base::motion::{Presence, Transition};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, EditorState, InputEvent, InputState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::text::TextViewState;
use gpui_component::{
    ActiveTheme, Selectable as _, Sizable as _, WindowExt as _, h_flex, h_resizable,
    resizable_panel, v_flex,
};
use tw_symbols::SymbolCatalog;
use tw_text::DocStats;
use tw_typst_engine::{Engine, EngineError, EngineEvent, Severity};

use crate::bridge;
use crate::controls::{
    FOOTER_HEIGHT, PANEL_HEADER_HEIGHT, SMALL_TEXT, pane_footer, pane_hide_button,
    with_zoom_gestures, zoom_stepper,
};
use crate::diagnostics_panel::DiagEntry;
use crate::settings::{self, PreviewSide, Settings};
use crate::title_bar::document_title;
use crate::{
    About, AlignCenter, AlignLeft, AlignRight, BlockMath, Blockquote, BulletList, ClearFormatting,
    ClearRecentFiles, Close, CodeBlock, CursorBack, CursorForward, ExportPdf, ExportPng, Find,
    FontFamily, GotoLine, GotoOutline, Heading1, Heading2, Heading3, HeadingDemote, HeadingPromote,
    InlineMath, InsertHorizontalRule, InsertImage, InsertLink, InsertOutline, InsertTable, New,
    NewFromTemplate, Open, OpenRecent, OpenTypstDocs, OrderedList, PinPreviewEntry, PinTreeRoot,
    Quit, RefreshPreview, Replace, RevealInFinder, Save, SaveAs, SetThemeDark, SetThemeLight,
    SetThemeSystem, SplitHorizontal, SplitVertical, TextColor, ToggleAutoSave, ToggleBold,
    ToggleDiagnostics, ToggleEditorPane, ToggleHighlight, ToggleItalic, ToggleLineNumbers,
    ToggleLivePreview, TogglePreviewPane, TogglePreviewSide, ToggleScrollSync, ToggleSoftWrap,
    ToggleSplit, ToggleStrike, ToggleSymbols, ToggleTree, ToggleUnderline, UnpinPreviewEntry,
    UnpinTreeRoot, ViewSwitches, ZoomIn, ZoomOut, ZoomReset,
};
use tw_markup::outline::OutlineEntry;

mod actions_assembly;
mod compile_artifacts;
mod cursor_history;
mod dialogs;
mod documents;
mod export;
mod external_change;
mod file_ops;
pub(crate) mod generation;
pub(crate) mod image_assets;
pub(crate) use compile_artifacts::{CompileArtifacts, Compiled};
pub(crate) use file_ops::{TrashFn, TreeNaming};
pub(crate) use generation::Generation;
mod lsp;
mod lsp_link;
mod pane_flip;
mod pane_visibility;
mod pickers;
mod pins;
mod save;
mod split;
mod tab_drag;
mod view_switches;

#[cfg(test)]
use self::cursor_history::CURSOR_HISTORY_LIMIT;
use self::cursor_history::CursorHistory;
use self::external_change::DiskSnapshot;
pub use self::external_change::EXTERNAL_CHANGE_POLL;
#[cfg(test)]
use self::external_change::{disk_differs, snapshot_differs};
// Test seam for the language-server startup (see the function's docs).
pub use self::lsp::set_lsp_server_command_for_testing;
pub(crate) use self::lsp_link::LspLink;
pub(crate) use self::pane_flip::{
    PaneSlot, draggable_preview_footer, pane_flip_drop_target, pane_flip_highlight,
};
use self::tab_drag::{draggable_tab, drop_target_pane, tab_drag_highlight};

/// Document shown for a new/empty workspace.
pub const DEFAULT_DOC: &str = r#"#set page(width: 600pt, height: 848.5pt, margin: 2cm)
= 你好，typst-writer

这是一个 *Typst* 编辑器，左边写源码，右边实时预览。

== 数学公式

行内公式 $alpha + beta = gamma$，独立公式：

$ integral_0^oo e^(-x^2) dif x = sqrt(pi)/2 $

== 列表与代码

- 支持 #emph[斜体]、#strong[粗体] 和 `等宽代码`
- 双向跳转：点击预览中的文字，光标会跳到源码对应位置

```rust
fn main() {
    println!("Hello, Typst!");
}
```

== 符号面板

点工具栏的“符号”按钮，可搜索并插入 α、β、∑、∫ 等符号。

#table(
  columns: 3,
  [功能], [状态], [快捷键],
  [实时预览], [已实现], [自动],
  [PDF 导出], [已实现], [菜单栏],
)"#;

/// How long typing waits before triggering a compile / LSP sync.
///
/// `pub(crate)` so the preview module can assert the debounce ordering its
/// follow logic depends on; see `preview::tests::debounce_ordering_holds`.
pub(crate) const COMPILE_DEBOUNCE: Duration = Duration::from_millis(150);

/// How long the document must stay idle after an edit before auto-save
/// writes it back. Every keystroke restarts the wait.
const AUTO_SAVE_IDLE: Duration = Duration::from_secs(3);

/// How long the「已自动保存」note stays up in the status bar.
const AUTO_SAVE_NOTE: Duration = Duration::from_millis(1500);
/// How long a non-compile command notice remains visible.
const COMMAND_NOTICE_DURATION: Duration = Duration::from_secs(4);
/// Coalesce continuous zoom gestures before persisting settings.
const SETTINGS_SAVE_DEBOUNCE: Duration = Duration::from_millis(200);

/// Compile status shown in the status bar and the preview footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileStatus {
    Compiling,
    Ok(u64),
    Failed(String),
}

/// What kind of source a document holds, decided by its file extension.
/// The kind picks the editor's syntax, the outline parser, the preview
/// renderer and which pipelines (engine, language server) take part at
/// all; untitled and unknown extensions are Typst, the format the app
/// centers on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocumentKind {
    Typst,
    Markdown,
}

/// Cached text behind the Markdown preview, keyed to the entry path and
/// either the open editor's edit version or the detached file's disk
/// snapshot. The preview asks for the text only when this stamp changes.
pub(crate) struct MarkdownPreviewCache {
    path: PathBuf,
    stamp: MarkdownPreviewStamp,
    text: String,
}

/// The detached pinned file's text as last read, with the disk snapshot it
/// was read under. Compiling the pinned entry (which happens on edits of any
/// shadowed tab) reuses this instead of reading the file again on the UI
/// thread until the file's stat changes.
struct PinnedTextCache {
    path: PathBuf,
    snapshot: Option<DiskSnapshot>,
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkdownPreviewStamp {
    Open { id: u64, changed_version: u64 },
    Detached(Option<DiskSnapshot>),
}

/// Which slot a pending compile belongs to: an open document (by stable id)
/// or the detached pinned entry compiling from disk. A compile result is
/// only allowed to land in the slot it was submitted for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EntryTarget {
    Document(u64),
    DetachedPin(PathBuf),
}

/// Source, shadow buffers, root and entry location of one compile request,
/// read together so they reach the engine as one atomic submission.
struct EntryCompileInputs {
    text: String,
    buffers: Vec<(String, String)>,
    root: Option<PathBuf>,
    entry_path: Option<PathBuf>,
}

/// Per-document write bookkeeping shared between the UI thread and the
/// background write tasks. Every write reserves the newest sequence number
/// for its document; a write whose sequence has been superseded either never
/// starts (it checks before touching the disk) or has already finished while
/// the newer write waited for the document's lock. In-flight writes are
/// tracked so the external-change poll can skip a document whose disk state
/// is about to change because of the app's own write.
#[derive(Clone)]
pub(crate) struct WriteGate {
    inner: Arc<Mutex<WriteGateState>>,
}

#[derive(Default)]
struct WriteGateState {
    latest: HashMap<u64, u64>,
    in_flight: HashMap<u64, usize>,
    locks: HashMap<u64, Arc<Mutex<()>>>,
}

impl WriteGate {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(WriteGateState::default())),
        }
    }

    /// The per-document write lock, created on first use and shared by every
    /// writer of that document.
    pub(crate) fn lock_for(&self, id: u64) -> Arc<Mutex<()>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .locks
            .entry(id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// Claim sequence `seq` as the newest write of `id` and count it as in
    /// flight until [`Self::finish`] is called.
    pub(crate) fn reserve(&self, id: u64, seq: u64) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.latest.insert(id, seq);
        *state.in_flight.entry(id).or_insert(0) += 1;
    }

    /// Invalidate every write claimed so far without counting a new one: used
    /// when the document's path or contents change outside a save, so an old
    /// autosave still in flight may not write the old text or path.
    pub(crate) fn supersede(&self, id: u64, seq: u64) {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .latest
            .insert(id, seq);
    }

    /// Whether `seq` is still the newest claimed write of `id`.
    pub(crate) fn is_latest(&self, id: u64, seq: u64) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .latest
            .get(&id)
            == Some(&seq)
    }

    /// A write of `id` finished (successfully, with an error, or skipped).
    pub(crate) fn finish(&self, id: u64) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(count) = state.in_flight.get_mut(&id) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            state.in_flight.remove(&id);
        }
    }

    /// Whether a write of `id` is currently in flight.
    pub(crate) fn has_in_flight(&self, id: u64) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .in_flight
            .get(&id)
            .is_some_and(|count| *count > 0)
    }
}

/// Write `text` to `path` only when `seq` is still the newest claimed write
/// of document `id`. The per-document lock serializes concurrent writes, so
/// once a newer write has been claimed an older one either skips or finishes
/// before the newer one starts.
pub(crate) fn write_if_latest(
    gate: &WriteGate,
    id: u64,
    seq: u64,
    path: PathBuf,
    text: String,
) -> Result<bool, String> {
    let lock = gate.lock_for(id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !gate.is_latest(id, seq) {
        return Ok(false);
    }
    write_document_atomic(&path, &text)
        .map(|_| true)
        .map_err(|error| error.to_string())
}

impl DocumentKind {
    /// The kind of a document at `path`: `.md` / `.markdown` (case
    /// insensitive) is Markdown, everything else Typst.
    pub(crate) fn of(path: Option<&Path>) -> Self {
        match path.and_then(Path::extension).and_then(|e| e.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") => {
                Self::Markdown
            }
            _ => Self::Typst,
        }
    }

    /// The highlighter language name the editor resolves this kind by.
    pub(crate) fn language(self) -> &'static str {
        match self {
            Self::Typst => "typst",
            Self::Markdown => "markdown",
        }
    }
}

/// Headings of a document, parsed by its kind: the Typst `=` markers or
/// the Markdown `#` ones, as the same [`OutlineEntry`] shape either way.
fn outline_for(kind: DocumentKind, text: &str) -> Vec<OutlineEntry> {
    match kind {
        DocumentKind::Typst => tw_markup::outline::outline(text),
        DocumentKind::Markdown => tw_markup::markdown_outline::markdown_outline(text),
    }
}

/// Which name a confirmed image copy lands under: the plain name (a fresh
/// destination or an overwrite the user accepted) or the next free
/// numbered name (the rename answer).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ImageCopyMode {
    Plain,
    Renamed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeKind {
    Info,
    Error,
}

#[derive(Clone, Debug)]
pub(crate) struct CommandNotice {
    pub kind: NoticeKind,
    pub message: String,
    pub until: Instant,
}

/// Error and warning counts behind the diagnostics toolbar badge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiagnosticCounts {
    pub errors: usize,
    pub warns: usize,
}

impl DiagnosticCounts {
    /// Count one diagnostic of the given protocol severity (error and
    /// warning show in the badge; anything else is not counted).
    pub fn add(&mut self, severity: lsp_types::DiagnosticSeverity) {
        match severity {
            lsp_types::DiagnosticSeverity::ERROR => self.errors += 1,
            lsp_types::DiagnosticSeverity::WARNING => self.warns += 1,
            _ => {}
        }
    }

    /// Total of the problems the badge reports.
    pub fn total(self) -> usize {
        self.errors + self.warns
    }
}

/// Which editor group owns the keyboard and the entry-following surfaces.
/// The split view starts closed, where the primary group answers
/// everything; opening the split adds a secondary group whose pointer is
/// described by [`WorkspaceView::secondary_active`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneFocus {
    Primary,
    Secondary,
}

/// Which surface is being moved onto a document, deciding which cursor label
/// and which compile contract the shared entry path applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocumentEntry {
    /// The left group's tab came forward: always compile the entry once.
    Primary,
    /// The right group's tab came forward: compile only while no pin holds.
    Secondary,
    /// A pin/focus change re-entered the same document.
    Refocus,
}

/// Which pane a zoom command applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZoomTarget {
    Editor,
    Preview,
}

impl ZoomTarget {
    /// The pane that owns zoom commands: the editor while it has focus,
    /// otherwise the preview.
    pub fn for_focus(editor_focused: bool) -> Self {
        if editor_focused {
            Self::Editor
        } else {
            Self::Preview
        }
    }
}

/// A file or app action waiting behind the unsaved-changes confirmation.
/// Opening and creating no longer queue here: they land in a fresh tab and
/// cannot lose the active document's edits, so only closing and quitting --
/// the paths that actually discard state -- go through the guard.
#[derive(Clone, Debug)]
enum PendingFileAction {
    /// Close the tab with this id, identified because the document list can
    /// not shift while the confirmation prompt is up.
    CloseDocument(u64),
    Quit,
}

/// Confirmation mark left on a freshly inserted symbol tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InsertedSymbol {
    pub(crate) path: String,
    pub(crate) until: Instant,
}

/// Duration of the outline panel's slide in and out.
const OUTLINE_MOTION: Duration = Duration::from_millis(220);
/// Width of the outline panel.
const OUTLINE_WIDTH: f32 = 240.0;

/// One open document behind a tab: its own editor state (rope buffer plus
/// undo history), save state, language-server entry and the pipeline
/// artifacts (compiled pages, diagnostics, outline) the panes display.
/// Everything the editor, preview and status surfaces show belongs to the
/// active entry of the workspace's document list.
pub(crate) struct OpenDocument {
    /// Stable identity across list mutations, so async confirmations can
    /// name a tab without holding an index.
    pub id: u64,
    /// Whether this tab holds Typst or Markdown source, decided from the
    /// file extension at open time and recomputed when the path changes.
    pub kind: DocumentKind,
    /// Editor state: the rope buffer and undo history of this document.
    pub editor: Entity<EditorState>,
    /// Whether this tab shows the line-number gutter. Per-tab view state:
    /// a new tab seeds it from the remembered per-path override (or the
    /// global default when none exists), and switching tabs re-applies it
    /// to the tab's editor.
    pub line_numbers: bool,
    /// Whether long lines wrap at the pane width in this tab. Per-tab
    /// view state like [`Self::line_numbers`].
    pub soft_wrap: bool,
    /// Absolute path of the backing file; `None` while untitled.
    pub file_path: Option<PathBuf>,
    /// Ordinal among untitled documents, for the tab label; `None` once the
    /// document has a path.
    pub untitled_ordinal: Option<usize>,
    /// URI the language server knows this document by. Untitled documents
    /// get a synthetic per-tab URI so the server can tell them apart.
    pub lsp_uri: String,
    /// Whether `didOpen` has been sent for [`Self::lsp_uri`] without a
    /// balancing `didClose`.
    pub lsp_open: bool,
    /// Whether the text differs from what was last loaded or saved.
    pub dirty: bool,
    /// Digest of the text as last loaded or saved.
    pub saved_digest: Option<u64>,
    /// Disk state the file was last opened, saved or reloaded against;
    /// `None` while untitled. The external-change notice compares fresh
    /// stats against it.
    pub disk_snapshot: Option<DiskSnapshot>,
    /// Whether the backing file changed on disk since [`Self::disk_snapshot`]
    /// was taken, i.e. another program wrote it. Sticky once noticed: only
    /// reload,「保留我的版本」or an explicit save resolves it.
    pub external_changed: bool,
    /// Monotonic edit counter versioning LSP updates and debounce timers.
    pub changed_version: u64,
    /// Version of the newest compile output delivered for this document.
    pub compiled_version: u64,
    pub stats: tw_text::DocStats,
    pub engine_diagnostics: Vec<tw_typst_engine::Diagnostic>,
    pub lsp_diagnostics: Vec<DiagEntry>,
    pub last_output: Option<Arc<tw_typst_engine::CompileOutput>>,
    pub compile_status: CompileStatus,
    /// Last rendered pages of this document; switching tabs shows them
    /// again until the fresh compile lands.
    pub pages: Vec<Arc<gpui::RenderImage>>,
    pub page_sizes: Vec<(f64, f64)>,
    /// Heading entries the outline panel lists for this document.
    pub outline_entries: Vec<OutlineEntry>,
    /// Where the cursor came from, for the back/forward commands.
    pub cursor_history: CursorHistory,
    /// Sequence number of the newest write this document claimed (or that
    /// was reserved to supersede an older one). Completion handlers only
    /// settle a write whose sequence is still the document's newest.
    pub write_seq: u64,
}

impl WorkspaceView {
    /// The focused document's current text snapshot (the agent `text`
    /// command's read side).
    pub(crate) fn focused_text(&self, cx: &App) -> String {
        self.focus_doc().editor_text(cx)
    }
}

impl OpenDocument {
    /// A fresh document behind tab `id`: per-tab view switches seeded as
    /// given, a clean save state against `disk_snapshot`, empty pipeline
    /// artifacts and an outline derived from `text`. The language-server
    /// entry starts closed; `didOpen` rides with the first sync.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        id: u64,
        kind: DocumentKind,
        editor: Entity<EditorState>,
        line_numbers: bool,
        soft_wrap: bool,
        file_path: Option<PathBuf>,
        untitled_ordinal: Option<usize>,
        lsp_uri: String,
        disk_snapshot: Option<DiskSnapshot>,
        text: &str,
    ) -> Self {
        Self {
            id,
            kind,
            editor,
            line_numbers,
            soft_wrap,
            file_path,
            untitled_ordinal,
            lsp_uri,
            lsp_open: false,
            dirty: false,
            saved_digest: Some(digest(text)),
            disk_snapshot,
            external_changed: false,
            changed_version: tw_lsp::INITIAL_DOCUMENT_VERSION as u64,
            compiled_version: 0,
            stats: DocStats::of_str(text),
            engine_diagnostics: Vec::new(),
            lsp_diagnostics: Vec::new(),
            last_output: None,
            compile_status: CompileStatus::Compiling,
            pages: Vec::new(),
            page_sizes: Vec::new(),
            outline_entries: outline_for(kind, text),
            cursor_history: CursorHistory::default(),
            write_seq: 0,
        }
    }

    /// Reset everything but the tab identity (id, editor entity and per-tab
    /// view switches) for a document replaced in place: save state and
    /// pipeline artifacts go back to a fresh document over `text`. The
    /// editor's value is set by the caller, which owns the window.
    pub(crate) fn reset_for_replacement(
        &mut self,
        text: &str,
        file_path: Option<PathBuf>,
        untitled_ordinal: Option<usize>,
        untitled_uri: Option<String>,
        disk_snapshot: Option<DiskSnapshot>,
    ) {
        self.file_path = file_path;
        self.kind = DocumentKind::of(self.file_path.as_deref());
        self.disk_snapshot = disk_snapshot;
        self.external_changed = false;
        self.untitled_ordinal = untitled_ordinal;
        if self.file_path.is_none() {
            self.lsp_uri = untitled_uri.expect("an untitled replacement carries a URI");
        }
        self.stats = DocStats::of_str(text);
        self.saved_digest = Some(digest(text));
        self.dirty = false;
        self.engine_diagnostics.clear();
        self.lsp_diagnostics.clear();
        self.last_output = None;
        self.compiled_version = 0;
        self.pages.clear();
        self.page_sizes.clear();
        // A fresh document invalidates both the outline and the places
        // the cursor history points at.
        self.outline_entries = outline_for(self.kind, text);
        self.cursor_history = CursorHistory::default();
        self.compile_status = CompileStatus::Compiling;
        self.write_seq = 0;
    }

    /// The document's current text snapshot.
    pub(crate) fn editor_text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }
}

/// Synthetic URI for the `n`-th untitled document. Unique per tab so the
/// language server never merges two untitled editors.
fn untitled_uri(n: usize) -> String {
    format!("file:///untitled-{n}.typ")
}

/// Tab label of one document: the file name, or a numbered placeholder
/// while untitled.
pub(crate) fn tab_label(doc: &OpenDocument) -> String {
    match doc.file_path.as_deref() {
        Some(path) => document_title(Some(path)),
        None => format!(
            "{}-{}",
            crate::title_bar::UNTITLED_NAME.trim_end_matches(".typ"),
            doc.untitled_ordinal.unwrap_or(0)
        ),
    }
}

/// Line and column of the editor caret, shown in an editor footer. A view
/// of its own, so moving the caret redraws this label and not the workspace.
/// Each editor group carries its own instance bound to its own document.
pub struct CursorStatus {
    /// Debug selector distinguishing the groups' labels in tests.
    selector: &'static str,
    editor: Entity<EditorState>,
    _subscription: Subscription,
}

impl CursorStatus {
    fn new(editor: Entity<EditorState>, selector: &'static str, cx: &mut Context<Self>) -> Self {
        // The editor reports every caret move, so observing it keeps the
        // label current without the workspace re-rendering.
        let subscription = cx.observe(&editor, |_, _, cx| cx.notify());
        Self {
            selector,
            editor,
            _subscription: subscription,
        }
    }

    /// Follow a different editor: the label observes the document that is
    /// currently on screen.
    fn set_editor(&mut self, editor: Entity<EditorState>, cx: &mut Context<Self>) {
        self._subscription = cx.observe(&editor, |_, _, cx| cx.notify());
        self.editor = editor;
        cx.notify();
    }

    /// The label as currently rendered, exposed for UI verification.
    #[doc(hidden)]
    pub fn label_for_testing(&self, cx: &App) -> String {
        let position = self.editor.read(cx).cursor_position();
        cursor_label(position.line, position.character)
    }
}

impl Render for CursorStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let position = self.editor.read(cx).cursor_position();
        let selector = self.selector;
        div()
            .debug_selector(move || selector.into())
            .child(SharedString::from(cursor_label(
                position.line,
                position.character,
            )))
    }
}

/// The caret position as "行 3，列 7", counting from one.
pub fn cursor_label(line: u32, character: u32) -> String {
    format!(
        "行 {}，列 {}",
        line.saturating_add(1),
        character.saturating_add(1)
    )
}

pub struct WorkspaceView {
    /// Every open document, one per tab; the active entry answers all
    /// document-scoped accessors.
    pub(crate) documents: Vec<OpenDocument>,
    /// Index into [`Self::documents`] of the tab on screen.
    pub(crate) active: usize,
    /// Whether the editor is split into two groups. The
    /// secondary group is window-session state like the pin: it names
    /// documents of one editing session, and restoring it across launches
    /// would point at tabs that no longer exist. The groups' arrangement
    /// follows the persisted `split_vertical` setting.
    pub(crate) split_open: bool,
    /// Index into [`Self::documents`] of the tab the secondary (right)
    /// group shows; `None` while the split is closed or while the group
    /// has no document of its own to show (its empty placeholder). The
    /// document pool is shared: both groups draw from
    /// [`Self::documents`], and while the split is open the two pointers
    /// never name the same document, since one editor state must not be
    /// mounted twice in one window.
    pub(crate) secondary_active: Option<usize>,
    /// Which group owns the keyboard and the entry-following surfaces.
    pub(crate) focused_pane: PaneFocus,
    /// In-flight tab drag between the two groups, `None` while no gesture
    /// is running. See [`tab_drag::TabDragMove`].
    pub(crate) tab_drag: Option<tab_drag::TabDragMove>,
    /// In-flight preview footer drag that flips the preview's side, `None`
    /// while no gesture is running. See [`pane_flip::PaneFlipDrag`].
    pub(crate) pane_flip: Option<pane_flip::PaneFlipDrag>,
    /// In-flight preview pan gesture, `None` while no press is anchored on
    /// the preview scroll area. See
    /// [`crate::preview::PreviewPanDrag`].
    pub(crate) preview_pan: Option<crate::preview::PreviewPanDrag>,
    /// How many untitled documents have been created; mints unique
    /// synthetic URIs and tab labels.
    untitled_count: usize,
    /// Last id handed out by [`Self::open_document_tab`].
    next_document_id: u64,
    /// The layout quadruple the resizable group's persisted slot sizes were
    /// last derived for (preview side, split direction, both pane
    /// visibilities). A change clears the group's keyed state: its pixel
    /// sizes describe the previous axis/side and would stop the slots from
    /// tiling the container.
    split_layout_key: Option<(settings::PreviewSide, bool, bool, bool)>,
    pub(crate) cursor_status: Entity<CursorStatus>,
    /// The secondary group's own cursor label: it observes the document the
    /// right group shows, independent of [`Self::cursor_status`], which
    /// follows the left group. The global status bar keeps reporting the
    /// focused group's document.
    pub(crate) secondary_cursor_status: Entity<CursorStatus>,
    pub(crate) symbol_query: Entity<InputState>,
    pub(crate) engine: Arc<Engine>,
    /// The language-server link: the live connection plus the start-attempt
    /// bookkeeping (attempt tokens, reconnect budget, exit races). Every
    /// transition goes through its methods; see [`lsp_link::LspLink`].
    pub(crate) lsp_link: LspLink,
    pub(crate) preview_width: Arc<Mutex<Option<gpui::Pixels>>>,
    pub(crate) page_bounds: Arc<Mutex<Vec<Option<gpui::Bounds<Pixels>>>>>,
    /// Scroll state of the preview viewport; the cursor follow drives it
    /// programmatically while wheel and gesture scrolling keep working
    /// through the same offset.
    pub(crate) preview_scroll: gpui::ScrollHandle,
    /// Cursor byte the last preview follow attempted, so an unchanged caret
    /// never re-triggers the scroll.
    pub(crate) synced_cursor_byte: Option<usize>,
    /// Cursor byte the pending follow was scheduled for. Editor
    /// notifications that leave the caret where it is (semantic-token
    /// refreshes, highlight re-applies) must not re-arm the debounce past
    /// the caret move the user actually made.
    pub(crate) scheduled_cursor_byte: Option<usize>,
    /// Bumped on every observed caret move; the debounce timer only acts
    /// when its captured version is still the newest one.
    pub(crate) scroll_sync_version: Generation,
    /// Bumped on every observed preview wheel scroll; the reverse follow's
    /// debounce timer only acts when its captured version is still the
    /// newest one.
    pub(crate) reverse_scroll_version: Generation,
    /// Preview scroll offset when the current wheel burst started, so a
    /// burst that never moved the viewport (wheeling at a scroll edge, a
    /// horizontal swipe) does not scroll the editor when its debounce fires.
    pub(crate) reverse_scroll_baseline_y: f64,
    pub(crate) settings: Settings,
    pub(crate) settings_path: Option<PathBuf>,
    /// Focus handle of the workspace root. It takes the keyboard whenever
    /// the editor pane hides (its focused editor unmounts with the pane), so
    /// window-dispatched actions -- the view menu above all -- keep a
    /// dispatch path through the workspace's own handlers instead of dying
    /// on a focus handle that is no longer in the rendered frame.
    pub(crate) workspace_focus: gpui::FocusHandle,
    /// Whether a press on the title bar's drag stretch armed a window move
    /// (see [`crate::title_bar`]): cleared on release or once the move
    /// starts, so only a real press-drag on the title moves the window.
    pub(crate) titlebar_drag_ready: bool,
    settings_save_generation: Generation,
    pub(crate) catalog: SymbolCatalog,
    pub(crate) usage: tw_symbols::UsageStore,
    pub(crate) usage_path: Option<PathBuf>,
    pub(crate) selected_category: Option<tw_symbols::Category>,
    pub(crate) inserted_symbol: Option<InsertedSymbol>,
    inserted_symbol_generation: Generation,
    pub(crate) command_notice: Option<CommandNotice>,
    command_notice_generation: Generation,
    /// Until-instant while the「已自动保存」note is showing in the status
    /// bar, cleared by its own timer.
    pub(crate) auto_saved_note_until: Option<Instant>,
    /// Mounted「新建自模板」picker, `None` while closed.
    pub(crate) template_picker: Option<Entity<crate::template_dialog::TemplatePicker>>,
    /// Mounted「文字颜色」palette, `None` while closed.
    pub(crate) color_palette: Option<Entity<crate::color_palette::ColorPaletteOverlay>>,
    /// Mounted「字体」picker, `None` while closed.
    pub(crate) font_picker: Option<Entity<crate::font_picker::FontPickerOverlay>>,
    /// Mounted「跳转到行」dialog, `None` while closed.
    pub(crate) goto_dialog: Option<Entity<crate::goto_dialog::GotoDialog>>,
    /// Mounted「插入链接」dialog, `None` while closed.
    pub(crate) link_dialog: Option<Entity<crate::link_dialog::LinkDialog>>,
    /// Mounted「插入表格」dialog, `None` while closed.
    pub(crate) table_dialog: Option<Entity<crate::table_dialog::TableDialog>>,
    /// Shared interaction state of the directory tree sidebar.
    pub(crate) tree_state: Entity<gpui_component::tree::TreeState>,
    /// The directory tree's own scan model, mirrored into [`Self::tree_state`].
    pub(crate) tree_model: crate::tree_panel::TreeModel,
    /// Path the tree currently highlights (the active document); `None`
    /// after a root change so the next sync re-applies it.
    pub(crate) tree_highlight: Option<PathBuf>,
    /// The tree row whose name is being typed inline, while one is.
    pub(crate) tree_naming: Option<TreeNaming>,
    /// The rendered Markdown preview state and the path it was built for,
    /// rebuilt when the preview entry moves to another document.
    pub(crate) markdown_view: Option<Entity<TextViewState>>,
    pub(crate) markdown_view_source: Option<PathBuf>,
    /// How the tree's delete command removes a path; the system trash,
    /// swapped for a plain removal in tests.
    pub(crate) trash_delete: TrashFn,
    /// Whether the outline sidebar shows over the editor pane.
    pub(crate) outline_open: bool,
    /// Window title last handed to the platform, to avoid resetting it.
    window_title: String,
    /// Absolute path pinned as the preview compile entry, if any. The pin is
    /// deliberately a window-session state rather than a `Settings` field:
    /// it names one document of one editing session, and restoring a stale
    /// path on the next launch would silently re-target the preview at a
    /// file the user may no longer have open.
    pub(crate) pinned_entry: Option<PathBuf>,
    /// The folder opened with「打开目录…」, sitting above the pinned entry
    /// and the active document in the tree root's priority chain. Unlike
    /// [`Self::pinned_entry`] it outlives the session: [`Self::save_settings`]
    /// mirrors it into [`Settings::workspace_folder`], which the next launch
    /// restores while the folder still exists.
    pub(crate) pinned_tree_root: Option<PathBuf>,
    /// Compile artifacts of a pinned entry whose tab is closed. Such an
    /// entry compiles from disk, and no [`OpenDocument`] exists to carry its
    /// pages and jump data, so this slot holds them; it is cleared whenever
    /// the pin starts, ends or regains a tab. See
    /// [`compile_artifacts::CompileArtifacts`].
    pub(crate) pinned_artifacts: CompileArtifacts,
    /// Engine submission token the newest compile request carries; the
    /// reverse follow only consumes jump data of this newest submission.
    pub(crate) latest_submission: u64,
    /// The entry slot `latest_submission` was submitted for. A compile
    /// result may only land while the entry still resolves to this slot and
    /// the entry is a Typst document; `None` while the entry is Markdown or
    /// a detached pinned file could not be read, so no older result lands.
    pub(crate) latest_entry_target: Option<EntryTarget>,
    /// Serializes document writes and tracks which documents have a write
    /// in flight, shared with background write tasks.
    pub(crate) write_gate: WriteGate,
    /// Next sequence number handed to a document write.
    next_write_seq: u64,
    /// Text of other files as last read for diagnostics conversion. Render
    /// code reads this cache instead of touching the disk; compile landings
    /// and file reads refresh it.
    pub(crate) text_cache: Arc<Mutex<HashMap<String, String>>>,
    /// Bumped whenever something the diagnostics panel derives rows from
    /// changes; the cached rows below are only valid for this generation.
    diagnostics_generation: Cell<u64>,
    /// The last computed diagnostics rows for the current generation. Kept
    /// behind interior mutability so the render path and read-only command
    /// handlers can both use the cache without taking `&mut self`.
    diagnostics_cache: RefCell<Option<(u64, Vec<DiagEntry>)>>,
    /// Last Markdown preview text handed to the view, with the stamp that
    /// produced it.
    markdown_preview_cache: Option<MarkdownPreviewCache>,
    /// Detached pinned entry text cache, keyed by path and disk snapshot.
    pinned_text_cache: RefCell<Option<PinnedTextCache>>,
    /// Bumped whenever the active document changes or a document is
    /// replaced, so stale async work (image inserts, auto-save) can tell.
    document_generation: u64,
    pending_open: Option<PathBuf>,
    pending_save_as: Option<(u64, PathBuf)>,
    pending_pdf: Option<Vec<u8>>,
}

impl EventEmitter<()> for WorkspaceView {}

impl WorkspaceView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, initial_file: Option<PathBuf>) -> Self {
        // Persistence locations; tests pass `None` to run without touching
        // the user's real settings or symbol-usage files.
        Self::with_storage(
            window,
            cx,
            initial_file,
            settings::settings_path(),
            bridge::app_data_dir().map(|dir| dir.join("symbol_usage.json")),
        )
    }

    /// [`Self::new`] with explicit persistence paths.
    pub fn with_storage(
        window: &mut Window,
        cx: &mut Context<Self>,
        initial_file: Option<PathBuf>,
        settings_path: Option<PathBuf>,
        usage_path: Option<PathBuf>,
    ) -> Self {
        let mut app_settings = settings_path
            .as_deref()
            .map(settings::load)
            .unwrap_or_default();
        // The folder opened last time comes back as the tree root while it
        // still exists; one that has moved or gone since is forgotten for
        // good, so the settings never name a folder the tree is not at.
        let remembered_folder = app_settings.workspace_folder.take();
        let workspace_folder = remembered_folder
            .as_ref()
            .filter(|dir| dir.is_dir())
            .cloned();
        let workspace_folder_gone = remembered_folder.is_some() && workspace_folder.is_none();
        app_settings.workspace_folder = workspace_folder.clone();
        let usage = usage_path
            .as_deref()
            .map(tw_symbols::UsageStore::load)
            .unwrap_or_default();

        let editor = Self::create_editor_state(
            DocumentKind::Typst,
            app_settings.line_numbers,
            app_settings.soft_wrap,
            DEFAULT_DOC,
            window,
            cx,
        );
        let symbol_query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索符号"));
        let cursor_status = cx.new(|cx| CursorStatus::new(editor.clone(), "cursor-status", cx));
        // The secondary label starts on the initial document like the
        // primary one; it is only rendered once the split opened onto a
        // document, and every path that moves the group's pointer re-binds
        // it (see `sync_secondary_cursor`).
        let secondary_cursor_status =
            cx.new(|cx| CursorStatus::new(editor.clone(), "cursor-status-secondary", cx));
        let tree_state = cx.new(|cx| gpui_component::tree::TreeState::new(cx));

        let engine = Arc::new(Engine::new(Default::default()).expect("engine init"));
        let default_submission = engine.submit(DEFAULT_DOC.to_string());

        cx.subscribe(&symbol_query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        // Folder expansions lazy-load their directory listings.
        cx.subscribe(
            &tree_state,
            |this, _, event: &gpui_component::tree::TreeEvent, cx| {
                this.on_tree_event(event, cx);
            },
        )
        .detach();

        let mut this = Self {
            documents: vec![OpenDocument::new(
                1,
                DocumentKind::Typst,
                editor,
                app_settings.line_numbers,
                app_settings.soft_wrap,
                None,
                Some(1),
                untitled_uri(1),
                None,
                DEFAULT_DOC,
            )],
            active: 0,
            split_open: false,
            secondary_active: None,
            focused_pane: PaneFocus::Primary,
            tab_drag: None,
            pane_flip: None,
            preview_pan: None,
            untitled_count: 1,
            next_document_id: 1,
            split_layout_key: None,
            cursor_status,
            secondary_cursor_status,
            symbol_query,
            engine,
            lsp_link: LspLink::new(),
            page_bounds: Arc::new(Mutex::new(Vec::new())),
            preview_scroll: gpui::ScrollHandle::new(),
            synced_cursor_byte: None,
            scheduled_cursor_byte: None,
            scroll_sync_version: Generation::default(),
            reverse_scroll_version: Generation::default(),
            reverse_scroll_baseline_y: 0.0,
            preview_width: Arc::new(Mutex::new(None)),
            settings: app_settings,
            settings_path,
            workspace_focus: cx.focus_handle(),
            titlebar_drag_ready: false,
            settings_save_generation: Generation::default(),
            catalog: SymbolCatalog::build(),
            usage,
            usage_path,
            selected_category: None,
            inserted_symbol: None,
            inserted_symbol_generation: Generation::default(),
            command_notice: None,
            command_notice_generation: Generation::default(),
            auto_saved_note_until: None,
            template_picker: None,
            color_palette: None,
            font_picker: None,
            goto_dialog: None,
            link_dialog: None,
            table_dialog: None,
            tree_state,
            tree_model: crate::tree_panel::TreeModel::default(),
            tree_highlight: None,
            tree_naming: None,
            markdown_view: None,
            markdown_view_source: None,
            trash_delete: file_ops::move_to_trash,
            outline_open: false,
            window_title: String::new(),
            pinned_entry: None,
            pinned_tree_root: workspace_folder,
            pinned_artifacts: CompileArtifacts::pending(),
            latest_submission: default_submission,
            latest_entry_target: Some(EntryTarget::Document(1)),
            write_gate: WriteGate::new(),
            next_write_seq: 0,
            text_cache: Arc::new(Mutex::new(HashMap::new())),
            diagnostics_generation: Cell::new(0),
            diagnostics_cache: RefCell::new(None),
            markdown_preview_cache: None,
            pinned_text_cache: RefCell::new(None),
            document_generation: 0,
            pending_open: None,
            pending_save_as: None,
            pending_pdf: None,
        };
        this.subscribe_document(0, cx);

        // Prune stale recent entries once at startup, and drop a remembered
        // folder that no longer exists. The disk is only touched when the
        // loaded list was non-empty and pruning actually removed something,
        // or the folder was dropped, so a clean start never writes.
        let pruned_recents =
            !this.settings.recent_files.is_empty() && this.settings.prune_recent_files();
        if pruned_recents || workspace_folder_gone {
            this.save_settings();
        }
        // Rebuild the menus from the loaded settings so the「打开最近」
        // submenu and the switch checkmarks match what was persisted.
        this.refresh_app_menus(cx);

        // Open the document passed on the command line, if any. Note
        // `set_value` suppresses change events, so the engine, stats and
        // saved-state digest are updated explicitly here.
        if let Some(path) = initial_file {
            let path = absolute_path(path);
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    // A command-line open follows the same seed as a normal
                    // one: remembered switches for this path win over the
                    // globals the initial editor was built with.
                    let (line_numbers, soft_wrap) = this.seed_view_switches(Some(&path));
                    let doc = &mut this.documents[0];
                    doc.kind = DocumentKind::of(Some(path.as_path()));
                    doc.file_path = Some(path.clone());
                    doc.lsp_uri = document_uri(Some(path.as_path()));
                    doc.stats = DocStats::of_str(&text);
                    doc.saved_digest = Some(digest(&text));
                    doc.disk_snapshot = DiskSnapshot::stat(&path);
                    doc.line_numbers = line_numbers;
                    doc.soft_wrap = soft_wrap;
                    let kind = doc.kind;
                    doc.editor.update(cx, |ed, cx| {
                        ed.set_value(text.clone(), window, cx);
                        ed.set_highlighter(kind.language(), cx);
                        ed.set_line_number(line_numbers, window, cx);
                        ed.set_soft_wrap(soft_wrap, window, cx);
                    });
                    this.submit_entry(cx);
                }
                Err(e) => {
                    this.show_command_notice(
                        format!("无法读取 {}: {e}", path.display()),
                        NoticeKind::Error,
                        cx,
                    );
                }
            }
        }

        // Seed the outline from whatever the editor now holds (the demo
        // document or the file passed on the command line).
        let text = this.editor_text(cx);
        let kind = this.active_doc().kind;
        this.active_doc_mut().outline_entries = outline_for(kind, &text);

        this.spawn_engine_pump(cx);
        this.begin_lsp_startup(cx);
        Self::spawn_external_change_watch(cx);
        this
    }

    /// A fresh editor state for a document, seeded with the view switches
    /// the caller resolved for it: those switches only decide how a new tab
    /// starts out, the tabs keep their own state afterwards.
    fn create_editor_state(
        kind: DocumentKind,
        line_numbers: bool,
        soft_wrap: bool,
        content: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        cx.new(|cx| {
            EditorState::new(window, cx)
                .language(kind.language())
                .line_number(line_numbers)
                .soft_wrap(soft_wrap)
                .default_value(content)
        })
    }

    /// The document on screen. Every document-scoped read goes through
    /// here so tab switches move the whole context at once.
    pub(crate) fn active_doc(&self) -> &OpenDocument {
        &self.documents[self.active]
    }

    /// Mutable variant of [`Self::active_doc`].
    pub(crate) fn active_doc_mut(&mut self) -> &mut OpenDocument {
        &mut self.documents[self.active]
    }

    /// Index of the document the focused group shows: the left group's tab
    /// normally, the right group's while it holds the focus. With no valid
    /// right-group pointer (the split shows its empty placeholder) the
    /// left group answers, so focus-scoped accessors always name a real
    /// document.
    pub(crate) fn focus_doc_index(&self) -> usize {
        match self.focused_pane {
            PaneFocus::Primary => self.active,
            PaneFocus::Secondary => self
                .secondary_active
                .filter(|&ix| ix < self.documents.len() && ix != self.active)
                .unwrap_or(self.active),
        }
    }

    /// The focused group's document: the one the editing commands and --
    /// while no preview entry is pinned -- the entry-following surfaces
    /// answer to.
    pub(crate) fn focus_doc(&self) -> &OpenDocument {
        &self.documents[self.focus_doc_index()]
    }

    /// Mutable variant of [`Self::focus_doc`].
    pub(crate) fn focus_doc_mut(&mut self) -> &mut OpenDocument {
        let ix = self.focus_doc_index();
        &mut self.documents[ix]
    }

    /// Whether document `ix` is on screen in either group. Visible
    /// documents receive edits, language-server updates and compile
    /// submissions; background tabs stay frozen.
    pub(crate) fn doc_on_screen(&self, ix: usize) -> bool {
        ix == self.active || self.secondary_active == Some(ix)
    }

    /// Whether the preview entry's compiled output describes document
    /// `ix`'s text, so the entry's engine diagnostics and jump data may be
    /// applied to that tab: the pinned document while a pin holds, the
    /// focused group's document otherwise.
    pub(crate) fn entry_on_doc(&self, ix: usize) -> bool {
        match self.pinned_doc_index() {
            Some(pinned) => pinned == ix,
            None => ix == self.focus_doc_index(),
        }
    }

    /// Whether the preview entry coincides with the focused group's
    /// document. Only then do the editor caret and the compiled output
    /// share one byte space, so the cursor-follow, the reverse scroll sync
    /// and the editor squiggles are confined to this case.
    pub(crate) fn entry_on_active_tab(&self) -> bool {
        self.entry_on_doc(self.focus_doc_index())
    }

    /// Pages the preview pane shows: the pinned entry's when one is pinned
    /// (its own tab's slots, or the detached pin's while the entry compiles
    /// from disk), the focused document's otherwise. The slot is chosen once
    /// in [`Self::entry_artifacts`], which every `entry_*` accessor reads
    /// through, so the artifacts never mix slots.
    pub(crate) fn entry_pages(&self) -> &[Arc<gpui::RenderImage>] {
        self.entry_artifacts().pages
    }

    /// Typographic page sizes behind [`Self::entry_pages`].
    pub(crate) fn entry_page_sizes(&self) -> &[(f64, f64)] {
        self.entry_artifacts().page_sizes
    }

    /// Compiled output backing the preview jumps: the entry's, per
    /// [`Self::entry_pages`].
    pub(crate) fn entry_output(&self) -> Option<Arc<tw_typst_engine::CompileOutput>> {
        self.entry_artifacts().last_output.cloned()
    }

    /// Compile status the status surfaces report: the entry's.
    pub(crate) fn entry_status(&self) -> &CompileStatus {
        self.entry_artifacts().status
    }

    /// Engine diagnostics of the entry's newest compile.
    pub(crate) fn entry_engine_diagnostics(&self) -> &[tw_typst_engine::Diagnostic] {
        self.entry_artifacts().engine_diagnostics
    }

    /// Reset the preview follow state for a newly targeted compile entry:
    /// the viewport returns to the top, and pending forward and reverse
    /// syncs die with the output they were aimed at.
    fn reset_preview_follow(&mut self) {
        self.page_bounds.lock().unwrap().clear();
        self.preview_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
        // The anchored offset of a running pan describes the previous
        // output; the gesture dies with it.
        self.preview_pan = None;
        self.synced_cursor_byte = None;
        self.scheduled_cursor_byte = None;
        self.reverse_scroll_version.bump();
        self.reverse_scroll_baseline_y = 0.0;
    }

    /// Wire one document's editor into the workspace pipelines: content
    /// changes drive stats, engine and language-server updates, and caret
    /// moves drive the preview follow.
    fn subscribe_document(&mut self, ix: usize, cx: &mut Context<Self>) {
        let editor = self.documents[ix].editor.clone();
        // Capture the stable document id, never the list index: closing a
        // tab before this one shifts indices, and a stale index would drive
        // the wrong document (or panic past the end of the list). Every
        // event resolves the id against the live pool.
        let id = self.documents[ix].id;
        cx.subscribe(&editor, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(ix) = this.document_index(id)
            {
                this.on_editor_changed(ix, cx);
            }
        })
        .detach();
        // Caret moves surface as editor notifications (there is no dedicated
        // selection event), the same signal the status bar's cursor label
        // observes. They drive the preview scroll follow of the focused
        // group's document.
        cx.observe(&editor, move |this, _, cx| {
            if this
                .document_index(id)
                .is_some_and(|ix| this.focus_doc_index() == ix)
            {
                this.schedule_cursor_sync(cx);
            }
        })
        .detach();
    }

    /// Give keyboard focus to the document, where typing belongs.
    /// The editor entity of the left group's document, for tests and future
    /// integrations that need to drive the main text surface directly.
    pub fn editor_entity(&self) -> &Entity<EditorState> {
        &self.active_doc().editor
    }

    /// Test hook: close the template picker without driving its UI.
    #[doc(hidden)]
    pub fn close_template_picker_for_testing(&mut self) {
        self.template_picker = None;
    }

    /// Test hook: close the color palette without driving its UI.
    #[doc(hidden)]
    pub fn close_color_palette_for_testing(&mut self) {
        self.color_palette = None;
    }

    /// Test hook: close the font picker without driving its UI.
    #[doc(hidden)]
    pub fn close_font_picker_for_testing(&mut self) {
        self.font_picker = None;
    }

    /// Whether the font picker is currently mounted, for UI verification.
    #[doc(hidden)]
    pub fn font_picker_open_for_testing(&self) -> bool {
        self.font_picker.is_some()
    }

    /// Test hook: close the goto-line dialog without driving its UI.
    #[doc(hidden)]
    pub fn close_goto_dialog_for_testing(&mut self) {
        self.goto_dialog = None;
    }

    /// Test hook: close the link dialog without driving its UI.
    #[doc(hidden)]
    pub fn close_link_dialog_for_testing(&mut self) {
        self.link_dialog = None;
    }

    /// Test hook: close the table dialog without driving its UI.
    #[doc(hidden)]
    pub fn close_table_dialog_for_testing(&mut self) {
        self.table_dialog = None;
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_doc()
            .editor
            .update(cx, |editor, cx| editor.focus(window, cx));
    }

    /// Tab with an open completion menu confirms the highlighted item, by
    /// dispatching the editor's own Enter through its focus (the editor
    /// routes Enter to the completion menu while one is open, so the
    /// accept path is exactly the Enter-accept path). With no menu open,
    /// Tab re-dispatches the editor's inline indent so its existing
    /// behavior is unchanged. Everything else -- no editor focused, a
    /// read-only buffer -- keeps the editor's own responses.
    fn accept_completion(
        &mut self,
        _: &crate::AcceptCompletion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The binding rides the "Input" context, which any text field
        // carries (search fields, dialogs). Only the document editor owns
        // this gesture; everywhere else Tab does nothing rather than
        // reaching into an unrelated buffer.
        let editor = self.focus_doc().editor.clone();
        let focus = editor.read(cx).focus_handle(cx).clone();
        if !focus.is_focused(window) {
            return;
        }
        let menu_open = editor.read(cx).completion_menu_state().open;
        if menu_open {
            focus.dispatch_action(
                &gpui_component::input::Enter {
                    secondary: false,
                    shift: false,
                },
                window,
                cx,
            );
        } else {
            focus.dispatch_action(&gpui_component::input::IndentInline, window, cx);
        }
    }

    /// Open the editor's built-in search overlay; `replace_mode` adds the
    /// replacement row. The overlay focuses its query field on the frame
    /// that follows, seeds the query from the selection, and hands focus
    /// back to the editor when it closes with Escape.
    fn open_editor_search(&mut self, replace_mode: bool, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.focus_doc()
            .editor
            .update(cx, |editor, cx| editor.open_search(replace_mode, cx));
    }

    fn spawn_engine_pump(&mut self, cx: &mut Context<Self>) {
        let events = self.engine.events();
        let (tx, rx) = mpsc::unbounded::<EngineEvent>();
        std::thread::spawn(move || {
            while let Ok(event) = events.recv() {
                if tx.unbounded_send(event).is_err() {
                    break;
                }
            }
        });

        cx.spawn(async move |this, cx| {
            let mut rx = rx;
            while let Some(event) = rx.next().await {
                let EngineEvent::Compiled(output) = event;
                let version = output.version;
                let submission = output.submission;
                let diagnostics = output.diagnostics.clone();
                let mut status = if output
                    .diagnostics
                    .iter()
                    .any(|d| d.severity == Severity::Error)
                {
                    CompileStatus::Failed(format!(
                        "{} 个错误",
                        output
                            .diagnostics
                            .iter()
                            .filter(|d| d.severity == Severity::Error)
                            .count()
                    ))
                } else {
                    CompileStatus::Ok(output.compile_ms)
                };
                let snapshot = Arc::clone(&output);
                // Turning the pages into images is per-pixel work that grows
                // with the document (a full copy plus an R/B swap per page),
                // so it runs on the background executor -- like the
                // image-file copy does -- and only the finished images come
                // back to the UI thread.
                let render_output = Arc::clone(&output);
                let (pages, page_sizes, failed_pages, first_page_error) = cx
                    .background_spawn(async move {
                        let mut pages = Vec::new();
                        // Page size in typographic points; independent of
                        // pixel_per_pt so preview math never depends on the
                        // render resolution. Only converted pages keep their
                        // size, so the two lists stay aligned when a page
                        // fails to convert.
                        let mut page_sizes = Vec::new();
                        let mut failed = 0usize;
                        let mut first_error = None;
                        for page in &render_output.pages {
                            match bridge::page_to_render_image(page) {
                                Ok(image) => {
                                    pages.push(image);
                                    page_sizes.push((page.width_pt, page.height_pt));
                                }
                                Err(error) => {
                                    failed += 1;
                                    if first_error.is_none() {
                                        first_error = Some(error);
                                    }
                                }
                            }
                        }
                        (pages, page_sizes, failed, first_error)
                    })
                    .await;
                if failed_pages > 0 {
                    // Keep the pages that did convert and report the failure
                    // instead of presenting an empty, successful compile.
                    status = CompileStatus::Failed(match first_page_error {
                        Some(error) => format!("{failed_pages} 页渲染失败：{error}"),
                        None => format!("{failed_pages} 页渲染失败"),
                    });
                }
                this.update(cx, move |this, cx| {
                    // Only the newest submission may land, and only while the
                    // entry still resolves to the slot it was submitted for.
                    // An entry switched to Markdown or a detached pin that
                    // failed to read leaves no target, so its stale Typst
                    // output is dropped instead of landing in that document.
                    if submission != this.latest_submission {
                        return;
                    }
                    let Some(expected) = this.latest_entry_target.clone() else {
                        return;
                    };
                    let Some(landing) = this.current_entry_target() else {
                        return;
                    };
                    if expected != landing {
                        return;
                    }
                    let page_count = pages.len();
                    let compiled = Compiled {
                        pages,
                        page_sizes,
                        output: snapshot,
                        status,
                        engine_diagnostics: diagnostics.clone(),
                    };
                    // The output belongs to the slot it was submitted for,
                    // which is exactly `landing` above.
                    match landing {
                        EntryTarget::Document(id) => {
                            if let Some(ix) = this.document_index(id) {
                                compiled.store_in(&mut this.documents[ix], version);
                            }
                        }
                        EntryTarget::DetachedPin(_) => {
                            compiled.store_in_pin(&mut this.pinned_artifacts);
                        }
                    }
                    *this.page_bounds.lock().unwrap() = vec![None; page_count];
                    // New compile artifacts (and possibly diagnostics) landed.
                    this.invalidate_diagnostics_cache();
                    // Squiggles only when the compiled entry describes the
                    // text on screen: the pinned entry's diagnostics speak
                    // another file's byte space.
                    if !this.lsp_link.is_ready() && this.entry_on_active_tab() {
                        let ix = this.focus_doc_index();
                        let text = this.documents[ix].editor_text(cx);
                        this.apply_doc_diagnostics(ix, &text, cx);
                    }
                    let cursor = this.focus_doc().editor.read(cx).cursor();
                    // The reverse follow acknowledges the caret into
                    // `synced_cursor_byte` (see `sync_editor_to_preview`), so
                    // a recompile never yanks the preview away from a page
                    // the user scrolled to. While the entry is pinned
                    // elsewhere, the caret and the output live in different
                    // files and the follow stays off.
                    if this.settings.scroll_sync
                        && this.entry_on_active_tab()
                        && this.synced_cursor_byte != Some(cursor)
                    {
                        this.sync_preview_to_cursor(cx);
                    }
                    // A landed compile is the steady moment to re-stat the
                    // disk right away: edits have settled, and the moment
                    // also follows tab switches, pin changes and refresh
                    // commands. Between compiles the periodic watch
                    // (`spawn_external_change_watch`) does the same pass.
                    this.refresh_external_changes(cx);
                    // Convert other-file diagnostics off the render path:
                    // fetch the files the diagnostics name in the background
                    // so the panel can locate its rows from the cache.
                    let mut files: Vec<PathBuf> = diagnostics
                        .iter()
                        .filter_map(|diagnostic| diagnostic.file.clone())
                        .collect();
                    files.sort();
                    files.dedup();
                    this.prefetch_file_texts(files, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// The focused document's current text.
    pub fn editor_text(&self, cx: &App) -> String {
        self.focus_doc().editor.read(cx).value().to_string()
    }

    /// Compile the current preview entry and wake the thread. This owns the
    /// engine's disk root as well: it must describe the entry's directory so
    /// the entry's own imports resolve, which matters as soon as a pin
    /// points the entry away from the active tab.
    pub(crate) fn submit_entry(&mut self, cx: &mut Context<Self>) -> u64 {
        // The entry (and its compile state) changes on every submission; the
        // diagnostics panel derives its rows from the entry's slot.
        self.invalidate_diagnostics_cache();
        // A Markdown document never reaches the engine: the preview renders
        // it directly and the compile pipeline has no part in it. The entry
        // state goes terminal at once (no pages, nothing to wait for), and
        // the generation still answers the version queries. No compile
        // target is recorded, so a Typst compile already in flight for the
        // old entry can never land in the Markdown document.
        if self.entry_kind() == DocumentKind::Markdown {
            let generation = self.document_generation;
            self.latest_entry_target = None;
            match self.pinned_doc_index() {
                Some(ix) => self.documents[ix].compile_status = CompileStatus::Ok(generation),
                None if self.pinned_entry.is_some() => {
                    self.pinned_artifacts.status = CompileStatus::Ok(generation);
                }
                None => self.focus_doc_mut().compile_status = CompileStatus::Ok(generation),
            }
            return generation;
        }
        let inputs = match self.entry_compile_inputs(cx) {
            Ok(inputs) => inputs,
            Err(error) => {
                // A detached pinned entry whose file cannot be read is a
                // compile failure, not an empty document. The previous
                // artifacts stay visible and no submission is recorded, so
                // an older in-flight compile cannot overwrite the error.
                self.latest_entry_target = None;
                let message = self
                    .pinned_entry
                    .as_deref()
                    .map(|pinned| format!("无法读取 {}：{error}", pinned.display()));
                if let Some(message) = message {
                    let changed =
                        self.pinned_artifacts.status != CompileStatus::Failed(message.clone());
                    if changed {
                        self.pinned_artifacts.status = CompileStatus::Failed(message.clone());
                        self.show_command_notice(message, NoticeKind::Error, cx);
                    }
                }
                return self.document_generation;
            }
        };
        let target = self.current_entry_target();
        // Root, entry location and source travel as one submission: a
        // coalesced compile can never pair one document's text with another
        // entry's root or entry location.
        let submission = match self.engine.submit_with_options(
            inputs.text,
            tw_typst_engine::SubmitOptions {
                buffers: inputs.buffers,
                root_dir: inputs.root,
                entry_path: inputs.entry_path,
            },
        ) {
            Ok(submission) => submission,
            Err(error) => {
                self.latest_entry_target = None;
                let message = format!("无法提交编译：{error}");
                match self.pinned_doc_index() {
                    Some(ix) => {
                        self.documents[ix].compile_status = CompileStatus::Failed(message.clone());
                    }
                    None if self.pinned_entry.is_some() => {
                        self.pinned_artifacts.status = CompileStatus::Failed(message.clone());
                    }
                    None => {
                        self.focus_doc_mut().compile_status =
                            CompileStatus::Failed(message.clone());
                    }
                }
                self.show_command_notice(message, NoticeKind::Error, cx);
                return self.document_generation;
            }
        };
        self.latest_submission = submission;
        self.latest_entry_target = target;
        submission
    }

    /// The slot the current preview entry would store a compile result in.
    /// `None` for a Markdown entry, which never has a compile result to
    /// store. A detached pin's diagnostics belong to no open document.
    fn current_entry_target(&self) -> Option<EntryTarget> {
        if self.entry_kind() == DocumentKind::Markdown {
            return None;
        }
        match self.pinned_doc_index() {
            Some(ix) => Some(EntryTarget::Document(self.documents[ix].id)),
            None if self.pinned_entry.is_some() => {
                self.pinned_entry.clone().map(EntryTarget::DetachedPin)
            }
            None => Some(EntryTarget::Document(self.focus_doc().id)),
        }
    }

    /// Which kind of source the current preview entry holds: the pinned
    /// document's while a pin is set, the focused document's otherwise.
    pub(crate) fn entry_kind(&self) -> DocumentKind {
        match self.pinned_doc_index() {
            Some(ix) => self.documents[ix].kind,
            // A detached pinned entry has no tab: its kind follows the pinned
            // file's extension, not whatever tab happens to hold the focus.
            None if self.pinned_entry.is_some() => DocumentKind::of(self.pinned_entry.as_deref()),
            None => self.focus_doc().kind,
        }
    }

    /// Source, shadow buffers and disk root of the current preview entry.
    /// With a pin the entry is the pinned file -- its tab's live buffer when
    /// the tab is open, its disk content otherwise -- and open tabs under
    /// the entry's directory shadow their disk copies, so an imported file
    /// being edited reflects without a save. Without a pin the entry is the
    /// active document, exactly as before the pin existed.
    fn entry_compile_inputs(&self, cx: &App) -> Result<EntryCompileInputs, String> {
        let Some(pinned) = self.pinned_entry.clone() else {
            let doc = self.focus_doc();
            let root = document_root(doc.file_path.as_deref());
            let entry_path = entry_relative_path(doc.file_path.as_deref(), root.as_deref());
            return Ok(EntryCompileInputs {
                text: doc.editor_text(cx),
                buffers: Vec::new(),
                root,
                entry_path,
            });
        };
        let text = match self.pinned_doc_index() {
            Some(ix) => self.documents[ix].editor_text(cx),
            None => {
                let snapshot = DiskSnapshot::stat(&pinned);
                let cached = self
                    .pinned_text_cache
                    .borrow()
                    .as_ref()
                    .filter(|cache| paths_equal(&cache.path, &pinned) && cache.snapshot == snapshot)
                    .map(|cache| cache.text.clone());
                match cached {
                    Some(text) => text,
                    None => match std::fs::read_to_string(&pinned) {
                        Ok(text) => {
                            // Remember both the text the artifacts were
                            // compiled from (for diagnostics conversion off
                            // the render path) and the stat it was read
                            // under (so later compiles reuse it).
                            self.pinned_text_cache.replace(Some(PinnedTextCache {
                                path: pinned.clone(),
                                snapshot,
                                text: text.clone(),
                            }));
                            self.cache_file_text(&pinned, &text);
                            text
                        }
                        Err(error) => return Err(error.to_string()),
                    },
                }
            }
        };
        let buffers = self.open_buffer_shadows(&pinned, cx);
        let root = document_root(Some(&pinned));
        let entry_path = entry_relative_path(Some(&pinned), root.as_deref());
        Ok(EntryCompileInputs {
            text,
            buffers,
            root,
            entry_path,
        })
    }

    /// Live buffers of open tabs other than the entry itself, as
    /// `(entry-relative virtual path, text)` pairs for the engine to overlay
    /// on disk. Files outside the entry's directory tree cannot be addressed
    /// by the entry's relative imports and are skipped, as are untitled
    /// tabs.
    fn open_buffer_shadows(&self, entry: &Path, cx: &App) -> Vec<(String, String)> {
        let Some(root) = entry.parent() else {
            return Vec::new();
        };
        self.documents
            .iter()
            .filter_map(|doc| {
                let path = doc.file_path.as_deref()?;
                if paths_equal(path, entry) {
                    // The entry itself is the submitted source, never a
                    // shadow.
                    return None;
                }
                let vpath = relative_vpath(root, path)?;
                Some((vpath, doc.editor_text(cx)))
            })
            .collect()
    }

    pub(crate) fn modal_open(&self) -> bool {
        self.template_picker.is_some()
            || self.color_palette.is_some()
            || self.font_picker.is_some()
            || self.goto_dialog.is_some()
            || self.link_dialog.is_some()
            || self.table_dialog.is_some()
    }

    pub(crate) fn show_command_notice(
        &mut self,
        message: impl Into<String>,
        kind: NoticeKind,
        cx: &mut Context<Self>,
    ) {
        let generation = self.command_notice_generation.bump();
        self.command_notice = Some(CommandNotice {
            kind,
            message: message.into(),
            until: cx.background_executor().now() + COMMAND_NOTICE_DURATION,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(COMMAND_NOTICE_DURATION)
                .await;
            this.update(cx, |this, cx| {
                if this.command_notice_generation.is_current(generation) {
                    this.command_notice = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    #[doc(hidden)]
    pub fn command_notice_for_testing(&self, cx: &App) -> Option<(bool, String)> {
        let now = cx.background_executor().now();
        self.command_notice
            .as_ref()
            .filter(|notice| notice.until > now)
            .map(|notice| (notice.kind == NoticeKind::Error, notice.message.clone()))
    }

    #[doc(hidden)]
    pub fn compile_status_for_testing(&self) -> CompileStatus {
        self.entry_status().clone()
    }

    /// The pinned preview entry path, exposed for UI verification of the
    /// pin commands and their visible markers.
    #[doc(hidden)]
    pub fn pinned_entry_for_testing(&self) -> Option<PathBuf> {
        self.pinned_entry.clone()
    }

    /// The folder opened with「打开目录…」, exposed for UI verification of
    /// the tree-root chain.
    #[doc(hidden)]
    pub fn pinned_tree_root_for_testing(&self) -> Option<PathBuf> {
        self.pinned_tree_root.clone()
    }

    /// Swap the system trash for `remove` in tests, so deleting from the
    /// tree never fills the developer's trash.
    #[doc(hidden)]
    pub fn set_trash_for_testing(&mut self, remove: TrashFn) {
        self.trash_delete = remove;
    }

    /// The editor's highlighter language name, exposed for UI verification
    /// of the per-kind language selection.
    #[doc(hidden)]
    pub fn editor_language_for_testing(&self, cx: &App) -> String {
        self.editor_entity().read(cx).language_name().to_string()
    }

    /// Why the tree's name box last refused a name, exposed for UI
    /// verification of the file operations.
    #[doc(hidden)]
    pub fn tree_naming_error_for_testing(&self) -> Option<String> {
        self.tree_naming
            .as_ref()
            .and_then(|naming| naming.error.clone())
    }

    /// The text in the tree's name box, exposed for UI verification of
    /// the file operations.
    #[doc(hidden)]
    pub fn tree_naming_value_for_testing(&self, cx: &App) -> Option<String> {
        self.tree_naming
            .as_ref()
            .map(|naming| naming.input.read(cx).value().to_string())
    }

    /// Path of the document on screen, exposed for UI verification of the
    /// save paths.
    #[doc(hidden)]
    pub fn active_path_for_testing(&self) -> Option<PathBuf> {
        self.active_doc().file_path.clone()
    }

    /// Error and warning counts for whichever diagnostics source is live,
    /// scoped to the preview entry like the diagnostics panel.
    pub(crate) fn diagnostic_counts(&self) -> DiagnosticCounts {
        let mut counts = DiagnosticCounts::default();
        match self.pinned_doc_index() {
            Some(ix) => {
                let doc = &self.documents[ix];
                if self.lsp_link.is_ready() {
                    for entry in &doc.lsp_diagnostics {
                        counts.add(entry.severity);
                    }
                } else {
                    add_engine_counts(&mut counts, &doc.engine_diagnostics);
                }
            }
            // A closed pinned entry has no language-server entry; only the
            // engine artifacts exist for it.
            None if self.pinned_entry.is_some() => {
                add_engine_counts(&mut counts, &self.pinned_artifacts.engine_diagnostics);
            }
            None => {
                let doc = self.focus_doc();
                if self.lsp_link.is_ready() {
                    for entry in &doc.lsp_diagnostics {
                        counts.add(entry.severity);
                    }
                } else {
                    add_engine_counts(&mut counts, &doc.engine_diagnostics);
                }
            }
        }
        counts
    }

    /// An edit landed in document `ix`. Stats, the dirty mark and the edit
    /// version always belong to that document; the compile and language
    /// server pipelines only run while it is the one on screen.
    fn on_editor_changed(&mut self, ix: usize, cx: &mut Context<Self>) {
        let text = self.documents[ix].editor_text(cx);
        {
            let doc = &mut self.documents[ix];
            doc.stats = DocStats::of_str(&text);
            doc.dirty = Some(digest(&text)) != doc.saved_digest;
            doc.changed_version += 1;
        }
        let version = self.documents[ix].changed_version;
        // The edited text changes what the diagnostics panel can locate and
        // any engine fallback rows, so the cached rows are no longer valid.
        self.invalidate_diagnostics_cache();

        // Only a document visible in either group can receive edits; guard
        // the pipelines anyway so a programmatic change to a background tab
        // cannot hijack the engine or the language server.
        if self.doc_on_screen(ix) {
            // Live preview off pauses the edit-driven compile pipeline --
            // and only that path: switching to a tab or replacing a
            // document compiles once regardless of the switch, so the
            // preview never shows a stale page after those events (see
            // `activate_document` / `load_document_at`). The language
            // server still receives every change, so diagnostics keep
            // flowing. The compile targets the preview entry: while a pin
            // points at another file, editing an imported chapter keeps
            // recompiling the pinned document (through the shadowed
            // buffer); without a pin only an edit of the entry's own
            // document can change what the entry compiles to.
            if self.settings.live_preview
                && (self.pinned_entry.is_some() || ix == self.focus_doc_index())
            {
                self.submit_entry(cx);
            }
            if let Some(lsp) = self.lsp_link.connected() {
                lsp.client
                    .did_change(&self.documents[ix].lsp_uri, version as i32, &text);
            }
        }

        // Debounced follow-up: nothing to do for tinymist (it pushes
        // diagnostics), but if it is absent we surface engine diagnostics on
        // the editor squiggles as soon as the compile lands.
        let id = self.documents[ix].id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COMPILE_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                let Some(ix) = this.document_index(id) else {
                    return;
                };
                if this.documents[ix].changed_version == version
                    && ix == this.focus_doc_index()
                    && !this.lsp_link.is_ready()
                {
                    let text = this.documents[ix].editor_text(cx);
                    this.apply_doc_diagnostics(ix, &text, cx);
                }
            })
            .ok();
        })
        .detach();

        // Auto-save debounce: every edit schedules one write three seconds
        // out; the timer only acts if no newer edit superseded it.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTO_SAVE_IDLE).await;
            this.update(cx, |this, cx| this.auto_save_if_due(id, version, cx))
                .ok();
        })
        .detach();
        // Debounced outline refresh: the sidebar re-parses the document only
        // once typing has settled for a moment.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COMPILE_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                let Some(ix) = this.document_index(id) else {
                    return;
                };
                if this.documents[ix].changed_version != version {
                    return;
                }
                let text = this.documents[ix].editor_text(cx);
                let kind = this.documents[ix].kind;
                this.documents[ix].outline_entries = outline_for(kind, &text);
                if ix == this.active && this.outline_open {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Paint document `ix`'s diagnostics onto its own editor: language
    /// server results while the bridge is live, otherwise the entry's
    /// engine diagnostics -- and those only while the entry's compiled
    /// output describes this document's text (see
    /// [`Self::entry_on_doc`]).
    fn apply_doc_diagnostics(&mut self, ix: usize, text: &str, cx: &mut Context<Self>) {
        let doc = &self.documents[ix];
        let source = if self.lsp_link.is_ready() {
            doc.lsp_diagnostics
                .iter()
                .map(|d| (d.range, d.message.clone(), d.severity))
                .collect::<Vec<_>>()
        } else if !self.entry_on_doc(ix) {
            // The preview entry is pinned to another file: its engine
            // diagnostics speak that file's byte space and must not be
            // painted onto this tab's text.
            Vec::new()
        } else {
            doc.engine_diagnostics
                .iter()
                // Byte ranges for diagnostics in other files are relative to
                // those files and must not be painted onto the main editor.
                .filter(|d| d.file.is_none())
                .filter_map(|d| {
                    // A diagnostic without a span has nothing to underline;
                    // one whose span no longer fits the text is pulled back
                    // onto it.
                    let range = d.range.clone()?;
                    let lsp = bridge::clamped_byte_range_to_lsp_range(text, range);
                    let severity = match d.severity {
                        Severity::Error => lsp_types::DiagnosticSeverity::ERROR,
                        Severity::Warning => lsp_types::DiagnosticSeverity::WARNING,
                    };
                    Some((lsp, d.message.clone(), severity))
                })
                .collect()
        };

        self.documents[ix].editor.update(cx, |ed, cx| {
            let rope = gpui_component::Rope::from(text);
            let Some(set) = ed.diagnostics_mut() else {
                return;
            };
            set.reset(&rope);
            for (range, message, severity) in source {
                set.push(
                    gpui_base::input::Diagnostic::new(range.start..range.end, message)
                        .with_severity(severity)
                        .with_source("typst"),
                );
            }
            cx.notify();
        });
    }

    pub fn save_settings(&mut self) {
        if let Some(path) = self.settings_path.clone() {
            settings::save(&path, &self.settings).ok();
        }
    }

    /// Remember `text` as the content of `path` for diagnostics conversion.
    pub(crate) fn cache_file_text(&self, path: &Path, text: &str) {
        self.text_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(path_key(path), text.to_string());
        self.invalidate_diagnostics_cache();
    }

    /// The cached content of `path`, if a read or compile has supplied it.
    pub(crate) fn cached_file_text(&self, path: &Path) -> Option<String> {
        self.text_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&path_key(path))
            .cloned()
    }

    /// Forget a cached file's content after it moved or was removed.
    pub(crate) fn forget_file_text(&self, path: &Path) {
        self.text_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&path_key(path));
        self.invalidate_diagnostics_cache();
    }

    /// Drop the cached diagnostics rows and start a new generation. Every
    /// place that changes a source the panel derives rows from (editor
    /// text, LSP results, compile artifacts, the entry, text-cache fills)
    /// calls this; the next `effective_diagnostics` recomputes once and
    /// subsequent frames reuse the rows.
    pub(crate) fn invalidate_diagnostics_cache(&self) {
        self.diagnostics_generation
            .set(self.diagnostics_generation.get().wrapping_add(1));
        self.diagnostics_cache.replace(None);
    }

    /// Read `paths` off the UI thread and fill the text cache with what
    /// succeeded, then repaint so diagnostics rows can locate themselves.
    /// Missing or unreadable files are skipped: their rows stay pointers.
    fn prefetch_file_texts(&self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let cache = Arc::clone(&self.text_cache);
        let task = cx.background_spawn(async move {
            let mut fetched = Vec::with_capacity(paths.len());
            for path in paths {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    fetched.push((path, text));
                }
            }
            fetched
        });
        cx.spawn(async move |this, cx| {
            let fetched = task.await;
            {
                let mut cache = cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                for (path, text) in fetched {
                    cache.insert(path_key(&path), text);
                }
            }
            this.update(cx, |this, cx| {
                this.invalidate_diagnostics_cache();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Claim the next write sequence number for document `id`, counting the
    /// write as in flight until its completion handler calls
    /// [`WriteGate::finish`].
    pub(crate) fn reserve_write(&mut self, id: u64) -> u64 {
        self.next_write_seq = self.next_write_seq.wrapping_add(1).max(1);
        let seq = self.next_write_seq;
        self.write_gate.reserve(id, seq);
        seq
    }

    /// Invalidate every write claimed so far for document `id` without
    /// scheduling a new one. Pending autosaves then skip before touching the
    /// disk, and their completions no longer settle the document.
    pub(crate) fn supersede_writes(&mut self, id: u64) {
        self.next_write_seq = self.next_write_seq.wrapping_add(1).max(1);
        let seq = self.next_write_seq;
        self.write_gate.supersede(id, seq);
        if let Some(doc) = self.documents.iter_mut().find(|doc| doc.id == id) {
            doc.write_seq = seq;
        }
    }

    fn schedule_settings_save(&mut self, cx: &mut Context<Self>) {
        let generation = self.settings_save_generation.bump();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTINGS_SAVE_DEBOUNCE).await;
            this.update(cx, |this, _| {
                if this.settings_save_generation.is_current(generation) {
                    this.save_settings();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Record `path` at the front of the recent list, persist it, and
    /// rebuild the app menus so the「打开最近」submenu shows the new order.
    fn record_recent_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.settings.push_recent_file(path);
        self.save_settings();
        self.refresh_app_menus(cx);
    }

    /// Recent document list, exposed for UI verification.
    pub fn recent_files(&self) -> &[PathBuf] {
        &self.settings.recent_files
    }

    pub fn save_usage(&mut self) {
        if let Some(path) = self.usage_path.clone() {
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                log::warn!("tw-app: failed to create data directory: {error}");
                return;
            }
            if let Err(error) = self.usage.save(&path) {
                log::warn!("tw-app: failed to save symbol usage: {error}");
            }
        }
    }

    pub(crate) fn insert_symbol(
        &mut self,
        entry: &tw_symbols::SymbolEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = tw_symbols::unicode_form(entry);
        self.focus_doc().editor.update(cx, |ed, cx| {
            ed.insert(text, window, cx);
        });
        self.usage.record_use(&entry.path);
        self.save_usage();
        self.mark_inserted(entry.path.clone(), cx);
        // Typing continues where the symbol landed, as it does after the
        // system's own character picker.
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Show the confirmation mark on a tile, then clear it once it has been
    /// on screen long enough to read.
    fn mark_inserted(&mut self, path: String, cx: &mut Context<Self>) {
        let generation = self.inserted_symbol_generation.bump();
        self.inserted_symbol = Some(InsertedSymbol {
            path,
            until: cx.background_executor().now() + crate::controls::INSERTED_FLASH,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::controls::INSERTED_FLASH)
                .await;
            this.update(cx, |this, cx| {
                if this.inserted_symbol_generation.is_current(generation) {
                    this.inserted_symbol = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    #[doc(hidden)]
    pub fn active_inserted_symbol(&self, cx: &App) -> Option<String> {
        let now = cx.background_executor().now();
        self.inserted_symbol
            .as_ref()
            .filter(|mark| mark.until > now)
            .map(|mark| mark.path.clone())
    }

    pub(crate) fn toggle_favorite(&mut self, path: &str, cx: &mut Context<Self>) {
        self.usage.toggle_favorite(path);
        self.save_usage();
        cx.notify();
    }

    /// The「插入图片」command: pick an image, copy it next to the document
    /// under `assets/` and reference it with a relative path, so the
    /// document keeps compiling on other machines. The flow is deliberately
    /// untitled-hostile: without a saved file there is no directory to keep
    /// `assets/` beside, and guessing one (home dir, current dir) would
    /// scatter images the document can not reliably find again -- so an
    /// unsaved document aborts with a status-bar hint instead.
    fn insert_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let Some(document) = self.focus_doc().file_path.clone() else {
            self.show_command_notice("请先保存文档后再插入图像", NoticeKind::Error, cx);
            return;
        };
        // Refuse before the file picker and asset copy: the Markdown editor
        // has no image snippet to insert, so copying the asset first would
        // leave an orphaned file and then reject the edit.
        if self.focus_doc().kind == DocumentKind::Markdown {
            self.show_command_notice("Markdown 文档暂不支持插入图片", NoticeKind::Info, cx);
            return;
        }
        let generation = self.document_generation;
        let task = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = task.await else {
                return;
            };
            let Some(image) = paths.into_iter().next() else {
                return;
            };
            if !tw_markup::insert::is_supported_image(&image) {
                this.update(cx, |this, cx| {
                    this.show_command_notice(
                        "仅支持插入 PNG、JPG、SVG 图像",
                        NoticeKind::Error,
                        cx,
                    );
                })
                .ok();
                return;
            }
            let still_current = this
                .update(cx, |this, cx| {
                    if this.document_matches(generation, &document) {
                        true
                    } else {
                        this.cancel_stale_image_insert(cx);
                        false
                    }
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            // Conflict detection and the copy both run off the UI thread:
            // they read and stream files, and slow volumes must not freeze
            // the window while they work.
            let check_document = document.clone();
            let check_image = image.clone();
            let conflict = cx
                .background_spawn(async move {
                    image_assets::asset_conflict(&check_document, &check_image)
                })
                .await;
            this.update_in(cx, |this, window, cx| match conflict {
                Ok(image_assets::AssetConflict::SameContent) => {
                    // The same image is already stored under this name;
                    // reuse the stored copy without touching it.
                    if this.document_matches(generation, &document) {
                        let destination = image_assets::asset_destination(&document, &image);
                        this.finish_image_insert(destination, window, cx);
                    } else {
                        this.cancel_stale_image_insert(cx);
                    }
                }
                Ok(image_assets::AssetConflict::DifferentContent) => {
                    // Another file owns the name: replacing it is the
                    // user's call, so the insert waits for an answer.
                    if this.document_matches(generation, &document) {
                        this.prompt_image_insert_conflict(generation, document, image, window, cx);
                    } else {
                        this.cancel_stale_image_insert(cx);
                    }
                }
                conflict => {
                    // A fresh name copies straight away; a failure reading
                    // the picked image surfaces through the copy itself.
                    if !this.document_matches(generation, &document) {
                        this.cancel_stale_image_insert(cx);
                        return;
                    }
                    if let Err(error) = conflict {
                        log::warn!("tw-app: could not inspect the picked image: {error}");
                    }
                    this.spawn_image_copy(
                        generation,
                        document,
                        image,
                        ImageCopyMode::Plain,
                        window,
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// Copy the picked image on a background thread and insert the snippet
    /// when it lands, still guarded by the document generation.
    fn spawn_image_copy(
        &mut self,
        generation: u64,
        document: PathBuf,
        image: PathBuf,
        mode: ImageCopyMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let copy_document = document.clone();
        let copy_image = image.clone();
        let copied = cx.background_spawn(async move {
            match mode {
                ImageCopyMode::Plain => {
                    image_assets::copy_image_to_assets(&copy_document, &copy_image)
                }
                ImageCopyMode::Renamed => {
                    image_assets::copy_image_as_renamed(&copy_document, &copy_image)
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let copied = copied.await;
            this.update_in(cx, |this, window, cx| {
                if !this.document_matches(generation, &document) {
                    this.cancel_stale_image_insert(cx);
                    return;
                }
                match copied {
                    Ok(destination) => this.finish_image_insert(destination, window, cx),
                    Err(error) => this.show_command_notice(
                        format!("复制图像失败：{error}"),
                        NoticeKind::Error,
                        cx,
                    ),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Ask what to do about a picked image whose destination name belongs
    /// to a different file. Renaming is the default: it keeps both files,
    /// while overwriting and cancelling are the explicit answers. The
    /// prompt names the rename target so the answer is informed.
    fn prompt_image_insert_conflict(
        &mut self,
        generation: u64,
        document: PathBuf,
        image: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let destination = image_assets::asset_destination(&document, &image);
        let rename_target = image_assets::renamed_asset_destination(&document, &image);
        let name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| destination.to_string_lossy().into_owned());
        let rename_name = rename_target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| rename_target.to_string_lossy().into_owned());
        let prompt = window.prompt(
            PromptLevel::Warning,
            "assets 中已有同名图片",
            Some(&format!(
                "「{name}」的内容与所选图片不同。重命名会存为「{rename_name}」，保留原文件。",
            )),
            &[
                PromptButton::ok("重命名"),
                PromptButton::cancel("取消"),
                PromptButton::new("覆盖"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = prompt.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match choice {
                0 => this.spawn_image_copy(
                    generation,
                    document,
                    image,
                    ImageCopyMode::Renamed,
                    window,
                    cx,
                ),
                2 => this.spawn_image_copy(
                    generation,
                    document,
                    image,
                    ImageCopyMode::Plain,
                    window,
                    cx,
                ),
                _ => {
                    this.focus_editor(window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn document_matches(&self, generation: u64, document: &Path) -> bool {
        self.document_generation == generation
            && self
                .focus_doc()
                .file_path
                .as_deref()
                .is_some_and(|path| paths_equal(path, document))
    }

    fn cancel_stale_image_insert(&mut self, cx: &mut Context<Self>) {
        self.show_command_notice("文档已切换，已取消插入图像", NoticeKind::Error, cx);
    }

    pub(crate) fn finish_image_insert(
        &mut self,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reference = image_assets::asset_reference(&destination);
        let snippet = tw_markup::insert::image_snippet(&reference);
        self.apply_format(
            |t, r| tw_markup::insert::insert_literal(t, r, &snippet),
            window,
            cx,
        );
        self.focus_editor(window, cx);
    }

    #[doc(hidden)]
    pub fn document_generation_for_testing(&self) -> u64 {
        self.document_generation
    }

    /// Test hooks for the tab model: open, switch and close follow the very
    /// paths the UI drives, so tests exercise the real state transitions.
    #[doc(hidden)]
    pub fn open_document_tab_for_testing(
        &mut self,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_document_tab(text, path, window, cx);
    }

    #[doc(hidden)]
    pub fn switch_to_tab_for_testing(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_to_tab(ix, window, cx);
    }

    #[doc(hidden)]
    pub fn request_close_document_for_testing(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.get(ix) else {
            return;
        };
        let id = doc.id;
        self.request_close_document(id, window, cx);
    }

    #[doc(hidden)]
    pub fn document_count_for_testing(&self) -> usize {
        self.documents.len()
    }

    #[doc(hidden)]
    pub fn active_tab_for_testing(&self) -> usize {
        self.active
    }

    /// Whether the split view is open, exposed for UI verification.
    #[doc(hidden)]
    pub fn split_open_for_testing(&self) -> bool {
        self.split_open
    }

    /// Whether the split groups stack vertically, exposed for UI
    /// verification.
    #[doc(hidden)]
    pub fn split_vertical_for_testing(&self) -> bool {
        self.settings.split_vertical
    }

    /// The secondary group's document index, exposed for UI verification.
    #[doc(hidden)]
    pub fn secondary_active_for_testing(&self) -> Option<usize> {
        self.secondary_active
    }

    /// Whether the secondary group holds the focus, exposed for UI
    /// verification.
    #[doc(hidden)]
    pub fn focused_pane_is_secondary_for_testing(&self) -> bool {
        self.focused_pane == PaneFocus::Secondary
    }

    /// The secondary group's footer cursor label, exposed for UI
    /// verification that it tracks the document the right group shows.
    #[doc(hidden)]
    pub fn secondary_cursor_label_for_testing(&self, cx: &App) -> String {
        self.secondary_cursor_status.read(cx).label_for_testing(cx)
    }

    /// Test hooks that drive the split through the very paths the UI
    /// commands and clicks use.
    #[doc(hidden)]
    pub fn set_split_view_for_testing(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_split_open(open, window, cx);
    }

    #[doc(hidden)]
    pub fn switch_secondary_tab_for_testing(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_secondary_tab(ix, window, cx);
    }

    /// Test hooks that drive a document migration between the two groups
    /// through the very entry the drag gesture's release lands in.
    #[doc(hidden)]
    pub fn move_document_between_groups_for_testing(
        &mut self,
        doc_id: u64,
        target_secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = if target_secondary {
            PaneFocus::Secondary
        } else {
            PaneFocus::Primary
        };
        self.move_document_between_groups(doc_id, target, window, cx);
    }

    /// The stable id of the tab at `ix`, for naming documents in migration
    /// calls without holding an index.
    #[doc(hidden)]
    pub fn document_id_for_testing(&self, ix: usize) -> Option<u64> {
        self.documents.get(ix).map(|doc| doc.id)
    }

    /// Which group currently shows the tab at `ix`: `true` for the
    /// secondary (right) group, `false` for the primary (left) group,
    /// including background tabs.
    #[doc(hidden)]
    pub fn document_group_is_secondary_for_testing(&self, ix: usize) -> bool {
        self.document_group(ix) == PaneFocus::Secondary
    }

    #[doc(hidden)]
    pub fn focus_secondary_pane_for_testing(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_focused_pane(PaneFocus::Secondary, window, cx);
    }

    #[doc(hidden)]
    pub fn focus_primary_pane_for_testing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_focused_pane(PaneFocus::Primary, window, cx);
    }

    /// The editor entity of document `ix`, for tests that need to drive or
    /// inspect a specific document's text surface.
    #[doc(hidden)]
    pub fn document_editor_for_testing(&self, ix: usize) -> Option<Entity<EditorState>> {
        self.documents.get(ix).map(|doc| doc.editor.clone())
    }

    #[doc(hidden)]
    pub fn tab_labels_for_testing(&self) -> Vec<String> {
        self.documents.iter().map(tab_label).collect()
    }

    #[doc(hidden)]
    pub fn document_text_for_testing(&self, ix: usize, cx: &App) -> Option<String> {
        self.documents.get(ix).map(|doc| doc.editor_text(cx))
    }

    #[doc(hidden)]
    pub fn document_dirty_for_testing(&self, ix: usize) -> Option<bool> {
        self.documents.get(ix).map(|doc| doc.dirty)
    }

    /// Whether document `ix` currently carries the external-change notice.
    #[doc(hidden)]
    pub fn external_changed_for_testing(&self, ix: usize) -> Option<bool> {
        self.documents.get(ix).map(|doc| doc.external_changed)
    }

    /// `(line_numbers, soft_wrap)` of document `ix`, exposed for UI
    /// verification that the view switches stay per tab.
    #[doc(hidden)]
    pub fn document_view_switches_for_testing(&self, ix: usize) -> Option<(bool, bool)> {
        self.documents
            .get(ix)
            .map(|doc| (doc.line_numbers, doc.soft_wrap))
    }

    /// The per-path view override list, exposed for UI verification that
    /// toggling a stored document writes it back.
    #[doc(hidden)]
    pub fn view_overrides_for_testing(&self) -> &[settings::DocumentViewOverride] {
        &self.settings.document_view_overrides
    }

    /// The path id the directory tree currently highlights, exposed for UI
    /// verification that tab switches move the tree highlight.
    #[doc(hidden)]
    pub fn tree_selected_path_for_testing(&self, cx: &App) -> Option<String> {
        self.tree_state
            .read(cx)
            .selected_item()
            .map(|item| item.id.to_string())
    }

    /// The entry ids the directory tree would show right now, in display
    /// order, exposed for UI verification of the lazy folder expansion.
    #[doc(hidden)]
    pub fn tree_visible_paths_for_testing(&self) -> Vec<String> {
        self.tree_model.visible_ids()
    }

    /// Page count of the preview entry's last compile, exposed for UI
    /// verification that the preview follows tab switches and the pin.
    #[doc(hidden)]
    pub fn preview_page_count_for_testing(&self) -> usize {
        self.entry_pages().len()
    }

    /// Number of engine errors of the preview entry (what the compile state
    /// and the diagnostics fallback report), exposed for UI verification
    /// that diagnostics follow tab switches and the pin.
    #[doc(hidden)]
    pub fn engine_error_count_for_testing(&self) -> usize {
        self.entry_engine_diagnostics()
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }

    /// `(chars, words, lines)` of the focused document -- the numbers the
    /// status bar reports -- exposed for UI verification.
    #[doc(hidden)]
    pub fn active_document_stats_for_testing(&self) -> (usize, usize, usize) {
        let stats = &self.focus_doc().stats;
        (stats.chars, stats.words, stats.lines)
    }

    /// `(chars, words, lines)` of document `ix`, exposed for UI
    /// verification that the status bar follows the focused group.
    #[doc(hidden)]
    pub fn document_stats_for_testing(&self, ix: usize) -> Option<(usize, usize, usize)> {
        self.documents.get(ix).map(|doc| {
            let stats = &doc.stats;
            (stats.chars, stats.words, stats.lines)
        })
    }

    #[doc(hidden)]
    pub fn finish_image_insert_for_testing(
        &mut self,
        generation: u64,
        document: &Path,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_matches(generation, document) {
            self.finish_image_insert(destination, window, cx);
        } else {
            self.cancel_stale_image_insert(cx);
        }
    }

    /// Show or hide the outline sidebar. Opening re-parses the live text so
    /// the panel never shows stale headings.
    fn toggle_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.outline_open = !self.outline_open;
        if self.outline_open {
            let text = self.editor_text(cx);
            let kind = self.active_doc().kind;
            let entries = outline_for(kind, &text);
            self.active_doc_mut().outline_entries = entries;
        } else {
            self.focus_editor(window, cx);
        }
        cx.notify();
    }

    /// Reveal the current document in the platform file manager. Untitled
    /// documents have no file to reveal and do nothing.
    fn reveal_current_document(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.active_doc().file_path.clone() {
            self.reveal_path(&path, cx);
        }
    }

    /// The tree context menu's「在文件管理器中显示」, and the core of the
    /// document command above: show `path` selected in the platform file
    /// manager.
    pub(crate) fn reveal_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut command = std::process::Command::new("open");
            command.arg("-R").arg(path);
            command
        };
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut command = std::process::Command::new("explorer");
            command.arg(format!("/select,{}", path.display()));
            command
        };
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let mut command = {
            let mut command = std::process::Command::new("xdg-open");
            // No selection on this platform: a folder opens itself, a file
            // opens the folder it is in.
            let target = if path.is_dir() {
                path
            } else {
                path.parent().unwrap_or(path)
            };
            command.arg(target);
            command
        };
        if let Err(error) = command.spawn() {
            log::warn!(
                "tw-app: failed to reveal {} in the file manager: {error}",
                path.display()
            );
            self.show_command_notice(
                format!("无法在文件管理器中打开：{error}"),
                NoticeKind::Error,
                cx,
            );
        }
    }

    pub fn handle_open(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let task = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = task.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| {
                // Window access for set_value happens in drain_pending_open
                // on the next frame.
                this.pending_open = Some(path);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The「打开目录…」command: choose a folder and root the directory
    /// tree at it, above the pinned entry and the active document, for this
    /// session and the next ones. Canceling the dialog changes nothing.
    pub fn handle_pin_tree_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let task = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = task.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| this.open_folder(dir, window, cx))
                .ok();
        })
        .detach();
    }

    /// Ask before an action that discards a dirty document -- closing its
    /// tab or quitting, the two `PendingFileAction` paths; opening and
    /// creating land in a fresh tab and never come here. Clean documents
    /// run the queued action immediately; dirty ones require save, discard
    /// or cancel so edits are never silently lost.
    fn guard_unsaved_changes(
        &mut self,
        action: PendingFileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() && !matches!(action, PendingFileAction::Quit) {
            return;
        }
        let dirty = match &action {
            PendingFileAction::CloseDocument(id) => self
                .document_index(*id)
                .is_some_and(|ix| self.documents[ix].dirty),
            PendingFileAction::Quit => self.documents.iter().any(|doc| doc.dirty),
        };
        if !dirty {
            self.perform_pending_file_action(action, window, cx);
            return;
        }
        let prompt = window.prompt(
            PromptLevel::Warning,
            "当前文档有未保存的更改",
            Some("继续前请选择是否保存。"),
            &[
                PromptButton::ok("存储"),
                PromptButton::cancel("取消"),
                PromptButton::new("不存储"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = prompt.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match choice {
                0 => this.save_then_perform(action, window, cx),
                2 => this.perform_pending_file_action(action, window, cx),
                _ => {
                    this.focus_editor(window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The confirmation's 存储 answer: save the document(s) the queued
    /// action is about to discard, then run it. Untitled documents go
    /// through Save As one prompt at a time; cancelling any prompt aborts
    /// the whole chain so nothing is closed half-saved.
    fn save_then_perform(
        &mut self,
        action: PendingFileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PendingFileAction::CloseDocument(id) => {
                let Some(ix) = self.document_index(id) else {
                    return;
                };
                self.save_then_close(ix, window, cx);
            }
            PendingFileAction::Quit => self.save_all_then_quit(window, cx),
        }
    }

    /// Save every dirty document -- files written back in place, untitled
    /// ones prompted for a destination in turn -- and then quit. A cancelled
    /// prompt or a failed write keeps the app open.
    fn save_all_then_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty: Vec<u64> = self
            .documents
            .iter()
            .filter(|doc| doc.dirty)
            .map(|doc| doc.id)
            .collect();
        if dirty.is_empty() {
            self.perform_pending_file_action(PendingFileAction::Quit, window, cx);
            return;
        }
        let mut queue = dirty.into_iter();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let Some(id) = queue.next() else {
                    // Every dirty document is written; quitting is safe now.
                    this.update_in(cx, |this, window, cx| {
                        this.perform_pending_file_action(PendingFileAction::Quit, window, cx);
                    })
                    .ok();
                    return;
                };
                let destination = this
                    .update(cx, |this, _| {
                        this.document_index(id)
                            .and_then(|ix| this.documents[ix].file_path.clone())
                    })
                    .ok()
                    .flatten();
                match destination {
                    Some(path) => {
                        let saved = this
                            .update(cx, |this, cx| {
                                this.document_index(id)
                                    .is_some_and(|ix| this.save_document_to(ix, path, cx))
                            })
                            .unwrap_or(false);
                        if !saved {
                            // A failed write must not lose the document: stay.
                            return;
                        }
                    }
                    None => {
                        // Untitled: ask for a destination. Cancelling the prompt
                        // aborts the whole quit so nothing is dropped silently.
                        let Ok(task) = this.update_in(cx, |this, _, cx| this.prompt_save_as(cx))
                        else {
                            return;
                        };
                        let Some(path) = task.await else {
                            this.update_in(cx, |this, window, cx| {
                                this.focus_editor(window, cx);
                                cx.notify();
                            })
                            .ok();
                            return;
                        };
                        let saved = this
                            .update(cx, |this, cx| {
                                this.document_index(id)
                                    .is_some_and(|ix| this.save_document_to(ix, path, cx))
                            })
                            .unwrap_or(false);
                        if !saved {
                            return;
                        }
                    }
                }
            }
        })
        .detach();
    }

    fn perform_pending_file_action(
        &mut self,
        action: PendingFileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PendingFileAction::CloseDocument(id) => self.close_confirmed(id, window, cx),
            PendingFileAction::Quit => {
                self.save_settings();
                cx.quit();
            }
        }
    }

    /// Apply a text transform (from `tw_markup::format`) to the editor's primary
    /// selection as one undoable step, then keep the returned range selected.
    pub(crate) fn apply_format(
        &mut self,
        transform: impl FnOnce(&str, std::ops::Range<usize>) -> tw_markup::format::EditPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        if self.focus_doc().kind == DocumentKind::Markdown {
            self.show_command_notice(
                "Markdown 文档暂不支持 Typst 格式化命令".to_owned(),
                NoticeKind::Info,
                cx,
            );
            return;
        }
        let text = self.editor_text(cx);
        let Some(range) = self
            .focus_doc()
            .editor
            .read(cx)
            .selections()
            .first()
            .map(|(range, _)| range.clone())
        else {
            return;
        };
        let plan = transform(&text, range);
        self.focus_doc().editor.update(cx, |editor, cx| {
            // Replace only the markers' span, so the viewport stays put and
            // the whole operation undoes as one step.
            editor.set_selections(vec![(plan.replaced, false)], cx);
            editor.replace(plan.replacement, window, cx);
            editor.set_selections(vec![(plan.selection, false)], cx);
            cx.notify();
        });
    }

    fn drain_pending_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.pending_open.take() {
            self.open_path_in_background(path, window, cx);
        }
        if let Some((id, path)) = self.pending_save_as.take() {
            // Resolve the document the Save As dialog was opened for; the
            // focus may have moved to another tab while the dialog was up.
            if let Some(ix) = self.document_index(id) {
                let text = self.documents[ix].editor_text(cx);
                self.spawn_document_save(id, path, text, save::SavePurpose::Explicit, cx);
            }
            cx.notify();
        }
        if let Some(bytes) = self.pending_pdf.take() {
            let task = cx.prompt_for_new_path(std::path::Path::new(""), None);
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(path))) = task.await else {
                    return;
                };
                let mut pdf_path = path;
                pdf_path.set_extension("pdf");
                // The bytes are already in memory; the fsync'd write runs on
                // a background task so a slow volume cannot freeze the
                // window (and the UI thread is not blocked on the disk).
                let write = cx.background_spawn(async move {
                    tw_text::atomic_write(&pdf_path, &bytes).map(|()| pdf_path)
                });
                let result = write.await;
                this.update(cx, |this, cx| match result {
                    Ok(_) => {
                        this.show_command_notice("已导出 PDF", NoticeKind::Info, cx);
                    }
                    Err(e) => {
                        this.show_command_notice(
                            format!("PDF 写入失败：{e}"),
                            NoticeKind::Error,
                            cx,
                        );
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Keep the platform window title in step with the document, the way
    /// document windows show "name — 已编辑" in the Window menu and
    /// Mission Control.
    fn sync_window_title(&mut self, window: &mut Window) {
        let doc = self.active_doc();
        let title = window_title(document_title(doc.file_path.as_deref()), doc.dirty);
        if title != self.window_title {
            self.window_title = title.clone();
            window.set_window_title(&title);
        }
    }

    pub(crate) fn toggle_side(&mut self, cx: &mut Context<Self>) {
        self.settings.preview_side = match self.settings.preview_side {
            PreviewSide::Right => PreviewSide::Left,
            PreviewSide::Left => PreviewSide::Right,
        };
        self.save_settings();
        cx.notify();
    }

    /// Show or hide the symbol panel over the source editor.
    pub fn set_symbols_visible(
        &mut self,
        visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        if self.settings.symbols_visible == visible {
            return;
        }
        self.settings.symbols_visible = visible;
        self.save_settings();
        if visible {
            // Opening the panel is a request to look something up: start in
            // the search field.
            self.symbol_query
                .update(cx, |query, cx| query.focus(window, cx));
        } else {
            self.focus_editor(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn toggle_symbols(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = !self.settings.symbols_visible;
        self.set_symbols_visible(visible, window, cx);
    }

    /// Apply a zoom step (or a reset) to the pane that owns zoom commands.
    fn zoom_focused(&mut self, delta: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        let editor_focused = self
            .focus_doc()
            .editor
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let target = ZoomTarget::for_focus(editor_focused);
        self.adjust_zoom(target, delta.unwrap_or(0.0), cx);
    }

    /// Current `(editor, preview)` zoom levels, exposed for UI verification.
    pub fn zoom_levels(&self) -> (f32, f32) {
        (self.settings.editor_zoom, self.settings.zoom)
    }

    /// Whether the editor's built-in search panel is showing, exposed for
    /// UI verification of the find shortcut channel.
    pub fn editor_search_active(&self, cx: &App) -> bool {
        self.active_doc()
            .editor
            .read(cx)
            .search_session()
            .is_active()
    }

    /// Step or reset one pane's zoom. A `delta` of zero restores 100%.
    pub(crate) fn adjust_zoom(&mut self, target: ZoomTarget, delta: f32, cx: &mut Context<Self>) {
        let next = |current| {
            if delta == 0.0 {
                1.0
            } else {
                settings::adjusted_zoom(current, delta)
            }
        };
        self.apply_zoom(target, next, cx);
    }

    /// Scale one pane's zoom by a continuous gesture factor (`0.1` is 10% in).
    pub(crate) fn zoom_by_factor(
        &mut self,
        target: ZoomTarget,
        factor: f32,
        cx: &mut Context<Self>,
    ) {
        self.apply_zoom(
            target,
            |current| settings::clamped_zoom(current * (1.0 + factor)),
            cx,
        );
    }

    fn apply_zoom(
        &mut self,
        target: ZoomTarget,
        change: impl Fn(f32) -> f32,
        cx: &mut Context<Self>,
    ) {
        match target {
            ZoomTarget::Editor => self.settings.editor_zoom = change(self.settings.editor_zoom),
            ZoomTarget::Preview => self.settings.zoom = change(self.settings.zoom),
        }
        self.schedule_settings_save(cx);
        cx.notify();
    }

    pub(crate) fn toggle_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.settings.diagnostics_visible = !self.settings.diagnostics_visible;
        self.save_settings();
        cx.notify();
    }

    /// Whether every edit recompiles the preview, exposed for UI verification.
    pub fn live_preview_enabled(&self) -> bool {
        self.settings.live_preview
    }

    /// Whether the preview follows the cursor, exposed for UI verification.
    pub fn scroll_sync_enabled(&self) -> bool {
        self.settings.scroll_sync
    }

    /// Vertical scroll offset of the preview viewport (negative when
    /// scrolled down), exposed for UI verification of the cursor follow.
    #[doc(hidden)]
    pub fn preview_scroll_y(&self) -> f32 {
        f32::from(self.preview_scroll.offset().y)
    }

    /// Whether the tinymist subprocess is connected and providers are
    /// attached, exposed for UI verification of the completion round trip.
    #[doc(hidden)]
    pub fn lsp_ready(&self) -> bool {
        self.lsp_link.is_ready()
    }

    /// Shut the language server down through its own `shutdown`/`exit`
    /// handshake, the way a clean operator-driven stop goes. The server
    /// exits and the workspace reconnects on its own; exposed for UI
    /// verification of that recovery.
    #[doc(hidden)]
    pub fn shutdown_language_server(&self) {
        if let Some(lsp) = self.lsp_link.connected() {
            lsp.client.shutdown_exit();
        }
    }

    /// Horizontal scroll offset of the preview viewport (nonzero only when
    /// zoomed pages overflow the pane width), exposed for UI verification.
    #[doc(hidden)]
    pub fn preview_scroll_x(&self) -> f32 {
        f32::from(self.preview_scroll.offset().x)
    }

    /// Horizontal scroll extent of the preview viewport: how far the
    /// content box reaches past its right edge. Zero means the horizontal
    /// overflow never entered the scroll extent, so no input could pan to
    /// it. Exposed for UI verification.
    #[doc(hidden)]
    pub fn preview_scroll_max_x(&self) -> f32 {
        f32::from(self.preview_scroll.max_offset().x)
    }

    /// Cursor-follow internals for UI verification: the last attempted
    /// cursor byte, the viewport's scroll range and the viewport height.
    #[doc(hidden)]
    pub fn preview_follow_debug(&self) -> (Option<usize>, f32, f32) {
        (
            self.synced_cursor_byte,
            f32::from(self.preview_scroll.max_offset().y),
            f32::from(self.preview_scroll.bounds().size.height),
        )
    }

    /// Whether the focused tab shows the line-number gutter, exposed for UI
    /// verification.
    pub fn line_numbers_enabled(&self) -> bool {
        self.focus_doc().line_numbers
    }

    /// Whether long lines wrap at the pane width in the focused tab,
    /// exposed for UI verification.
    pub fn soft_wrap_enabled(&self) -> bool {
        self.focus_doc().soft_wrap
    }

    /// Whether auto-save is enabled, exposed for UI verification.
    pub fn auto_save_enabled(&self) -> bool {
        self.settings.auto_save
    }

    /// Toggle auto-save and persist the choice. Takes effect on the next
    /// edit's debounce; already-scheduled timers re-check the setting when
    /// they fire.
    pub(crate) fn toggle_auto_save(&mut self, cx: &mut Context<Self>) {
        self.settings.auto_save = !self.settings.auto_save;
        self.save_settings();
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Whether the focused document's text differs from the last load or
    /// save, exposed for UI verification.
    pub fn is_dirty(&self) -> bool {
        self.focus_doc().dirty
    }

    /// Version of the newest compile output the engine delivered for the
    /// focused document, exposed for UI verification of the live-preview
    /// pause (edits made while the preview is paused never advance it).
    #[doc(hidden)]
    pub fn compiled_version(&self) -> u64 {
        self.focus_doc().compiled_version
    }

    /// Appearance preference shown in the view menu, exposed for UI
    /// verification.
    pub fn theme_mode(&self) -> settings::ThemeModeSetting {
        self.settings.theme_mode
    }

    /// Switch the appearance -- in the bundled warm pair, like every
    /// appearance switch -- and persist the choice.
    pub fn set_theme_mode(&mut self, mode: settings::ThemeModeSetting, cx: &mut Context<Self>) {
        if self.settings.theme_mode != mode {
            crate::theme::apply(mode, cx);
            self.settings.theme_mode = mode;
            self.save_settings();
            cx.notify();
        }
    }

    /// The editor groups row: the primary group plus, while the split is
    /// open, the secondary group, arranged by the persisted split
    /// direction. The row fills the whole main area beside the tree
    /// column; it carries no tree of its own -- the tree anchors the
    /// window's far left edge at the workspace root (see
    /// [`Render::render`](Self::render)), so it stays leftmost no matter
    /// which side the preview occupies or which panes are visible.
    fn render_editor_group_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let pane = self.render_primary_editor_pane(window, cx);

        // Only the pair of group containers follows the split direction:
        // side by side horizontally, stacked vertically with the left
        // group on top. The main axis decides which dimension `flex_1`
        // distributes -- width in a row, height in a column.
        match self.split_open {
            true if self.settings.split_vertical => {
                let secondary = self.render_secondary_editor_pane(cx);
                v_flex()
                    .size_full()
                    .child(pane.flex_1().min_h_0())
                    .child(secondary.flex_1().min_h_0())
                    .into_any_element()
            }
            true => {
                let secondary = self.render_secondary_editor_pane(cx);
                h_flex()
                    .size_full()
                    .child(pane.flex_1().min_w_0())
                    .child(secondary.flex_1().min_w_0())
                    .into_any_element()
            }
            false => h_flex()
                .size_full()
                .child(pane.flex_1().min_w_0())
                .into_any_element(),
        }
    }

    /// The left editor group: its tab strip, the editor of its document,
    /// the footer, and the symbol and outline overlays. A press anywhere in
    /// the group's own content -- tabs, text, footer -- makes it the
    /// focused group; the overlays are excluded, because interacting with
    /// them is not an intent to move the preview entry.
    fn render_primary_editor_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let editor_zoom = self.settings.editor_zoom;
        let editor = Editor::new(&self.active_doc().editor)
            .size_full()
            .text_size(theme.mono_font_size * editor_zoom);
        let symbols = self.render_symbols_panel(window, cx);
        let outline = self.render_outline_panel(window, cx);
        let tab_strip = self.render_tab_strip(cx);

        let footer = pane_footer(cx)
            .debug_selector(|| "editor-footer".into())
            // With the tree collapsed, its reopen entry takes the window's
            // bottom-left corner — the same corner the collapse button
            // occupies inside the tree, so both states are operated from
            // the same spot instead of reaching for the title bar.
            .when(!self.settings.tree_visible, |footer| {
                footer.child(
                    Button::new("tree-reopen")
                        .ghost()
                        .xsmall()
                        .debug_selector(|| "tree-reopen".to_string())
                        .icon(crate::assets::Lucide::FolderTree)
                        .tooltip("展开目录树")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_tree_visible(true, window, cx)
                        })),
                )
            })
            // The pane's own collapse entry, leftmost like the preview
            // footer's. The icon follows the side the editor occupies,
            // which is the opposite of the preview's.
            .child(pane_hide_button(
                ZoomTarget::Editor,
                self.settings.preview_side,
                cx,
            ))
            .child(self.cursor_status.clone())
            .child(div().flex_1())
            .child(zoom_stepper(
                "editor",
                "输入区",
                editor_zoom,
                ZoomTarget::Editor,
                cx,
            ));

        let content = v_flex()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                    this.set_focused_pane(PaneFocus::Primary, window, cx)
                }),
            )
            .child(tab_strip)
            // The persistent format toolbar sits between the tab strip and
            // the document, spanning the group's full width. Its buttons
            // dispatch the same actions as the menus, so they act on the
            // focused document without a routing of their own.
            .child(self.render_format_toolbar(cx))
            .child(div().flex_1().min_h_0().child(editor))
            .child(footer);

        with_zoom_gestures(
            drop_target_pane(
                v_flex()
                    .id("editor-pane")
                    .debug_selector(|| "editor-pane".into())
                    .size_full()
                    .relative()
                    .bg(theme.background)
                    .child(content)
                    // The highlight paints last, so it stays visible over
                    // the pane's own surfaces.
                    .when(self.tab_drag_receptive(PaneFocus::Primary), |pane| {
                        pane.child(tab_drag_highlight(theme.accent, "tab-drag-highlight"))
                    }),
                PaneFocus::Primary,
                cx,
            ),
            ZoomTarget::Editor,
            cx,
        )
        .children(symbols)
        .children(outline)
    }

    /// The document tab strip at the top of the editor pane: one tab per
    /// open document, the active one highlighted, each with an unsaved dot
    /// and a close button, the pinned entry's tab carrying a pin mark.
    /// Clicking a tab moves the whole document context (editor, preview,
    /// diagnostics, language server) at once.
    fn render_tab_strip(&self, cx: &Context<Self>) -> TabBar {
        let theme = cx.theme().clone();
        let workspace = cx.entity().downgrade();
        let mut bar = TabBar::new("doc-tabs")
            .small()
            .selected_index(self.active)
            .on_click(move |ix, window, cx| {
                if let Some(workspace) = workspace.upgrade() {
                    workspace.update(cx, |this, cx| this.switch_to_tab(*ix, window, cx));
                }
            });
        for (ix, doc) in self.documents.iter().enumerate() {
            let workspace = cx.entity().downgrade();
            let id = doc.id;
            let label: SharedString = tab_label(doc).into();
            let dirty = doc.dirty;
            // The pinned entry's tab carries the pin mark so the entry stays
            // identifiable while other tabs are on screen.
            let pinned = doc.file_path.as_deref().is_some_and(|path| {
                self.pinned_entry
                    .as_deref()
                    .is_some_and(|pinned| paths_equal(path, pinned))
            });
            // The lifted tab of this strip dims until the drag resolves.
            let dragging = self.is_tab_drag_source(doc.id, PaneFocus::Primary);
            let tab = Tab::new()
                .debug_selector(move || format!("doc-tab-{ix}"))
                .aria_label(format!("标签 {label}"))
                .label(label.clone())
                .selected(ix == self.active)
                .when(dragging, |tab| tab.opacity(0.45))
                .when(pinned, |tab| {
                    tab.prefix(
                        div().id(("tab-pin", ix)).flex_none().mr_1().child(
                            crate::assets::Lucide::Pin
                                .svg()
                                .flex_none()
                                .size(px(12.0))
                                .text_color(theme.muted_foreground),
                        ),
                    )
                })
                .when(dirty, |tab| {
                    tab.prefix(
                        div()
                            .id(("tab-dirty", ix))
                            .flex_none()
                            .size(px(5.0))
                            .mr_1()
                            .rounded_full()
                            .bg(theme.muted_foreground),
                    )
                })
                .suffix(
                    Button::new(("close-tab", ix))
                        .ghost()
                        .xsmall()
                        .icon(crate::assets::Lucide::X)
                        .tab_stop(false)
                        .tooltip("关闭标签")
                        .debug_selector(move || format!("close-tab-{ix}"))
                        .on_click(move |_, window, cx| {
                            // Closing must not also select the tab.
                            cx.stop_propagation();
                            if let Some(workspace) = workspace.upgrade() {
                                workspace.update(cx, |this, cx| {
                                    this.request_close_document(id, window, cx)
                                });
                            }
                        }),
                );
            // The tab lifts for a drag toward the other group; a plain
            // click still selects it through the bar's own handler.
            bar = bar.child(draggable_tab(tab, doc.id, label, PaneFocus::Primary, cx));
        }
        bar
    }

    /// The outline sidebar as a layer over the editor pane, or `None` while
    /// it is fully hidden. Same slide-in treatment as the symbol panel.
    fn render_outline_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let presence = Presence::new("outline-panel", self.outline_open)
            .transition(Transition::new(OUTLINE_MOTION))
            .sample(window, cx);
        if !presence.should_render() {
            return None;
        }
        let progress = presence.progress;
        let theme = cx.theme().clone();

        let mut rows: Vec<AnyElement> = Vec::new();
        if self.active_doc().outline_entries.is_empty() {
            rows.push(
                v_flex()
                    .debug_selector(|| "outline-empty".into())
                    .size_full()
                    .items_center()
                    .justify_center()
                    .py(px(24.0))
                    .text_size(px(SMALL_TEXT))
                    .text_color(theme.muted_foreground)
                    .child("文档还没有标题")
                    .into_any_element(),
            );
        } else {
            let entries = self.active_doc().outline_entries.clone();
            rows.extend(
                entries
                    .iter()
                    .enumerate()
                    .map(|(ix, entry)| self.outline_entry_row(ix, entry, cx)),
            );
        }

        let panel = v_flex()
            .id("outline-drawer")
            .debug_selector(|| "outline-panel".into())
            .role(Role::Complementary)
            .aria_label("文档大纲")
            // Clicks inside the drawer belong to the outline: without this
            // they fall through to the editor underneath, which would also
            // move the caret to the click point.
            .occlude()
            .relative()
            .h_full()
            .flex_none()
            .w(px(OUTLINE_WIDTH))
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.sidebar_border)
            // A soft drop so the panel reads as floating over the editor.
            .shadow(vec![gpui_component::box_shadow(
                px(-12.0),
                px(0.0),
                px(28.0),
                px(0.0),
                hsla(0.0, 0.0, 0.0, 0.12),
            )])
            .opacity(progress)
            // Slide in from the right edge of the pane.
            .left(px(OUTLINE_WIDTH * (1.0 - progress)))
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(PANEL_HEADER_HEIGHT))
                    .px(px(12.0))
                    .child(
                        crate::assets::Lucide::FileText
                            .svg()
                            .flex_none()
                            .size(px(14.0))
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child("大纲"),
                    )
                    .child(div().flex_1())
                    .child(
                        gpui_component::button::Button::new("outline-close")
                            .ghost()
                            .xsmall()
                            .debug_selector(|| "outline-close".to_string())
                            .icon(crate::assets::Lucide::X)
                            .tooltip("关闭大纲面板")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_outline(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .id("outline-list")
                    .debug_selector(|| "outline-list".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.0))
                    .pb(px(12.0))
                    .children(rows),
            );

        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom(px(FOOTER_HEIGHT))
                .overflow_hidden()
                .child(h_flex().size_full().justify_end().child(panel))
                .into_any_element(),
        )
    }

    /// One heading row of the outline: a level tag, the title, indented by
    /// heading depth; clicking jumps to the heading line.
    fn outline_entry_row(
        &self,
        index: usize,
        entry: &OutlineEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let indent = (entry.level.saturating_sub(1)) as f32 * 14.0;
        let byte = entry.byte;
        let label: SharedString = if entry.title.is_empty() {
            "（无标题）".into()
        } else {
            entry.title.clone().into()
        };

        div()
            .id(ElementId::Name(format!("outline-entry-{index}").into()))
            .debug_selector(move || format!("outline-entry-{index}"))
            .role(Role::TreeItem)
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(indent + 6.0))
            .pr(px(6.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.secondary))
            .on_mouse_down(MouseButton::Left, {
                cx.listener(move |this, _, window, cx| {
                    this.jump_to_byte(byte, window, cx);
                })
            })
            .child(
                div()
                    .flex_none()
                    .w(px(16.0))
                    .text_size(px(SMALL_TEXT))
                    .text_color(theme.muted_foreground)
                    .child(format!("H{}", entry.level)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(theme.foreground)
                    .child(label),
            )
            .into_any_element()
    }

    /// The diagnostics panel's rows for the current entry, cached per
    /// generation. Render code calls this every frame; only the first call
    /// after a source change recomputes, so the cross-file text lookups and
    /// row rebuilding stay off the per-frame path.
    pub(crate) fn effective_diagnostics(&self, cx: &App) -> Vec<DiagEntry> {
        let generation = self.diagnostics_generation.get();
        {
            let cache = self.diagnostics_cache.borrow();
            if let Some((cached_generation, entries)) = cache.as_ref()
                && *cached_generation == generation
            {
                return entries.clone();
            }
        }
        let entries = self.compute_effective_diagnostics(cx);
        self.diagnostics_cache
            .replace(Some((generation, entries.clone())));
        entries
    }

    fn compute_effective_diagnostics(&self, cx: &App) -> Vec<DiagEntry> {
        // The panel reports the preview entry's results, so its scope always
        // matches what the preview compiled. Without a pin the entry is the
        // focused document and nothing changes.
        if self.entry_kind() == DocumentKind::Markdown {
            return Vec::new();
        }
        if let Some(ix) = self.pinned_doc_index() {
            let doc = &self.documents[ix];
            if self.lsp_link.is_ready() {
                // The language server reports the entry file only; the
                // engine's other-file diagnostics are appended so imported
                // files stay actionable.
                let mut entries = doc.lsp_diagnostics.clone();
                entries.extend(cross_file_engine_entries(
                    &doc.engine_diagnostics,
                    &|path| self.other_file_text(path, cx),
                ));
                return entries;
            }
            let text = doc.editor_text(cx);
            return convert_engine_diagnostics(&doc.engine_diagnostics, &text, &|path| {
                self.other_file_text(path, cx)
            });
        }
        if self.pinned_entry.is_some() {
            // The pinned file compiles from disk; its text was cached when
            // the compile read it. A failed read keeps the previous cache
            // (and the previous artifacts), so rows still locate against the
            // text they were produced from. With no cached text at all the
            // rows stay as file pointers instead of pretending the document
            // is empty.
            let diagnostics = &self.pinned_artifacts.engine_diagnostics;
            return match self
                .pinned_entry
                .as_deref()
                .and_then(|path| self.cached_file_text(path))
            {
                Some(text) => convert_engine_diagnostics(diagnostics, &text, &|path| {
                    self.other_file_text(path, cx)
                }),
                None => diagnostics
                    .iter()
                    .map(|diagnostic| engine_row(diagnostic, unpositioned()))
                    .collect(),
            };
        }
        let doc = self.focus_doc();
        if self.lsp_link.is_ready() {
            let mut entries = doc.lsp_diagnostics.clone();
            entries.extend(cross_file_engine_entries(
                &doc.engine_diagnostics,
                &|path| self.other_file_text(path, cx),
            ));
            entries
        } else {
            let text = doc.editor_text(cx);
            convert_engine_diagnostics(&doc.engine_diagnostics, &text, &|path| {
                self.other_file_text(path, cx)
            })
        }
    }

    /// Content of `path`: the live buffer when the file is open in a tab,
    /// the cached last-read content otherwise. Used to convert another
    /// file's diagnostics against that file's own text. Reading the disk
    /// never happens here: this runs on the render path, so the cache is
    /// filled by compile landings ([`Self::prefetch_file_texts`]) and file
    /// opens/saves.
    fn other_file_text(&self, path: &Path, cx: &App) -> Option<String> {
        self.documents
            .iter()
            .find(|doc| {
                doc.file_path
                    .as_deref()
                    .is_some_and(|file| paths_equal(file, path))
            })
            .map(|doc| doc.editor_text(cx))
            .or_else(|| self.cached_file_text(path))
    }

    /// The Markdown preview's source path and, when it is new, its text.
    ///
    /// The text is cached against the entry path and a stamp: the open
    /// editor's edit version for a tab, the disk snapshot for a detached
    /// pinned file. `None` text means the existing preview state is already
    /// current, so the render path can skip both the full-text copy and the
    /// view update; `Some(text)` is returned only when the stamp changed or
    /// the view itself still has to be built.
    pub(crate) fn markdown_preview_source_and_text(
        &mut self,
        cx: &App,
    ) -> (Option<PathBuf>, Option<String>) {
        let Some(path) = self
            .pinned_entry
            .clone()
            .or_else(|| self.focus_doc().file_path.clone())
        else {
            return (None, Some(String::new()));
        };
        let open_ix = self
            .pinned_doc_index()
            .or_else(|| (self.pinned_entry.is_none()).then(|| self.focus_doc_index()));
        let stamp = match open_ix {
            Some(ix) => MarkdownPreviewStamp::Open {
                id: self.documents[ix].id,
                changed_version: self.documents[ix].changed_version,
            },
            None => MarkdownPreviewStamp::Detached(DiskSnapshot::stat(&path)),
        };
        let cache_matches = self
            .markdown_preview_cache
            .as_ref()
            .is_some_and(|cache| paths_equal(&cache.path, &path) && cache.stamp == stamp);
        let view_needs_text = self.markdown_view.is_none()
            || self.markdown_view_source.as_deref() != Some(path.as_path());
        if cache_matches && !view_needs_text {
            return (Some(path), None);
        }
        let text = if cache_matches {
            self.markdown_preview_cache
                .as_ref()
                .map(|cache| cache.text.clone())
                .unwrap_or_default()
        } else {
            let text = match open_ix {
                Some(ix) => self.documents[ix].editor_text(cx),
                None => std::fs::read_to_string(&path).unwrap_or_default(),
            };
            self.markdown_preview_cache = Some(MarkdownPreviewCache {
                path: path.clone(),
                stamp,
                text: text.clone(),
            });
            text
        };
        (Some(path), Some(text))
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_pending_open(window, cx);
        self.sync_window_title(window);
        // A drag that ended outside both groups (or outside the window,
        // whose release never reaches a pane) leaves its state behind once
        // the framework has cleared the active drag: drop it here, so no
        // later release over a pane can mistake itself for the drop. The
        // pane flip drag follows the same rule.
        if self.tab_drag.is_some() && !cx.has_active_drag() {
            self.tab_drag = None;
        }
        if self.pane_flip.is_some() && !cx.has_active_drag() {
            self.pane_flip = None;
        }
        // The resizable group persists pixel slot sizes along its current
        // axis in window-keyed state. A direction flip or a preview side
        // swap makes those pixel sizes describe the wrong geometry — the
        // slots stop tiling the container and a gap shows at the window's
        // edge. A layout change clears the group's state, so the slots
        // re-derive equal halves on the next layout.
        let layout_key = (
            self.settings.preview_side,
            self.settings.split_vertical,
            self.settings.editor_visible,
            self.settings.preview_visible,
        );
        if self.split_layout_key != Some(layout_key) {
            let state =
                window.use_keyed_state(gpui::ElementId::Name("main-split".into()), cx, |_, _| {
                    gpui_component::ResizableState::default()
                });
            state.update(cx, |state, _| state.clear());
            self.split_layout_key = Some(layout_key);
        }

        // The split area follows the two pane switches: both visible gets
        // the resizable two-panel layout, either pane alone fills the whole
        // area with no divider. The invariant「至少一个面板可见」keeps
        // (false, false) unreachable through the commands; a hand-edited
        // settings file is repaired at load (Settings::sanitized), and that
        // pair falls back to the editor here as a last defense.
        let body = match (self.settings.editor_visible, self.settings.preview_visible) {
            (true, true) => {
                // The two slots double as pane flip drop targets while the
                // preview footer drag is in flight: each claims its own
                // hover, and the hovered slot paints a translucent accent
                // overlay as the drop indicator. The release lands in the
                // capture phase on the slots, so the panes' own mouse
                // handling cannot swallow the drop.
                let editor_area = pane_flip_drop_target(
                    self.render_editor_group_row(window, cx),
                    PaneSlot::Editor,
                    cx,
                )
                .when(self.pane_flip_hovering(PaneSlot::Editor), |area| {
                    area.child(pane_flip_highlight(
                        cx.theme().accent,
                        "pane-flip-highlight-editor",
                    ))
                });
                let preview_area = pane_flip_drop_target(
                    self.render_preview_pane(window, cx),
                    PaneSlot::Preview,
                    cx,
                )
                .when(self.pane_flip_hovering(PaneSlot::Preview), |area| {
                    area.child(pane_flip_highlight(
                        cx.theme().accent,
                        "pane-flip-highlight-preview",
                    ))
                });
                let (left, right) = match self.settings.preview_side {
                    PreviewSide::Right => (
                        editor_area.into_any_element(),
                        preview_area.into_any_element(),
                    ),
                    PreviewSide::Left => (
                        preview_area.into_any_element(),
                        editor_area.into_any_element(),
                    ),
                };
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .min_h_0()
                    .debug_selector(|| "main-split-container".into())
                    .child(
                        h_resizable("main-split")
                            .child(
                                resizable_panel()
                                    .size_range(px(280.0)..px(5000.0))
                                    .child(left),
                            )
                            .child(
                                resizable_panel()
                                    .size_range(px(280.0)..px(5000.0))
                                    .child(right),
                            ),
                    )
            }
            (editor_visible, _) => {
                let pane = if editor_visible {
                    self.render_editor_group_row(window, cx).into_any_element()
                } else {
                    self.render_preview_pane(window, cx).into_any_element()
                };
                div().flex_1().h_full().min_w_0().min_h_0().child(pane)
            }
        };

        // The directory tree anchors the window's far left edge at the
        // root level, beside the whole main area: whichever side the
        // preview occupies and whichever panes are visible, the tree
        // column never moves out of the leftmost slot, and it spans the
        // full height between the title bar and the status bar instead of
        // following the editor pane's own height.
        let tree = self.render_tree_panel(window, cx);
        let main_row = h_flex()
            .flex_1()
            .min_h_0()
            .debug_selector(|| "main-row".into())
            .children(tree)
            .child(body);

        self.assemble_actions(cx)
            .child(self.render_title_bar(window, cx))
            .child(main_row)
            .when(self.settings.diagnostics_visible, |this| {
                this.child(self.render_diagnostics_panel(window, cx))
            })
            .when_some(self.template_picker.clone(), |this, picker| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.35))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .debug_selector(|| "template-picker-overlay".into())
                        .child(picker),
                )
            })
            .when_some(self.color_palette.clone(), |this, palette| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.35))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .debug_selector(|| "color-palette-overlay".into())
                        .child(palette),
                )
            })
            .when_some(self.font_picker.clone(), |this, picker| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.35))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .debug_selector(|| "font-picker-overlay".into())
                        .child(picker),
                )
            })
            .when_some(self.goto_dialog.clone(), |this, dialog| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.35))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .debug_selector(|| "goto-line-overlay".into())
                        .child(dialog),
                )
            })
            .when_some(self.link_dialog.clone(), |this, dialog| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.35))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .debug_selector(|| "link-dialog-overlay".into())
                        .child(dialog),
                )
            })
            .when_some(self.table_dialog.clone(), |this, dialog| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(gpui::black().opacity(0.35))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .debug_selector(|| "table-dialog-overlay".into())
                        .child(dialog),
                )
            })
            .child(self.render_status_bar(cx))
    }
}

/// Window title for a document: the file name, plus the edited mark while
/// there are unsaved changes.
pub fn window_title(document: String, dirty: bool) -> String {
    if dirty {
        format!("{document} — 已编辑")
    } else {
        document
    }
}

/// Location of the Typst manual, opened by the help menu.
pub const TYPST_DOCS_URL: &str = "https://typst.app/docs";

/// Open the Typst manual with the platform's URL handler. Deliberately
/// dependency-free: the system `open`/`xdg-open`/`explorer` tools do the work.
fn open_typst_docs() {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let program = "xdg-open";

    if let Err(error) = std::process::Command::new(program)
        .arg(TYPST_DOCS_URL)
        .spawn()
    {
        log::warn!("tw-app: failed to open {TYPST_DOCS_URL} via {program}: {error}");
    }
}

/// Write a document atomically through the shared foundation helper: its
/// unique sibling temp file, fsync and rename sequence guarantees a reader
/// never observes a half-written file, and a failed step leaves the original
/// target untouched.
pub(crate) fn write_document_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    tw_text::atomic_write(path, text.as_bytes())
}

/// Stable-in-process digest of the document text, to tell "edited back to
/// the saved state" from "edited".
fn digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// URI used for the active editor document.
fn document_uri(path: Option<&Path>) -> String {
    path.map(crate::providers::path_to_uri)
        .unwrap_or_else(|| "file:///untitled.typ".to_string())
}

/// Whether two document URIs name the same file for diagnostics routing.
/// Percent-encoded escapes are decoded and backslashes folded to slashes
/// before comparing, and the comparison ignores case on the platforms whose
/// file systems do. This keeps a server that re-encodes a path (or reports a
/// drive letter in another case) from having its diagnostics dropped.
fn uris_equivalent(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    let normalize = |uri: &str| -> String {
        let decoded = percent_decode(uri);
        let slashed = decoded.replace('\\', "/");
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            slashed.to_lowercase()
        } else {
            slashed
        }
    };
    normalize(left) == normalize(right)
}

/// Decode `%XX` escapes in a URI, leaving malformed escapes untouched.
fn percent_decode(input: &str) -> String {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Directory used by the Typst engine to resolve relative resources.
fn document_root(path: Option<&Path>) -> Option<PathBuf> {
    path.and_then(Path::parent)
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// The entry's location relative to its root, as the engine's `entry_path`
/// expects. `None` when the document has no path or is not inside the root
/// (the engine then places the entry at the root under its synthetic name).
fn entry_relative_path(file: Option<&Path>, root: Option<&Path>) -> Option<PathBuf> {
    let file = file?;
    let root = root?;
    replace_path_prefix(file, root, Path::new(""))
        .filter(|relative| !relative.as_os_str().is_empty())
}

/// Virtual path of `path` under `root` in the engine's project form: a
/// leading slash with forward-slash separators (`/chapters/b.typ`). `None`
/// when `path` does not live inside `root` or is the root itself, and for
/// paths with non-UTF-8 components.
fn relative_vpath(root: &Path, path: &Path) -> Option<String> {
    let normalized_path = normalize_path(path);
    let root_components = path_components(root);
    let path_folded = path_components(path);
    if path_folded.len() <= root_components.len()
        || path_folded[..root_components.len()] != root_components[..]
    {
        return None;
    }
    let mut vpath = String::new();
    for component in normalized_path.components().skip(root_components.len()) {
        vpath.push('/');
        vpath.push_str(component.as_os_str().to_str()?);
    }
    Some(vpath)
}

/// Resolve a user-supplied path against the current directory so LSP URIs and
/// Typst resource roots are always absolute.
fn absolute_path(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

/// Lexically normalize an absolute path: resolve `.` and `..` components
/// without touching the disk, so a path that does not exist yet (a Save As
/// target, a rename destination) compares the same as its parent-relative
/// spelling. Relative input is resolved against the current directory first.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Whether two paths name the same location. Comparison is case-insensitive
/// on the platforms whose file systems are (Windows, macOS), and `.`/`..`
/// components are resolved first.
pub(crate) fn paths_equal(left: &Path, right: &Path) -> bool {
    path_components(left) == path_components(right)
}

/// The normalized components of `path`, with ASCII case folded on
/// case-insensitive platforms. Used by [`paths_equal`] and the prefix
/// helpers.
fn path_components(path: &Path) -> Vec<String> {
    let folded = cfg!(any(target_os = "windows", target_os = "macos"));
    normalize_path(path)
        .components()
        .map(|component| {
            let part = component.as_os_str().to_string_lossy();
            if folded {
                part.to_lowercase()
            } else {
                part.into_owned()
            }
        })
        .collect()
}

/// A map key for `path` built on the same normalization as [`paths_equal`].
pub(crate) fn path_key(path: &Path) -> String {
    path_components(path).join("/")
}

/// Whether `path` is `root` itself or lives somewhere below it, compared
/// with the platform's case rules and after resolving `.`/`..`.
pub(crate) fn path_is_within(path: &Path, root: &Path) -> bool {
    let path = path_components(path);
    let root = path_components(root);
    path.len() >= root.len() && path[..root.len()] == root[..]
}

/// `path` with its `from` prefix replaced by `to`, or `None` when `path` is
/// not inside `from`. Both prefixes compare with the platform's case rules.
pub(crate) fn replace_path_prefix(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let path_normalized = normalize_path(path);
    let from_components = path_components(from);
    let folded = path_components(path);
    if folded.len() < from_components.len()
        || folded[..from_components.len()] != from_components[..]
    {
        return None;
    }
    let mut out = to.to_path_buf();
    for component in path_normalized.components().skip(from_components.len()) {
        out.push(component.as_os_str());
    }
    Some(out)
}

/// Accumulate engine diagnostics into the badge counts, with the same
/// severity mapping the diagnostics panel uses.
fn add_engine_counts(counts: &mut DiagnosticCounts, diagnostics: &[tw_typst_engine::Diagnostic]) {
    for diagnostic in diagnostics {
        counts.add(match diagnostic.severity {
            Severity::Error => lsp_types::DiagnosticSeverity::ERROR,
            Severity::Warning => lsp_types::DiagnosticSeverity::WARNING,
        });
    }
}

/// Convert the entry's engine diagnostics into panel rows against `text`
/// (the entry file's own content). Diagnostics that belong to another file
/// are converted against that file's content via `other_file_text` — the
/// open tab's live buffer when the file is open, its disk content
/// otherwise — so their rows carry a real position and the panel can jump
/// into them. When the other file's content is unavailable (unreadable or
/// binary), the row degrades to informative: it shows the originating path
/// without a position.
fn convert_engine_diagnostics(
    diagnostics: &[tw_typst_engine::Diagnostic],
    text: &str,
    other_file_text: &dyn Fn(&std::path::Path) -> Option<String>,
) -> Vec<DiagEntry> {
    diagnostics
        .iter()
        .map(|d| {
            let target = match (&d.file, &d.range) {
                // Another file's diagnostic is located against that file's
                // own content.
                (Some(file), _) => other_file_target(file, d.range.clone(), other_file_text),
                // A diagnostic without a span has no location to show, but
                // still belongs in the list.
                (None, None) => None,
                // A span that no longer fits the text -- from before the
                // latest edit -- is pulled back onto the text.
                (None, Some(byte_range)) => Some(located(text, byte_range.clone())),
            };
            engine_row(d, target.unwrap_or_else(unpositioned))
        })
        .collect()
}

/// The panel rows for engine diagnostics that belong to files other than
/// the entry itself. The language server reports the entry file only, so
/// these rows are appended to its diagnostics — by construction the two
/// sources never describe the same file twice. A row whose file cannot be
/// read, or that carries no span, stays as a pointer to the file.
fn cross_file_engine_entries(
    diagnostics: &[tw_typst_engine::Diagnostic],
    other_file_text: &dyn Fn(&std::path::Path) -> Option<String>,
) -> Vec<DiagEntry> {
    let mut rows = Vec::new();
    for d in diagnostics {
        let Some(file) = d.file.as_ref() else {
            continue;
        };
        let target =
            other_file_target(file, d.range.clone(), other_file_text).unwrap_or_else(unpositioned);
        rows.push(engine_row(d, target));
    }
    rows
}

/// One panel row for an engine diagnostic, pointing at `target`.
fn engine_row(
    diagnostic: &tw_typst_engine::Diagnostic,
    (range, line_label): (lsp_types::Range, String),
) -> DiagEntry {
    DiagEntry {
        severity: match diagnostic.severity {
            Severity::Error => lsp_types::DiagnosticSeverity::ERROR,
            Severity::Warning => lsp_types::DiagnosticSeverity::WARNING,
        },
        message: diagnostic.message.clone(),
        range,
        line_label,
        file: diagnostic.file.clone(),
    }
}

/// The target of a row that names no position: the diagnostic carries no
/// span, or its file cannot be read. The row keeps the message and the
/// panel shows it without a location.
fn unpositioned() -> (lsp_types::Range, String) {
    (lsp_types::Range::default(), String::new())
}

/// `byte_range` of `text` as the target of a row: the LSP range and the
/// one-based line label. A range that no longer fits `text` is pulled back
/// onto it rather than dropped.
fn located(text: &str, byte_range: std::ops::Range<usize>) -> (lsp_types::Range, String) {
    let range = bridge::clamped_byte_range_to_lsp_range(text, byte_range);
    let line_label = (range.start.line + 1).to_string();
    (range, line_label)
}

/// Convert a byte range in `file` to the target of a row, against that
/// file's content. `None` when the content is unavailable or the
/// diagnostic carries no span.
fn other_file_target(
    file: &std::path::Path,
    byte_range: Option<std::ops::Range<usize>>,
    other_file_text: &dyn Fn(&std::path::Path) -> Option<String>,
) -> Option<(lsp_types::Range, String)> {
    let target = other_file_text(file)?;
    Some(located(&target, byte_range?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_uri_uses_untitled_fallback_and_encodes_paths() {
        assert_eq!(document_uri(None), "file:///untitled.typ");
        let uri = document_uri(Some(Path::new("/tmp/my notes/文档.typ")));
        assert!(uri.starts_with("file:///tmp/my%20notes/"));
        assert!(uri.ends_with(".typ"));
    }

    #[test]
    fn document_root_is_the_parent_directory() {
        assert_eq!(
            document_root(Some(Path::new("/tmp/project/main.typ"))),
            Some(PathBuf::from("/tmp/project"))
        );
        assert_eq!(
            document_root(Some(Path::new("/main.typ"))),
            Some(PathBuf::from("/"))
        );
        assert_eq!(document_root(None), None);
    }

    #[test]
    fn absolute_path_resolves_against_the_working_directory() {
        let resolved = absolute_path(PathBuf::from("relative-doc.typ"));
        assert!(resolved.is_absolute());
        assert_eq!(
            resolved.file_name(),
            Some(std::ffi::OsStr::new("relative-doc.typ"))
        );
    }

    #[test]
    fn path_comparison_resolves_dot_segments_and_platform_case_rules() {
        let base = std::env::temp_dir().join("tw-path-compare");
        let dotted = base.join("a").join("b").join("..").join("doc.typ");
        let clean = base.join("a").join("doc.typ");
        assert_eq!(normalize_path(&dotted), normalize_path(&clean));
        assert!(paths_equal(&dotted, &clean));
        assert!(paths_equal(
            &base.join(".").join("a").join("doc.typ"),
            &clean
        ));
        // A prefix that is only a string prefix is not a directory prefix.
        assert!(!paths_equal(
            &base.join("a").join("doc.typ"),
            &base.join("a").join("doc.typ.bak")
        ));
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            assert!(
                paths_equal(&base.join("Doc.typ"), &base.join("doc.typ")),
                "case-insensitive platforms fold case"
            );
            assert_eq!(
                path_key(&base.join("Doc.typ")),
                path_key(&base.join("doc.typ"))
            );
        } else {
            assert!(
                !paths_equal(&base.join("Doc.typ"), &base.join("doc.typ")),
                "case-sensitive platforms keep case distinct"
            );
        }
        assert!(path_is_within(
            &base.join("a").join("doc.typ"),
            &base.join("a")
        ));
        assert!(!path_is_within(
            &base.join("ab").join("doc.typ"),
            &base.join("a")
        ));
    }

    #[test]
    fn path_prefix_replacement_follows_only_real_directory_boundaries() {
        let base = std::env::temp_dir().join("tw-path-prefix");
        let from = base.join("old");
        let to = base.join("new");
        assert_eq!(
            replace_path_prefix(&from.join("sub").join("x.typ"), &from, &to),
            Some(to.join("sub").join("x.typ"))
        );
        assert_eq!(replace_path_prefix(&from, &from, &to), Some(to.clone()));
        assert_eq!(
            replace_path_prefix(&base.join("older").join("x.typ"), &from, &to),
            None,
            "a sibling sharing a string prefix is not moved"
        );
    }

    #[test]
    fn entry_location_is_relative_to_its_root() {
        let root = std::env::temp_dir().join("tw-entry-root");
        let file = root.join("chapters").join("intro.typ");
        assert_eq!(
            entry_relative_path(Some(&file), Some(&root)),
            Some(PathBuf::from("chapters").join("intro.typ"))
        );
        assert_eq!(entry_relative_path(None, Some(&root)), None);
        assert_eq!(entry_relative_path(Some(&file), None), None);
        assert_eq!(
            entry_relative_path(Some(&std::env::temp_dir().join("outside.typ")), Some(&root)),
            None,
            "a file outside the root cannot name an entry inside it"
        );
    }

    #[test]
    fn uri_comparison_tolerates_encoding_and_slashes() {
        assert!(uris_equivalent(
            "file:///tmp/my%20notes/%E6%96%87.typ",
            "file:///tmp/my notes/文.typ"
        ));
        assert!(uris_equivalent(
            "file:///tmp/work/a.typ",
            "file:///tmp/work\\a.typ"
        ));
        assert!(!uris_equivalent(
            "file:///tmp/work/a.typ",
            "file:///tmp/work/b.typ"
        ));
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            assert!(uris_equivalent(
                "file:///C:/Docs/A.typ",
                "file:///c:/docs/a.typ"
            ));
        }
    }

    #[test]
    fn digest_separates_edited_from_saved_text() {
        let saved = digest("= 标题\n");
        assert_eq!(saved, digest("= 标题\n"), "same text, same digest");
        assert_ne!(saved, digest("= 标题"), "an edit changes the digest");
        assert_ne!(digest("ab"), digest("ba"));
    }

    #[test]
    fn disk_snapshot_stats_the_file_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.typ");
        assert!(DiskSnapshot::stat(&path).is_none(), "missing file");
        std::fs::write(&path, "v1").unwrap();
        let baseline = DiskSnapshot::stat(&path).expect("stated file");
        assert_eq!(baseline, DiskSnapshot::stat(&path).unwrap());
    }

    #[test]
    fn snapshot_differs_only_between_two_known_states() {
        let baseline = DiskSnapshot {
            mtime: None,
            size: 3,
        };
        let same = DiskSnapshot {
            mtime: None,
            size: 3,
        };
        let other = DiskSnapshot {
            mtime: Some(std::time::UNIX_EPOCH),
            size: 3,
        };
        let bigger = DiskSnapshot {
            mtime: None,
            size: 9,
        };
        assert!(!snapshot_differs(Some(baseline), Some(same)));
        assert!(snapshot_differs(Some(baseline), Some(other)), "mtime moved");
        assert!(snapshot_differs(Some(baseline), Some(bigger)), "size moved");
        // A vanished file or a missing baseline is never a change: nothing
        // comparable means nothing to report.
        assert!(!snapshot_differs(Some(baseline), None));
        assert!(!snapshot_differs(None, Some(same)));
        assert!(!snapshot_differs(None, None));
    }

    #[test]
    fn disk_differs_flags_a_rewritten_file_and_a_moved_away_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.typ");
        std::fs::write(&path, "v1").unwrap();
        let baseline = DiskSnapshot::stat(&path).unwrap();
        assert!(!disk_differs(Some(baseline), &path), "untouched file");

        // Another program rewrites the file: either the size or the
        // modification time moves past the snapshot.
        std::fs::write(&path, "a much longer external edit").unwrap();
        assert!(disk_differs(Some(baseline), &path), "rewritten file");

        // The file disappearing is not reported as a content change.
        std::fs::remove_file(&path).unwrap();
        assert!(!disk_differs(Some(baseline), &path), "vanished file");
    }

    #[test]
    fn atomic_document_write_replaces_content_without_leaving_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.typ");
        std::fs::write(&path, "old").unwrap();

        write_document_atomic(&path, "new content").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new content");
        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1, "temp file must be renamed/cleaned up");
    }

    #[test]
    fn atomic_document_write_failure_preserves_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), "original").unwrap();

        assert!(write_document_atomic(&target, "replacement").is_err());

        assert_eq!(
            std::fs::read_to_string(target.join("keep")).unwrap(),
            "original"
        );
        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1, "failed write must remove its temp file");
    }

    #[test]
    fn window_title_marks_unsaved_changes() {
        assert_eq!(window_title("main.typ".to_string(), false), "main.typ");
        assert_eq!(
            window_title("main.typ".to_string(), true),
            "main.typ — 已编辑"
        );
    }

    #[test]
    fn cursor_label_counts_from_one() {
        assert_eq!(cursor_label(0, 0), "行 1，列 1");
        assert_eq!(cursor_label(11, 3), "行 12，列 4");
        assert_eq!(
            cursor_label(u32::MAX, u32::MAX),
            "行 4294967295，列 4294967295"
        );
    }

    #[test]
    fn diagnostic_counts_split_errors_and_warnings() {
        use lsp_types::DiagnosticSeverity as Sev;
        let mut counts = DiagnosticCounts::default();
        for severity in [
            Sev::ERROR,
            Sev::ERROR,
            Sev::WARNING,
            Sev::INFORMATION,
            Sev::HINT,
        ] {
            counts.add(severity);
        }
        assert_eq!(
            counts,
            DiagnosticCounts {
                errors: 2,
                warns: 1
            }
        );
        assert_eq!(counts.total(), 3);
    }

    fn engine_diagnostic(
        severity: Severity,
        message: &str,
        range: Option<std::ops::Range<usize>>,
    ) -> tw_typst_engine::Diagnostic {
        tw_typst_engine::Diagnostic {
            severity,
            message: message.to_string(),
            range,
            file: None,
            hints: Vec::new(),
        }
    }

    fn no_file_text(_: &std::path::Path) -> Option<String> {
        None
    }

    /// Every diagnostic of the entry file becomes a row: one that carries
    /// no span, and one whose span no longer fits the text because it
    /// points into the text as it stood before the latest edit. The stale
    /// span lands on the nearest place that still exists.
    #[test]
    fn engine_rows_keep_diagnostics_without_a_usable_span() {
        // 你 takes bytes 0..3 and one UTF-16 unit, 好 3..6 and one.
        let text = "你好";
        let diagnostics = [
            engine_diagnostic(Severity::Error, "没有范围", None),
            engine_diagnostic(Severity::Warning, "越界", Some(4..99)),
            engine_diagnostic(Severity::Error, "正常", Some(0..3)),
        ];
        let rows = convert_engine_diagnostics(&diagnostics, text, &no_file_text);
        assert_eq!(rows.len(), 3, "no diagnostic is dropped");
        let [no_span, stale, fits] = [&rows[0], &rows[1], &rows[2]];

        assert_eq!(no_span.message, "没有范围");
        assert_eq!(
            no_span.location(),
            "",
            "a row without a span shows no location"
        );
        assert_eq!(stale.location(), "行 1");
        // Byte 4 falls inside 好, 99 past the end: both ends pull back.
        assert_eq!(
            (stale.range.start.line, stale.range.start.character),
            (0, 1)
        );
        assert_eq!((stale.range.end.line, stale.range.end.character), (0, 2));
        assert_eq!(fits.location(), "行 1");
        assert_eq!(
            (fits.range.start.character, fits.range.end.character),
            (0, 1)
        );
    }

    #[test]
    fn cross_file_rows_stay_as_file_pointers_when_the_file_is_unreadable() {
        let file = PathBuf::from("/tmp/lib.typ");
        let mut unreadable = engine_diagnostic(Severity::Error, "读取失败", Some(0..2));
        unreadable.file = Some(file.clone());

        let rows = cross_file_engine_entries(std::slice::from_ref(&unreadable), &no_file_text);
        assert_eq!(rows.len(), 1, "the row outlives its unreadable file");
        assert_eq!(rows[0].file.as_deref(), Some(file.as_path()));
        assert_eq!(rows[0].line_label, "");
        assert_eq!(
            rows[0].location(),
            "lib.typ",
            "the file alone names the row"
        );

        // With the file's text at hand the span is located in it.
        let rows =
            cross_file_engine_entries(std::slice::from_ref(&unreadable), &|_| Some("ab".into()));
        assert_eq!(rows[0].line_label, "1");

        // Diagnostics of the entry file itself are not cross-file rows.
        let own = engine_diagnostic(Severity::Error, "本文件", Some(0..2));
        assert!(cross_file_engine_entries(&[own], &no_file_text).is_empty());
    }

    #[test]
    fn zoom_targets_follow_focus() {
        assert_eq!(ZoomTarget::for_focus(true), ZoomTarget::Editor);
        assert_eq!(ZoomTarget::for_focus(false), ZoomTarget::Preview);
    }

    fn position_at(line: u32) -> lsp_types::Position {
        lsp_types::Position { line, character: 0 }
    }

    #[test]
    fn cursor_history_walks_back_and_forward() {
        let mut history = CursorHistory::default();
        assert!(history.back(position_at(9)).is_none(), "empty history");

        // Jump 0 -> 5 -> 10 records the two departure points.
        history.record(position_at(0));
        history.record(position_at(5));
        assert!(
            history.forward(position_at(10)).is_none(),
            "nothing is forward before the first back"
        );
        assert_eq!(history.back(position_at(10)), Some(position_at(5)));
        assert_eq!(history.back(position_at(5)), Some(position_at(0)));
        assert!(
            history.back(position_at(0)).is_none(),
            "both recorded steps are used up"
        );
        assert_eq!(history.forward(position_at(0)), Some(position_at(5)));
        assert_eq!(history.forward(position_at(5)), Some(position_at(10)));
        assert!(history.forward(position_at(10)).is_none());
    }

    #[test]
    fn cursor_history_collapses_consecutive_duplicates() {
        let mut history = CursorHistory::default();
        history.record(position_at(3));
        history.record(position_at(3));
        history.record(position_at(3));
        assert_eq!(
            history.back(position_at(3)),
            Some(position_at(3)),
            "one entry, not three"
        );
    }

    #[test]
    fn a_new_jump_clears_the_forward_stack() {
        let mut history = CursorHistory::default();
        history.record(position_at(0));
        assert_eq!(history.back(position_at(5)), Some(position_at(0)));
        history.record(position_at(5));
        history.record(position_at(20));
        assert!(
            history.forward(position_at(20)).is_none(),
            "stale forward steps are gone after jumping somewhere new"
        );
    }

    #[test]
    fn cursor_history_caps_at_the_limit() {
        let mut history = CursorHistory::default();
        for line in 0..(CURSOR_HISTORY_LIMIT + 5) as u32 {
            history.record(position_at(line));
        }
        assert_eq!(history.back.len(), CURSOR_HISTORY_LIMIT);
        assert_eq!(
            history.back[0].line, 5,
            "the oldest entries fell off the front"
        );
    }
}
