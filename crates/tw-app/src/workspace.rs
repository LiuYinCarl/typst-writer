//! The main workspace: a unified title bar, a split of editor and preview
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
//! The pure text transforms these handlers apply live in `format.rs`,
//! `insert.rs` and `outline.rs`, which deliberately touch no GPUI types.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, EventEmitter,
    Focusable as _, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, PromptButton, PromptLevel, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_base::motion::{Presence, Transition};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, EditorState, InputEvent, InputState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{
    ActiveTheme, Selectable as _, Sizable as _, WindowExt as _, h_flex, h_resizable,
    resizable_panel, v_flex,
};
use tw_editor_core::DocStats;
use tw_symbols::SymbolCatalog;
use tw_typst_engine::{Engine, EngineError, EngineEvent, Severity};

use crate::bridge;
use crate::controls::{
    FOOTER_HEIGHT, PANEL_HEADER_HEIGHT, SMALL_TEXT, pane_footer, with_zoom_gestures, zoom_stepper,
};
use crate::diagnostics_panel::DiagEntry;
use crate::export;
use crate::outline::OutlineEntry;
use crate::settings::{self, PreviewSide, Settings};
use crate::title_bar::document_title;
use crate::{
    About, AlignCenter, AlignLeft, AlignRight, BlockMath, Blockquote, BulletList, ClearFormatting,
    ClearRecentFiles, Close, CodeBlock, CursorBack, CursorForward, ExportHtml, ExportPdf,
    ExportPng, Find, GotoLine, GotoOutline, Heading1, Heading2, Heading3, HeadingDemote,
    HeadingPromote, InlineMath, InsertHorizontalRule, InsertImage, InsertLink, InsertOutline,
    InsertTable, New, NewFromTemplate, Open, OpenRecent, OpenTypstDocs, OrderedList,
    PinPreviewEntry, PinTreeRoot, Quit, RefreshPreview, Replace, RevealInFinder, Save, SaveAs,
    SetThemeDark, SetThemeLight, SetThemeSystem, TextColor, ToggleAutoSave, ToggleBold,
    ToggleDiagnostics, ToggleHighlight, ToggleItalic, ToggleLineNumbers, ToggleLivePreview,
    TogglePreviewSide, ToggleScrollSync, ToggleSoftWrap, ToggleSplit, ToggleStrike, ToggleSymbols,
    ToggleTree, ToggleUnderline, UnpinPreviewEntry, UnpinTreeRoot, ViewSwitches, ZoomIn, ZoomOut,
    ZoomReset,
};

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
    /// Count one diagnostic of the given LSP severity (1 = error,
    /// 2 = warning; anything else is not shown in the badge).
    pub fn add(&mut self, severity: u8) {
        match severity {
            1 => self.errors += 1,
            2 => self.warns += 1,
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
/// How many positions the cursor history keeps in each direction.
const CURSOR_HISTORY_LIMIT: usize = 50;

/// Browser-style cursor navigation history. `record` pushes the position a
/// jump departs from onto the back stack (consecutive duplicates collapse,
/// the stack caps at [`CURSOR_HISTORY_LIMIT`], and going somewhere new
/// clears the forward stack); `back` and `forward` trade entries between
/// the two stacks around the current position.
#[derive(Debug, Default)]
pub(crate) struct CursorHistory {
    back: Vec<lsp_types::Position>,
    forward: Vec<lsp_types::Position>,
}

/// Push onto a history stack, forgetting the oldest entry past the cap.
fn push_capped(stack: &mut Vec<lsp_types::Position>, pos: lsp_types::Position) {
    stack.push(pos);
    if stack.len() > CURSOR_HISTORY_LIMIT {
        stack.remove(0);
    }
}

impl CursorHistory {
    /// Remember `pos` as the place the next jump departs from.
    fn record(&mut self, pos: lsp_types::Position) {
        if self.back.last() == Some(&pos) {
            return;
        }
        push_capped(&mut self.back, pos);
        self.forward.clear();
    }

    /// The position to return to, keeping `current` one `forward` away.
    fn back(&mut self, current: lsp_types::Position) -> Option<lsp_types::Position> {
        let pos = self.back.pop()?;
        push_capped(&mut self.forward, current);
        Some(pos)
    }

    /// The position to return to, keeping `current` one `back` away.
    fn forward(&mut self, current: lsp_types::Position) -> Option<lsp_types::Position> {
        let pos = self.forward.pop()?;
        push_capped(&mut self.back, current);
        Some(pos)
    }
}

/// One open document behind a tab: its own editor state (rope buffer plus
/// undo history), save state, language-server entry and the pipeline
/// artifacts (compiled pages, diagnostics, outline) the panes display.
/// Everything the editor, preview and status surfaces show belongs to the
/// active entry of the workspace's document list.
pub(crate) struct OpenDocument {
    /// Stable identity across list mutations, so async confirmations can
    /// name a tab without holding an index.
    pub id: u64,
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
    pub stats: tw_editor_core::DocStats,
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
}

impl OpenDocument {
    /// The document's current text snapshot.
    fn editor_text(&self, cx: &App) -> String {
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

/// Line and column of the editor caret, shown in the editor footer. A view
/// of its own, so moving the caret redraws this label and not the workspace.
pub struct CursorStatus {
    editor: Entity<EditorState>,
    _subscription: Subscription,
}

impl CursorStatus {
    fn new(editor: Entity<EditorState>, cx: &mut Context<Self>) -> Self {
        // The editor reports every caret move, so observing it keeps the
        // label current without the workspace re-rendering.
        let subscription = cx.observe(&editor, |_, _, cx| cx.notify());
        Self {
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
}

impl Render for CursorStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let position = self.editor.read(cx).cursor_position();
        div()
            .debug_selector(|| "cursor-status".into())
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
    /// Whether the editor is split into two horizontal groups. The
    /// secondary group is window-session state like the pin: it names
    /// documents of one editing session, and restoring it across launches
    /// would point at tabs that no longer exist.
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
    /// How many untitled documents have been created; mints unique
    /// synthetic URIs and tab labels.
    untitled_count: usize,
    /// Last id handed out by [`Self::open_document_tab`].
    next_document_id: u64,
    pub(crate) cursor_status: Entity<CursorStatus>,
    pub(crate) symbol_query: Entity<InputState>,
    pub(crate) engine: Arc<Engine>,
    pub(crate) lsp: Option<crate::providers::ConnectedLsp>,
    pub(crate) lsp_bridge_ready: bool,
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
    pub(crate) scroll_sync_version: u64,
    /// Bumped on every observed preview wheel scroll; the reverse follow's
    /// debounce timer only acts when its captured version is still the
    /// newest one.
    pub(crate) reverse_scroll_version: u64,
    /// Preview scroll offset when the current wheel burst started, so a
    /// burst that never moved the viewport (wheeling at a scroll edge, a
    /// horizontal swipe) does not scroll the editor when its debounce fires.
    pub(crate) reverse_scroll_baseline_y: f64,
    pub(crate) settings: Settings,
    pub(crate) settings_path: Option<PathBuf>,
    settings_save_generation: u64,
    pub(crate) catalog: SymbolCatalog,
    pub(crate) usage: tw_symbols::UsageStore,
    pub(crate) usage_path: Option<PathBuf>,
    pub(crate) selected_category: Option<tw_symbols::Category>,
    pub(crate) inserted_symbol: Option<InsertedSymbol>,
    inserted_symbol_generation: u64,
    pub(crate) command_notice: Option<CommandNotice>,
    command_notice_generation: u64,
    /// Until-instant while the「已自动保存」note is showing in the status
    /// bar, cleared by its own timer.
    pub(crate) auto_saved_note_until: Option<Instant>,
    /// Mounted「新建自模板」picker, `None` while closed.
    pub(crate) template_picker: Option<Entity<crate::template_dialog::TemplatePicker>>,
    /// Mounted「文字颜色」palette, `None` while closed.
    pub(crate) color_palette: Option<Entity<crate::color_palette::ColorPaletteOverlay>>,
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
    /// Folder the directory tree is pinned to by hand (「固定目录树根…」),
    /// sitting above the pinned entry and the active document in the tree
    /// root's priority chain. Window-session state like [`Self::pinned_entry`]:
    /// it names one folder of one editing session and is not persisted.
    pub(crate) pinned_tree_root: Option<PathBuf>,
    /// Compile artifacts of a pinned entry whose tab is closed. Such an
    /// entry compiles from disk, and no [`OpenDocument`] exists to carry its
    /// pages and jump data, so workspace-level slots hold them; they are
    /// cleared whenever the pin starts, ends or regains a tab.
    pub(crate) pinned_pages: Vec<Arc<gpui::RenderImage>>,
    pub(crate) pinned_page_sizes: Vec<(f64, f64)>,
    pub(crate) pinned_last_output: Option<Arc<tw_typst_engine::CompileOutput>>,
    pub(crate) pinned_status: CompileStatus,
    pub(crate) pinned_engine_diagnostics: Vec<tw_typst_engine::Diagnostic>,
    /// Engine submission token the newest compile request carries; the
    /// reverse follow only consumes jump data of this newest submission.
    pub(crate) latest_submission: u64,
    /// Bumped whenever the active document changes or a document is
    /// replaced, so stale async work (image inserts, auto-save) can tell.
    document_generation: u64,
    pending_open: Option<PathBuf>,
    pending_save_as: Option<PathBuf>,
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
        let app_settings = settings_path
            .as_deref()
            .map(settings::load)
            .unwrap_or_default();
        let usage = usage_path
            .as_deref()
            .map(tw_symbols::UsageStore::load)
            .unwrap_or_default();

        let editor = Self::create_editor_state(
            app_settings.line_numbers,
            app_settings.soft_wrap,
            DEFAULT_DOC,
            window,
            cx,
        );
        let symbol_query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索符号"));
        let cursor_status = cx.new(|cx| CursorStatus::new(editor.clone(), cx));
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
            documents: vec![OpenDocument {
                id: 1,
                editor,
                line_numbers: app_settings.line_numbers,
                soft_wrap: app_settings.soft_wrap,
                file_path: None,
                untitled_ordinal: Some(1),
                lsp_uri: untitled_uri(1),
                lsp_open: false,
                dirty: false,
                saved_digest: Some(digest(DEFAULT_DOC)),
                disk_snapshot: None,
                external_changed: false,
                changed_version: 1,
                compiled_version: 0,
                stats: DocStats::of_str(DEFAULT_DOC),
                engine_diagnostics: Vec::new(),
                lsp_diagnostics: Vec::new(),
                last_output: None,
                compile_status: CompileStatus::Compiling,
                pages: Vec::new(),
                page_sizes: Vec::new(),
                outline_entries: Vec::new(),
                cursor_history: CursorHistory::default(),
            }],
            active: 0,
            split_open: false,
            secondary_active: None,
            focused_pane: PaneFocus::Primary,
            untitled_count: 1,
            next_document_id: 1,
            cursor_status,
            symbol_query,
            engine,
            lsp: None,
            lsp_bridge_ready: false,
            page_bounds: Arc::new(Mutex::new(Vec::new())),
            preview_scroll: gpui::ScrollHandle::new(),
            synced_cursor_byte: None,
            scheduled_cursor_byte: None,
            scroll_sync_version: 0,
            reverse_scroll_version: 0,
            reverse_scroll_baseline_y: 0.0,
            preview_width: Arc::new(Mutex::new(None)),
            settings: app_settings,
            settings_path,
            settings_save_generation: 0,
            catalog: SymbolCatalog::build(),
            usage,
            usage_path,
            selected_category: None,
            inserted_symbol: None,
            inserted_symbol_generation: 0,
            command_notice: None,
            command_notice_generation: 0,
            auto_saved_note_until: None,
            template_picker: None,
            color_palette: None,
            goto_dialog: None,
            link_dialog: None,
            table_dialog: None,
            tree_state,
            tree_model: crate::tree_panel::TreeModel::default(),
            tree_highlight: None,
            outline_open: false,
            window_title: String::new(),
            pinned_entry: None,
            pinned_tree_root: None,
            pinned_pages: Vec::new(),
            pinned_page_sizes: Vec::new(),
            pinned_last_output: None,
            pinned_status: CompileStatus::Compiling,
            pinned_engine_diagnostics: Vec::new(),
            latest_submission: default_submission,
            document_generation: 0,
            pending_open: None,
            pending_save_as: None,
            pending_pdf: None,
        };
        this.subscribe_document(0, cx);

        // Prune stale recent entries once at startup. The disk is only
        // touched when the loaded list was non-empty and pruning actually
        // removed something, so a clean start never writes.
        if !this.settings.recent_files.is_empty() && this.settings.prune_recent_files() {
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
                    doc.file_path = Some(path.clone());
                    doc.lsp_uri = document_uri(Some(path.as_path()));
                    doc.stats = DocStats::of_str(&text);
                    doc.saved_digest = Some(digest(&text));
                    doc.disk_snapshot = DiskSnapshot::stat(&path);
                    doc.line_numbers = line_numbers;
                    doc.soft_wrap = soft_wrap;
                    doc.editor.update(cx, |ed, cx| {
                        ed.set_value(text.clone(), window, cx);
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
        this.active_doc_mut().outline_entries = crate::outline::outline(&text);

        this.spawn_engine_pump(cx);
        this.spawn_lsp(cx);
        this
    }

    /// The view switches a tab for `path` starts out with: the remembered
    /// override of the document's path when one exists, the global defaults
    /// otherwise (and always for an untitled document).
    fn seed_view_switches(&self, path: Option<&Path>) -> (bool, bool) {
        match path.and_then(|path| self.settings.view_override(path)) {
            Some((line_numbers, soft_wrap)) => (line_numbers, soft_wrap),
            None => (self.settings.line_numbers, self.settings.soft_wrap),
        }
    }

    /// A fresh editor state for a document, seeded with the view switches
    /// the caller resolved for it: those switches only decide how a new tab
    /// starts out, the tabs keep their own state afterwards.
    fn create_editor_state(
        line_numbers: bool,
        soft_wrap: bool,
        content: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        cx.new(|cx| {
            EditorState::new(window, cx)
                .language("typst")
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

    /// Index of the open tab showing the pinned file, if the pinned file is
    /// open at all.
    pub(crate) fn pinned_doc_index(&self) -> Option<usize> {
        let pinned = self.pinned_entry.as_deref()?;
        self.documents
            .iter()
            .position(|doc| doc.file_path.as_deref() == Some(pinned))
    }

    /// Whether the preview entry coincides with the focused group's
    /// document. Only then do the editor caret and the compiled output
    /// share one byte space, so the cursor-follow, the reverse scroll sync
    /// and the editor squiggles are confined to this case.
    pub(crate) fn entry_on_active_tab(&self) -> bool {
        self.entry_on_doc(self.focus_doc_index())
    }

    /// Pages the preview pane shows: the pinned entry's when one is pinned
    /// (its own tab's slots, or the workspace-level slots while the entry
    /// compiles from disk), the focused document's otherwise.
    pub(crate) fn entry_pages(&self) -> &[Arc<gpui::RenderImage>] {
        match self.pinned_doc_index() {
            Some(ix) => &self.documents[ix].pages,
            None if self.pinned_entry.is_some() => &self.pinned_pages,
            None => &self.focus_doc().pages,
        }
    }

    /// Typographic page sizes behind [`Self::entry_pages`].
    pub(crate) fn entry_page_sizes(&self) -> &[(f64, f64)] {
        match self.pinned_doc_index() {
            Some(ix) => &self.documents[ix].page_sizes,
            None if self.pinned_entry.is_some() => &self.pinned_page_sizes,
            None => &self.focus_doc().page_sizes,
        }
    }

    /// Compiled output backing the preview jumps: the entry's, per
    /// [`Self::entry_pages`].
    pub(crate) fn entry_output(&self) -> Option<Arc<tw_typst_engine::CompileOutput>> {
        match self.pinned_doc_index() {
            Some(ix) => self.documents[ix].last_output.clone(),
            None if self.pinned_entry.is_some() => self.pinned_last_output.clone(),
            None => self.focus_doc().last_output.clone(),
        }
    }

    /// Compile status the status surfaces report: the entry's.
    pub(crate) fn entry_status(&self) -> &CompileStatus {
        match self.pinned_doc_index() {
            Some(ix) => &self.documents[ix].compile_status,
            None if self.pinned_entry.is_some() => &self.pinned_status,
            None => &self.focus_doc().compile_status,
        }
    }

    /// Engine diagnostics of the entry's newest compile.
    pub(crate) fn entry_engine_diagnostics(&self) -> &[tw_typst_engine::Diagnostic] {
        match self.pinned_doc_index() {
            Some(ix) => &self.documents[ix].engine_diagnostics,
            None if self.pinned_entry.is_some() => &self.pinned_engine_diagnostics,
            None => &self.focus_doc().engine_diagnostics,
        }
    }

    /// The「设为预览入口」command: pin the active document as the preview
    /// compile entry. Untitled documents have no path to pin and report a
    /// hint instead. Pinning compiles the pinned file right away, so the
    /// preview switches to it even while live preview is paused.
    fn pin_preview_entry(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let Some(path) = self.focus_doc().file_path.clone() else {
            self.show_command_notice(
                "未存储的文档无法设为预览入口，请先存储",
                NoticeKind::Error,
                cx,
            );
            return;
        };
        if self.pinned_entry.as_deref() == Some(path.as_path()) {
            return;
        }
        self.pinned_entry = Some(path);
        self.clear_pinned_slots();
        self.reset_preview_follow();
        self.submit_entry(cx);
        cx.notify();
    }

    /// The「取消固定预览入口」command: back to the active document as the
    /// entry, recompiling it immediately.
    fn unpin_preview_entry(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if self.pinned_entry.take().is_none() {
            return;
        }
        self.clear_pinned_slots();
        self.reset_preview_follow();
        self.focus_doc_mut().compile_status = CompileStatus::Compiling;
        self.submit_entry(cx);
        cx.notify();
    }

    /// Reset the workspace-level slots of a closed pinned entry. Stale
    /// output must never survive a pin change.
    fn clear_pinned_slots(&mut self) {
        self.pinned_pages.clear();
        self.pinned_page_sizes.clear();
        self.pinned_last_output = None;
        self.pinned_status = CompileStatus::Compiling;
        self.pinned_engine_diagnostics.clear();
    }

    /// Reset the preview follow state for a newly targeted compile entry:
    /// the viewport returns to the top, and pending forward and reverse
    /// syncs die with the output they were aimed at.
    fn reset_preview_follow(&mut self) {
        self.page_bounds.lock().unwrap().clear();
        self.preview_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
        self.synced_cursor_byte = None;
        self.scheduled_cursor_byte = None;
        self.reverse_scroll_version += 1;
        self.reverse_scroll_baseline_y = 0.0;
    }

    /// Wire one document's editor into the workspace pipelines: content
    /// changes drive stats, engine and language-server updates, and caret
    /// moves drive the preview follow.
    fn subscribe_document(&mut self, ix: usize, cx: &mut Context<Self>) {
        let editor = self.documents[ix].editor.clone();
        cx.subscribe(&editor, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.on_editor_changed(ix, cx);
            }
        })
        .detach();
        // Caret moves surface as editor notifications (there is no dedicated
        // selection event), the same signal the status bar's cursor label
        // observes. They drive the preview scroll follow of the focused
        // group's document.
        cx.observe(&editor, move |this, _, cx| {
            if this.focus_doc_index() == ix {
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
                let pages = output
                    .pages
                    .iter()
                    .map(bridge::page_to_render_image)
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap_or_default();
                let sizes = output
                    .pages
                    .iter()
                    // Page size in typographic points; independent of
                    // pixel_per_pt so preview math never depends on the
                    // render resolution.
                    .map(|p| (p.width_pt, p.height_pt))
                    .collect::<Vec<_>>();
                let version = output.version;
                let submission = output.submission;
                let diagnostics = output.diagnostics.clone();
                let status = if output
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
                let output = Arc::clone(&output);
                this.update(cx, |this, cx| {
                    // An in-flight compile from a previous document or an
                    // older edit must not overwrite the newer state.
                    if submission < this.latest_submission {
                        return;
                    }
                    let page_count = pages.len();
                    // The output belongs to the preview entry: the pinned
                    // document's own slots while its tab is open, the
                    // workspace-level slots while it compiles from disk, and
                    // the active document's when nothing is pinned.
                    match this.pinned_doc_index() {
                        Some(ix) => {
                            let doc = &mut this.documents[ix];
                            doc.compiled_version = version;
                            doc.pages = pages;
                            doc.page_sizes = sizes;
                            doc.last_output = Some(output);
                            doc.compile_status = status;
                            doc.engine_diagnostics = diagnostics;
                        }
                        None if this.pinned_entry.is_some() => {
                            this.pinned_pages = pages;
                            this.pinned_page_sizes = sizes;
                            this.pinned_last_output = Some(output);
                            this.pinned_status = status;
                            this.pinned_engine_diagnostics = diagnostics;
                        }
                        None => {
                            let doc = this.focus_doc_mut();
                            doc.compiled_version = version;
                            doc.pages = pages;
                            doc.page_sizes = sizes;
                            doc.last_output = Some(output);
                            doc.compile_status = status;
                            doc.engine_diagnostics = diagnostics;
                        }
                    }
                    *this.page_bounds.lock().unwrap() = vec![None; page_count];
                    // Squiggles only when the compiled entry describes the
                    // text on screen: the pinned entry's diagnostics speak
                    // another file's byte space.
                    if !this.lsp_bridge_ready && this.entry_on_active_tab() {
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
                    // disk: edits have settled, and the moment also follows
                    // tab switches, pin changes and refresh commands. The UI
                    // toolkit keeps window-activation notifications private,
                    // so compile landings stand in for re-focus checks.
                    this.refresh_external_changes(cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn spawn_lsp(&mut self, cx: &mut Context<Self>) {
        let config = tw_lsp::ClientConfig::default();
        let spawned = tw_lsp::spawn(config);
        let (client, events) = match spawned {
            Ok(pair) => pair,
            Err(_) => return,
        };
        let uri = self.active_doc().lsp_uri.clone();
        let root_path = self
            .active_doc()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|path| !path.as_os_str().is_empty())
            .and_then(Path::to_str);
        if let Err(error) = client.initialize(root_path) {
            log::warn!("tw-app: tinymist initialize failed: {error}");
            return;
        }
        let text = self.editor_text(cx);
        client.did_open(&uri, &text);
        self.active_doc_mut().lsp_open = true;

        // Wire the tinymist-backed providers into the editor (completion,
        // hover, go-to-definition).
        let ix = self.active;
        self.install_lsp_providers(ix, client.clone(), uri.clone(), cx);

        self.lsp = Some(crate::providers::ConnectedLsp { client });
        self.lsp_bridge_ready = true;

        // Pump tinymist notifications into the UI.
        let (tx, rx) = mpsc::unbounded::<tw_lsp::LspEvent>();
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
                this.update(cx, |this, cx| this.on_lsp_event(event, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn on_lsp_event(&mut self, event: tw_lsp::LspEvent, cx: &mut Context<Self>) {
        match event {
            tw_lsp::LspEvent::PublishDiagnostics {
                uri,
                version,
                diagnostics,
            } => {
                // Tinymist keeps an entry per open document, so results are
                // routed to their own document, not blindly to the active
                // one; only the active document repaints the editor
                // squiggles.
                let Some(ix) = self.documents.iter().position(|doc| doc.lsp_uri == uri) else {
                    return;
                };
                // Ignore diagnostics left over from an older edit version.
                // Tinymist reports batching latency, so results can arrive
                // after the editor has moved on.
                if version.is_some_and(|version| {
                    version < 0 || Some(version as u64) != Some(self.documents[ix].changed_version)
                }) {
                    return;
                }
                self.documents[ix].lsp_diagnostics = diagnostics
                    .iter()
                    .map(|d| DiagEntry {
                        severity: d.severity.unwrap_or(2),
                        message: d.message.clone(),
                        range: lsp_range(d.range),
                        line_label: d
                            .range
                            .start
                            .line
                            .checked_add(1)
                            .map(|l| l.to_string())
                            .unwrap_or_default(),
                        file: None,
                    })
                    .collect();
                // Every group's editor paints its own document's results,
                // so both visible tabs stay current.
                if self.doc_on_screen(ix) && self.lsp_bridge_ready {
                    let text = self.documents[ix].editor_text(cx);
                    self.apply_doc_diagnostics(ix, &text, cx);
                }
                cx.notify();
            }
            tw_lsp::LspEvent::ServerMessage { .. } => {}
            tw_lsp::LspEvent::Exited(_) => {
                self.lsp = None;
                self.lsp_bridge_ready = false;
                for doc in &mut self.documents {
                    doc.lsp_open = false;
                    doc.lsp_diagnostics.clear();
                }
                self.clear_lsp_providers(cx);
                let ix = self.focus_doc_index();
                let text = self.documents[ix].editor_text(cx);
                self.apply_doc_diagnostics(ix, &text, cx);
                cx.notify();
            }
        }
    }

    fn install_lsp_providers(
        &self,
        ix: usize,
        client: tw_lsp::ClientHandle,
        uri: String,
        cx: &mut Context<Self>,
    ) {
        let bridge = std::rc::Rc::new(crate::providers::LspBridge { client, uri });
        self.documents[ix].editor.update(cx, |ed, cx| {
            let lsp = ed.lsp_mut();
            lsp.completion_provider = Some(bridge.clone());
            lsp.hover_provider = Some(bridge.clone());
            lsp.definition_provider = Some(bridge.clone());
            lsp.semantic_tokens_provider = Some(bridge.clone());
            ed.refresh(cx);
        });
    }

    fn clear_lsp_providers(&self, cx: &mut Context<Self>) {
        for doc in &self.documents {
            doc.editor.update(cx, |ed, cx| {
                let lsp = ed.lsp_mut();
                lsp.completion_provider = None;
                lsp.hover_provider = None;
                lsp.definition_provider = None;
                lsp.semantic_tokens_provider = None;
                ed.refresh(cx);
            });
        }
    }

    /// Make sure the language server has an open entry for document `ix`
    /// under its current URI, closing a stale entry first when the path
    /// changed. `didOpen`/`didClose` stay balanced per document: switching
    /// tabs never closes an entry, so cross-file imports keep resolving.
    fn lsp_sync_document_uri(&mut self, ix: usize, text: &str, cx: &mut Context<Self>) {
        let uri = match self.documents[ix].file_path.as_deref() {
            Some(path) => document_uri(Some(path)),
            None => self.documents[ix].lsp_uri.clone(),
        };
        let Some(lsp) = self.lsp.as_ref() else {
            self.documents[ix].lsp_uri = uri;
            return;
        };
        let old_uri = self.documents[ix].lsp_uri.clone();
        if self.documents[ix].lsp_open && old_uri != uri {
            lsp.client.did_close(&old_uri);
            self.documents[ix].lsp_open = false;
        }
        self.documents[ix].lsp_uri = uri.clone();
        if !self.documents[ix].lsp_open {
            lsp.client.did_open(&uri, text);
            self.documents[ix].lsp_open = true;
        }
        // Every group showing the document wires its own providers: the
        // bridge is per editor and speaks this document's URI.
        if self.doc_on_screen(ix) {
            self.install_lsp_providers(ix, lsp.client.clone(), uri, cx);
        }
    }

    /// Tell the language server a document tab is gone, keeping
    /// `didOpen`/`didClose` balanced.
    fn lsp_close_document(&mut self, ix: usize) {
        let Some(doc) = self.documents.get(ix) else {
            return;
        };
        if !doc.lsp_open {
            return;
        }
        if let Some(lsp) = self.lsp.as_ref() {
            lsp.client.did_close(&doc.lsp_uri);
        }
        self.documents[ix].lsp_open = false;
    }

    /// The focused document's current text.
    pub fn editor_text(&self, cx: &App) -> String {
        self.focus_doc().editor.read(cx).value().to_string()
    }

    /// Compile the current preview entry and wake the thread. This owns the
    /// engine's disk root as well: it must describe the entry's directory so
    /// the entry's own imports resolve, which matters as soon as a pin
    /// points the entry away from the active tab.
    fn submit_entry(&mut self, cx: &Context<Self>) -> u64 {
        let (text, buffers, root) = self.entry_compile_inputs(cx);
        self.engine.set_root_dir(root);
        let submission = self.engine.submit_with_buffers(text, buffers);
        self.latest_submission = submission;
        submission
    }

    /// Source, shadow buffers and disk root of the current preview entry.
    /// With a pin the entry is the pinned file -- its tab's live buffer when
    /// the tab is open, its disk content otherwise -- and open tabs under
    /// the entry's directory shadow their disk copies, so an imported file
    /// being edited reflects without a save. Without a pin the entry is the
    /// active document, exactly as before the pin existed.
    fn entry_compile_inputs(&self, cx: &App) -> (String, Vec<(String, String)>, Option<PathBuf>) {
        let Some(pinned) = self.pinned_entry.clone() else {
            let doc = self.focus_doc();
            return (
                doc.editor_text(cx),
                Vec::new(),
                document_root(doc.file_path.as_deref()),
            );
        };
        let text = match self.pinned_doc_index() {
            Some(ix) => self.documents[ix].editor_text(cx),
            None => std::fs::read_to_string(&pinned).unwrap_or_default(),
        };
        let buffers = self.open_buffer_shadows(&pinned, cx);
        (text, buffers, document_root(Some(&pinned)))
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
                if path == entry {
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
        self.command_notice_generation += 1;
        let generation = self.command_notice_generation;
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
                if this.command_notice_generation == generation {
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

    /// The folder the directory tree is manually pinned to, exposed for UI
    /// verification of the「固定目录树根」chain.
    #[doc(hidden)]
    pub fn pinned_tree_root_for_testing(&self) -> Option<PathBuf> {
        self.pinned_tree_root.clone()
    }

    /// Error and warning counts for whichever diagnostics source is live,
    /// scoped to the preview entry like the diagnostics panel.
    pub(crate) fn diagnostic_counts(&self) -> DiagnosticCounts {
        let mut counts = DiagnosticCounts::default();
        match self.pinned_doc_index() {
            Some(ix) => {
                let doc = &self.documents[ix];
                if self.lsp_bridge_ready {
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
                add_engine_counts(&mut counts, &self.pinned_engine_diagnostics);
            }
            None => {
                let doc = self.focus_doc();
                if self.lsp_bridge_ready {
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

        // Only a document visible in either group can receive edits; guard
        // the pipelines anyway so a programmatic change to a background tab
        // cannot hijack the engine or the language server.
        if self.doc_on_screen(ix) {
            // Live preview off pauses the compile pipeline; the language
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
            if let Some(lsp) = self.lsp.as_ref() {
                lsp.client
                    .did_change(&self.documents[ix].lsp_uri, version as i32, &text);
            }
        }

        // Debounced follow-up: nothing to do for tinymist (it pushes
        // diagnostics), but if it is absent we surface engine diagnostics on
        // the editor squiggles as soon as the compile lands.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COMPILE_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this
                    .documents
                    .get(ix)
                    .is_some_and(|doc| doc.changed_version == version)
                    && ix == this.focus_doc_index()
                    && !this.lsp_bridge_ready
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
            this.update(cx, |this, cx| this.auto_save_if_due(ix, version, cx))
                .ok();
        })
        .detach();
        // Debounced outline refresh: the sidebar re-parses the document only
        // once typing has settled for a moment.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COMPILE_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this
                    .documents
                    .get(ix)
                    .is_some_and(|doc| doc.changed_version == version)
                {
                    let text = this.documents[ix].editor_text(cx);
                    this.documents[ix].outline_entries = crate::outline::outline(&text);
                    if ix == this.active && this.outline_open {
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Auto-save timer fired: write the document back to its file when it
    /// still carries unsaved changes and auto-save is enabled. Untitled
    /// documents have no destination and are never written. The write is
    /// deliberately silent: the input path already keeps the engine and the
    /// language server current, so no document reset or recompile follows.
    fn auto_save_if_due(&mut self, ix: usize, version: u64, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.get(ix) else {
            return;
        };
        if doc.changed_version != version || !doc.dirty || !self.settings.auto_save {
            return;
        }
        // An external change is pending: writing back would silently decide
        // the conflict against the disk content. The status-bar note stays up
        // until the user reloads, keeps their version or saves explicitly,
        // and auto-save resumes from whichever choice was made.
        if doc.external_changed {
            return;
        }
        let Some(path) = doc.file_path.clone() else {
            return;
        };
        let text = doc.editor_text(cx);
        let write_text = text.clone();
        let write_path = path.clone();
        let generation = self.document_generation;
        let task =
            cx.background_spawn(async move { write_document_atomic(&write_path, &write_text) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                // A newer edit, document switch or Save As owns the state now.
                let unchanged = this.documents.get(ix).is_some_and(|doc| {
                    doc.changed_version == version
                        && doc.file_path.as_deref() == Some(path.as_path())
                });
                if !unchanged || this.document_generation != generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        let doc = &mut this.documents[ix];
                        doc.saved_digest = Some(digest(&text));
                        doc.dirty = false;
                        doc.disk_snapshot = DiskSnapshot::stat(&path);
                        this.flash_auto_saved(cx);
                    }
                    Err(error) => {
                        this.show_command_notice(
                            format!("自动保存失败：{error}"),
                            NoticeKind::Error,
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Show the「已自动保存」note in the status bar, then clear it once it
    /// has been on screen long enough to read.
    fn flash_auto_saved(&mut self, cx: &mut Context<Self>) {
        self.auto_saved_note_until = Some(cx.background_executor().now() + AUTO_SAVE_NOTE);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTO_SAVE_NOTE).await;
            this.update(cx, |this, cx| {
                this.auto_saved_note_until = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Paint document `ix`'s diagnostics onto its own editor: language
    /// server results while the bridge is live, otherwise the entry's
    /// engine diagnostics -- and those only while the entry's compiled
    /// output describes this document's text (see
    /// [`Self::entry_on_doc`]).
    fn apply_doc_diagnostics(&mut self, ix: usize, text: &str, cx: &mut Context<Self>) {
        let doc = &self.documents[ix];
        let source = if self.lsp_bridge_ready {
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
                    let range = d.range.clone()?;
                    let lsp = bridge::byte_range_to_lsp_range(text, range)?;
                    let severity = match d.severity {
                        Severity::Error => 1,
                        Severity::Warning => 2,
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
                let sev = match severity {
                    1 => lsp_types::DiagnosticSeverity::ERROR,
                    2 => lsp_types::DiagnosticSeverity::WARNING,
                    3 => lsp_types::DiagnosticSeverity::INFORMATION,
                    4 => lsp_types::DiagnosticSeverity::HINT,
                    _ => lsp_types::DiagnosticSeverity::INFORMATION,
                };
                set.push(
                    gpui_base::input::Diagnostic::new(range.start..range.end, message)
                        .with_severity(sev)
                        .with_source("typst"),
                );
            }
            cx.notify();
        });
    }

    /// [`Self::apply_doc_diagnostics`] for the left group's document.
    fn apply_editor_diagnostics(&mut self, text: &str, cx: &mut Context<Self>) {
        let ix = self.active;
        self.apply_doc_diagnostics(ix, text, cx);
    }

    pub fn save_settings(&mut self) {
        self.settings_save_generation = self.settings_save_generation.wrapping_add(1);
        if let Some(path) = self.settings_path.clone() {
            settings::save(&path, &self.settings).ok();
        }
    }

    fn schedule_settings_save(&mut self, cx: &mut Context<Self>) {
        self.settings_save_generation = self.settings_save_generation.wrapping_add(1);
        let generation = self.settings_save_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTINGS_SAVE_DEBOUNCE).await;
            this.update(cx, |this, _| {
                if this.settings_save_generation == generation {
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

    /// Rebuild the app menus from the current settings: the「打开最近」
    /// submenu, the auto-save checkmark and the view switches. The view
    /// checkmarks report the active tab, not the settings.
    /// `Context` derefs to `App`, which owns the platform menu bar.
    fn refresh_app_menus(&mut self, cx: &mut Context<Self>) {
        let view = ViewSwitches {
            line_numbers: self.focus_doc().line_numbers,
            soft_wrap: self.focus_doc().soft_wrap,
        };
        cx.set_menus(crate::app_menus(&self.settings, view, self.split_open));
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
        self.inserted_symbol_generation += 1;
        let generation = self.inserted_symbol_generation;
        self.inserted_symbol = Some(InsertedSymbol {
            path,
            until: cx.background_executor().now() + crate::controls::INSERTED_FLASH,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::controls::INSERTED_FLASH)
                .await;
            this.update(cx, |this, cx| {
                if this.inserted_symbol_generation == generation {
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

    /// Jump the cursor to a byte offset, first recording where it departs
    /// from. Outline entries, diagnostics and preview clicks all come
    /// through here, so every jump leaves one back step behind.
    pub fn jump_to_byte(&mut self, byte: usize, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.focus_doc().editor.read(cx).cursor_position();
        self.focus_doc_mut().cursor_history.record(current);
        let text = self.editor_text(cx);
        let Some(pos) = tw_text::byte_to_utf16_pos(&text, byte) else {
            return;
        };
        self.move_cursor_to(
            lsp_types::Position {
                line: pos.line,
                character: pos.character,
            },
            window,
            cx,
        );
    }

    /// Jump to a byte of the preview entry's source: the landing point of
    /// the click-to-source jump. While a pin points at a background tab,
    /// that tab comes forward first -- the byte belongs to its text space.
    /// A pinned file compiling from disk has no editor to receive the jump
    /// and does nothing.
    pub(crate) fn jump_to_entry_byte(
        &mut self,
        byte: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.pinned_doc_index() {
            Some(ix) if ix != self.active => self.switch_to_tab(ix, window, cx),
            Some(_) => {}
            // No pin: the entry is the active document. A pin without an
            // open tab: no editor to jump into.
            None if self.pinned_entry.is_some() => return,
            None => {}
        }
        self.jump_to_byte(byte, window, cx);
    }

    /// Move the cursor without touching the history stacks: the restore
    /// path of the back/forward commands.
    fn move_cursor_to(
        &mut self,
        pos: lsp_types::Position,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_doc().editor.update(cx, |ed, cx| {
            ed.set_cursor_position(pos, window, cx);
        });
        cx.notify();
    }

    /// The cursor-back command: return to the position the last jump left.
    fn handle_cursor_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let current = self.focus_doc().editor.read(cx).cursor_position();
        let Some(pos) = self.focus_doc_mut().cursor_history.back(current) else {
            return;
        };
        self.move_cursor_to(pos, window, cx);
    }

    /// The cursor-forward command: re-apply the most recent back step.
    fn handle_cursor_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let current = self.focus_doc().editor.read(cx).cursor_position();
        let Some(pos) = self.focus_doc_mut().cursor_history.forward(current) else {
            return;
        };
        self.move_cursor_to(pos, window, cx);
    }

    /// Jump to a 0-based line (clamped into the document), the confirm path
    /// of the goto dialog.
    fn goto_line(&mut self, line_0based: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor_text(cx);
        let starts = tw_text::line_starts(&text);
        // `line_starts` is never empty, so the clamp always lands in range.
        let last = starts.len().saturating_sub(1);
        let byte = starts[line_0based.min(last)];
        self.jump_to_byte(byte, window, cx);
    }

    /// Open the「跳转到行」dialog over the workspace. It clamps against the
    /// current line count; confirming jumps and closes, cancelling closes.
    fn open_goto_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let line_count = tw_text::line_count(&self.editor_text(cx));
        let ws_confirm = workspace.clone();
        let ws_cancel = workspace;
        self.goto_dialog = Some(cx.new(|dialog_cx| {
            crate::goto_dialog::GotoDialog::new(
                window,
                dialog_cx,
                line_count,
                move |line, window, cx| {
                    if let Some(workspace) = ws_confirm.upgrade() {
                        workspace.update(cx, |this, cx| {
                            this.goto_dialog = None;
                            this.goto_line(line, window, cx);
                        });
                    }
                },
            )
            .with_on_cancel(move |window, cx| {
                if let Some(workspace) = ws_cancel.upgrade() {
                    workspace.update(cx, |this, cx| {
                        this.goto_dialog = None;
                        this.focus_editor(window, cx);
                        cx.notify();
                    });
                }
            })
        }));
        cx.notify();
    }

    /// Open the「插入链接」dialog over the workspace. The display-text input
    /// starts as the current selection when one exists; confirming wraps or
    /// replaces it (see `insert_link`), cancelling closes.
    fn open_link_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let text = self.editor_text(cx);
        let initial_text = self
            .focus_doc()
            .editor
            .read(cx)
            .selections()
            .first()
            .map(|(range, _)| range.clone())
            .filter(|range| range.start < range.end)
            .map(|range| text[range].to_string())
            .unwrap_or_default();
        let ws_insert = workspace.clone();
        let ws_cancel = workspace;
        self.link_dialog = Some(cx.new(|dialog_cx| {
            crate::link_dialog::LinkDialog::new(
                window,
                dialog_cx,
                &initial_text,
                move |url, text, window, cx| {
                    if let Some(workspace) = ws_insert.upgrade() {
                        workspace.update(cx, |this, cx| {
                            this.link_dialog = None;
                            this.insert_link(url, text, window, cx);
                        });
                    }
                },
            )
            .with_on_cancel(move |window, cx| {
                if let Some(workspace) = ws_cancel.upgrade() {
                    workspace.update(cx, |this, cx| {
                        this.link_dialog = None;
                        this.focus_editor(window, cx);
                        cx.notify();
                    });
                }
            })
        }));
        cx.notify();
    }

    /// Apply a confirmed link: a non-empty live selection becomes the
    /// display text of a wrapped `#link("url")[...]` call, otherwise the
    /// snippet inserts at the caret as one undoable step.
    fn insert_link(
        &mut self,
        url: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The confirmed display text is authoritative for both an empty caret
        // and an existing selection. An empty label falls back to the URL.
        let snippet = crate::link_dialog::link_snippet(&url, &text);
        self.apply_format(
            |t, r| crate::insert::insert_literal(t, r, &snippet),
            window,
            cx,
        );
        // The dialog held focus; typing belongs back in the document.
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Open the「插入表格」dialog over the workspace; confirming inserts a
    /// `table_skeleton` at the caret as one undoable step, cancelling closes.
    fn open_table_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let ws_insert = workspace.clone();
        let ws_cancel = workspace;
        self.table_dialog = Some(cx.new(|dialog_cx| {
            crate::table_dialog::TableDialog::new(
                window,
                dialog_cx,
                move |rows, cols, window, cx| {
                    if let Some(workspace) = ws_insert.upgrade() {
                        workspace.update(cx, |this, cx| {
                            this.table_dialog = None;
                            let snippet = crate::insert::table_skeleton(rows, cols);
                            this.apply_format(
                                |t, r| crate::insert::insert_literal(t, r, &snippet),
                                window,
                                cx,
                            );
                            this.focus_editor(window, cx);
                            cx.notify();
                        });
                    }
                },
            )
            .with_on_cancel(move |window, cx| {
                if let Some(workspace) = ws_cancel.upgrade() {
                    workspace.update(cx, |this, cx| {
                        this.table_dialog = None;
                        this.focus_editor(window, cx);
                        cx.notify();
                    });
                }
            })
        }));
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
            if !crate::insert::is_supported_image(&image) {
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
            // The copy runs off the UI thread; slow volumes must not freeze
            // the window while the file streams across.
            let copy_document = document.clone();
            let copy_image = image.clone();
            let copied = cx
                .background_spawn(async move {
                    crate::insert::copy_image_to_assets(&copy_document, &copy_image)
                })
                .await;
            this.update_in(cx, |this, window, cx| match copied {
                Ok(destination) => {
                    if this.document_matches(generation, &document) {
                        this.finish_image_insert(destination, window, cx);
                    } else {
                        this.cancel_stale_image_insert(cx);
                    }
                }
                Err(error) => {
                    if this.document_matches(generation, &document) {
                        this.show_command_notice(
                            format!("复制图像失败：{error}"),
                            NoticeKind::Error,
                            cx,
                        );
                    } else {
                        this.cancel_stale_image_insert(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn document_matches(&self, generation: u64, document: &Path) -> bool {
        self.document_generation == generation
            && self.focus_doc().file_path.as_deref() == Some(document)
    }

    fn cancel_stale_image_insert(&mut self, cx: &mut Context<Self>) {
        self.show_command_notice("文档已切换，已取消插入图像", NoticeKind::Error, cx);
    }

    fn finish_image_insert(
        &mut self,
        destination: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reference = crate::insert::asset_reference(&destination);
        let snippet = crate::insert::image_snippet(&reference);
        self.apply_format(
            |t, r| crate::insert::insert_literal(t, r, &snippet),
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
            let entries = crate::outline::outline(&text);
            self.active_doc_mut().outline_entries = entries;
        } else {
            self.focus_editor(window, cx);
        }
        cx.notify();
    }

    /// Replace the content and path of the document at `ix`. Used by the
    /// command line startup path and the external-change reload; interactive
    /// commands open a separate tab instead.
    fn load_document_at(
        &mut self,
        ix: usize,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document_generation = self.document_generation.wrapping_add(1);
        // Baseline for the external-change notice: what the file looked like
        // when this text was read in (untitled loads have no baseline).
        let disk_snapshot = path.as_deref().and_then(DiskSnapshot::stat);
        {
            // Replacing in place mints a fresh untitled identity so the
            // document never shares a URI or label with another tab.
            self.untitled_count += 1;
            let ordinal = self.untitled_count;
            let doc = &mut self.documents[ix];
            doc.file_path = path;
            doc.disk_snapshot = disk_snapshot;
            doc.external_changed = false;
            doc.untitled_ordinal = if doc.file_path.is_none() {
                Some(ordinal)
            } else {
                None
            };
            if doc.file_path.is_none() {
                doc.lsp_uri = untitled_uri(ordinal);
            }
            doc.editor.update(cx, |ed, cx| {
                ed.set_value(text.clone(), window, cx);
            });
            doc.stats = DocStats::of_str(&text);
            doc.saved_digest = Some(digest(&text));
            doc.dirty = false;
            doc.engine_diagnostics.clear();
            doc.lsp_diagnostics.clear();
            doc.last_output = None;
            doc.compiled_version = 0;
            doc.pages.clear();
            doc.page_sizes.clear();
            // A fresh document invalidates both the outline and the places
            // the cursor history points at.
            doc.outline_entries = crate::outline::outline(&text);
            doc.cursor_history = CursorHistory::default();
            doc.compile_status = CompileStatus::Compiling;
        }
        // The follow state belongs to the old document; the viewport returns
        // to the top and the next caret move re-establishes the follow. A
        // pending reverse sync dies with the document too: its wheel gesture
        // must not scroll the editor onto a stale page.
        self.reset_preview_follow();
        self.submit_entry(cx);
        self.lsp_sync_document_uri(ix, &text, cx);
        self.apply_doc_diagnostics(ix, &text, cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// [`Self::load_document_at`] for the left group's document. The command
    /// line startup path and tests land here.
    pub fn load_document(
        &mut self,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ix = self.active;
        self.load_document_at(ix, text, path, window, cx);
    }

    /// Open `text` as a new tab and make it active, backed by `path` when
    /// the document exists on disk. The「新建」「打开」「打开最近」and
    /// template commands all land here, so they can never lose the
    /// previous tab's buffer, undo history or unsaved state.
    fn open_document_tab(
        &mut self,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document_generation = self.document_generation.wrapping_add(1);
        let (seed_line_numbers, seed_soft_wrap) = self.seed_view_switches(path.as_deref());
        let editor =
            Self::create_editor_state(seed_line_numbers, seed_soft_wrap, &text, window, cx);
        let ordinal = path.is_none().then(|| {
            self.untitled_count += 1;
            self.untitled_count
        });
        self.next_document_id += 1;
        let lsp_uri = match (&path, ordinal) {
            (Some(p), _) => document_uri(Some(p)),
            (None, Some(n)) => untitled_uri(n),
            (None, None) => unreachable!("a tab is either path-backed or untitled"),
        };
        // Baseline for the external-change notice: the state on disk at the
        // moment the document was opened.
        let disk_snapshot = path.as_deref().and_then(DiskSnapshot::stat);
        let doc = OpenDocument {
            id: self.next_document_id,
            editor: editor.clone(),
            line_numbers: seed_line_numbers,
            soft_wrap: seed_soft_wrap,
            file_path: path,
            untitled_ordinal: ordinal,
            lsp_uri,
            lsp_open: false,
            dirty: false,
            saved_digest: Some(digest(&text)),
            disk_snapshot,
            external_changed: false,
            changed_version: 1,
            compiled_version: 0,
            stats: DocStats::of_str(&text),
            engine_diagnostics: Vec::new(),
            lsp_diagnostics: Vec::new(),
            last_output: None,
            compile_status: CompileStatus::Compiling,
            pages: Vec::new(),
            page_sizes: Vec::new(),
            outline_entries: crate::outline::outline(&text),
            cursor_history: CursorHistory::default(),
        };
        self.documents.push(doc);
        let ix = self.documents.len() - 1;
        self.active = ix;
        // A freshly opened tab lands in the left group and receives the
        // attention; the right group keeps its own document.
        self.focused_pane = PaneFocus::Primary;
        self.subscribe_document(ix, cx);
        self.activate_document(window, cx);
    }

    /// Point every document-scoped surface at the active tab: the compile
    /// queue (at the current preview entry), the language-server entry and
    /// editor providers, the preview follow state and the cursor label.
    /// Called after a tab switch or a freshly opened tab. The compile entry
    /// is not the active tab while a pin points elsewhere: the preview keeps
    /// compiling the pinned document across tab switches.
    fn activate_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active;
        let text = self.documents[ix].editor_text(cx);
        self.documents[ix].compile_status = CompileStatus::Compiling;
        // Per-tab view switches ride with the tab: put this document's
        // gutter and wrap state back onto its editor. Both setters only
        // touch the display layer, so this never triggers a compile or a
        // language-server update on its own.
        let (line_numbers, soft_wrap) = {
            let doc = &self.documents[ix];
            (doc.line_numbers, doc.soft_wrap)
        };
        self.documents[ix].editor.update(cx, |editor, cx| {
            editor.set_line_number(line_numbers, window, cx);
            editor.set_soft_wrap(soft_wrap, window, cx);
        });
        // The compile entry is the active document unless a pin points
        // elsewhere; submit_entry owns the engine root for either case.
        self.submit_entry(cx);
        // Balanced per document: a switch never closes another tab's
        // server entry, so cross-file imports keep resolving.
        self.lsp_sync_document_uri(ix, &text, cx);
        // The follow state belongs to whatever was on screen before; the
        // viewport returns to the top and the next caret move or compile
        // re-establishes the follow.
        self.reset_preview_follow();
        self.cursor_status.update(cx, |status, cx| {
            let editor = self.documents[ix].editor.clone();
            status.set_editor(editor, cx);
        });
        self.apply_editor_diagnostics(&text, cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Switch the visible tab. The previous tab keeps its buffer, undo
    /// history, dirty mark and pipeline artifacts untouched. While the
    /// split is open, moving the left group onto the document the right
    /// group shows swaps the two pointers, so the right group never renders
    /// the same document as the left one.
    fn switch_to_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.documents.len() || ix == self.active {
            return;
        }
        if self.secondary_active == Some(ix) {
            self.secondary_active = Some(self.active);
        }
        self.active = ix;
        // A tab brought forward receives the attention: the entry surfaces
        // and the keyboard follow the left group again.
        self.focused_pane = PaneFocus::Primary;
        self.document_generation = self.document_generation.wrapping_add(1);
        self.activate_document(window, cx);
    }

    /// Close the tab with the given id. A dirty tab first asks whether to
    /// store its changes; the language-server entry is closed with it so
    /// `didOpen`/`didClose` stay balanced. Closing the last tab leaves a
    /// fresh empty document, like other editors do.
    fn request_close_document(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.guard_unsaved_changes(PendingFileAction::CloseDocument(id), window, cx);
    }

    /// Remove a document from the tab list once any confirmation is
    /// settled. `ix` must be re-resolved from the id by the caller.
    fn close_document_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A pinned tab can close while the pin survives: the entry then
        // compiles from disk and its output moves into workspace slots.
        let closed_pin = self.documents[ix].file_path.is_some()
            && self.pinned_entry.as_deref() == self.documents[ix].file_path.as_deref();
        let closed_secondary = self.secondary_active == Some(ix);
        self.lsp_close_document(ix);
        self.documents.remove(ix);
        // The right group's pointer must survive the removal as a valid
        // index other than the left group's tab; otherwise it falls back to
        // the empty placeholder until another tab is chosen there.
        self.secondary_active = match self.secondary_active {
            Some(sec) if sec > ix => Some(sec - 1),
            Some(sec) if sec == ix => Some(ix.min(self.documents.len().saturating_sub(1))),
            other => other,
        };
        if self.documents.is_empty() {
            // The workspace never shows zero tabs: a fresh empty document
            // takes the closed one's place.
            self.open_document_tab(String::new(), None, window, cx);
        } else {
            self.document_generation = self.document_generation.wrapping_add(1);
            if ix < self.active {
                // The closed tab sat before the active one: the visible
                // document itself shifted one slot left.
                self.active -= 1;
            } else if ix == self.active || self.active >= self.documents.len() {
                // The visible tab is gone: its neighbour takes the screen.
                if self.active >= self.documents.len() {
                    self.active = self.documents.len() - 1;
                }
                self.activate_document(window, cx);
            } else {
                // A background tab behind the active one closed: nothing
                // moves.
                self.focus_editor(window, cx);
                cx.notify();
            }
            // The focused group's own tab was closed in the right group:
            // bring its neighbour in through the same activation path a
            // direct tab click uses, so view switches, the entry and
            // squiggles follow. While the left group holds the focus, the
            // entry stays put and the right group just shows another tab.
            if closed_secondary
                && self.focused_pane == PaneFocus::Secondary
                && self.secondary_active.is_some()
            {
                self.activate_secondary_document(window, cx);
            }
        }
        // Both groups can never show one document; the placeholder takes
        // over when only the left group's tab remains.
        if self.secondary_active == Some(self.active) {
            self.secondary_active = None;
        }
        if closed_pin {
            // The pinned tab is gone; recompile from disk so the preview
            // keeps showing the pinned document, now via the workspace
            // slots.
            self.clear_pinned_slots();
            self.reset_preview_follow();
            self.submit_entry(cx);
            cx.notify();
        }
    }

    /// Save document `ix` (through Save As when untitled), then close it.
    fn save_then_close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.documents[ix].id;
        if let Some(path) = self.documents[ix].file_path.clone() {
            if self.save_document_to(ix, path, cx) {
                self.close_confirmed(id, window, cx);
            }
            return;
        }
        let task = cx.prompt_for_new_path(Path::new(""), None);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = task.await else {
                this.update_in(cx, |this, window, cx| {
                    this.focus_editor(window, cx);
                    cx.notify();
                })
                .ok();
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.document_index(id) else {
                    return;
                };
                if this.save_document_to(ix, path, cx) {
                    this.close_confirmed(id, window, cx);
                } else {
                    this.focus_editor(window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Close a confirmed document by id, resolved against the live list.
    fn close_confirmed(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.document_index(id) else {
            return;
        };
        self.close_document_at(ix, window, cx);
    }

    /// Index of the document with the given id, if still open.
    fn document_index(&self, id: u64) -> Option<usize> {
        self.documents.iter().position(|doc| doc.id == id)
    }

    pub(crate) fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = absolute_path(path);
        // An already-open document reuses its tab instead of duplicating.
        if let Some(ix) = self
            .documents
            .iter()
            .position(|doc| doc.file_path.as_deref() == Some(path.as_path()))
        {
            self.switch_to_tab(ix, window, cx);
            self.record_recent_file(&path, cx);
            return;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            self.show_command_notice(
                format!("无法读取 {}", path.display()),
                NoticeKind::Error,
                cx,
            );
            return;
        };
        self.open_document_tab(text, Some(path.clone()), window, cx);
        self.record_recent_file(&path, cx);
    }

    /// [`Self::open_path`] for the「打开最近」submenu: the parameterized
    /// `OpenRecent` action lands here, and opening moves the file back to
    /// the front of the recent list.
    pub(crate) fn open_recent(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path(path, window, cx);
    }

    /// Reveal the current document in the platform file manager. Untitled
    /// documents have no file to reveal and do nothing.
    fn reveal_current_document(&self) {
        let Some(path) = self.active_doc().file_path.as_deref() else {
            return;
        };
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
            command.arg(path.parent().unwrap_or(path));
            command
        };
        if let Err(error) = command.spawn() {
            log::warn!(
                "tw-app: failed to reveal {} in the file manager: {error}",
                path.display()
            );
        }
    }

    /// Write document `ix` to `path` and update its save state. A path
    /// change (Save As, or the first save of an untitled document) moves the
    /// engine root and the language-server entry for that document; the
    /// compile pipeline is only re-kicked while the document is on screen.
    fn save_document_to(&mut self, ix: usize, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let path = absolute_path(path);
        let text = self.documents[ix].editor_text(cx);
        let old_path = self.documents[ix].file_path.clone();
        let path_changed = old_path.as_deref() != Some(path.as_path());
        match write_document_atomic(&path, &text) {
            Ok(()) => {
                {
                    let doc = &mut self.documents[ix];
                    doc.file_path = Some(path.clone());
                    doc.saved_digest = Some(digest(&text));
                    doc.disk_snapshot = DiskSnapshot::stat(&path);
                    doc.dirty = false;
                    doc.external_changed = false;
                }
                // A pinned entry follows its document through Save As: the
                // pin names the document, not one particular path.
                if self.pinned_entry.as_deref() == old_path.as_deref() {
                    self.pinned_entry = Some(path.clone());
                }
                self.record_recent_file(&path, cx);
                if path_changed {
                    self.documents[ix].compile_status = CompileStatus::Compiling;
                    if ix == self.focus_doc_index() {
                        self.submit_entry(cx);
                        self.apply_doc_diagnostics(ix, &text, cx);
                    }
                    self.lsp_sync_document_uri(ix, &text, cx);
                }
                true
            }
            Err(e) => {
                self.show_command_notice(format!("保存失败：{e}"), NoticeKind::Error, cx);
                false
            }
        }
    }

    /// [`Self::save_document_to`] for the focused document.
    fn write_active_document_to(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let ix = self.focus_doc_index();
        self.save_document_to(ix, path, cx)
    }

    /// Re-stat every open document's file and mark the ones whose disk state
    /// no longer matches the snapshot taken at open/save/reload time. Runs on
    /// compile landings: the cheapest steady moment after every relevant
    /// interaction (edits settle, tabs switch, pins change, refresh runs) --
    /// the UI toolkit keeps window-activation notifications private, so
    /// there is no public re-focus hook to hang this on. The cost is one
    /// stat per open document per compile.
    fn refresh_external_changes(&mut self, cx: &mut Context<Self>) {
        let mut noticed = false;
        for doc in &mut self.documents {
            // Sticky once noticed: a later compile must not clear the flag,
            // because the disk still differs from the buffer's baseline.
            // Only reload, keep-my-version or an explicit save resolve it.
            if doc.file_path.is_none() || doc.external_changed {
                continue;
            }
            let path = doc.file_path.clone();
            if path
                .as_deref()
                .is_some_and(|path| disk_differs(doc.disk_snapshot, path))
            {
                doc.external_changed = true;
                noticed = true;
            }
        }
        if noticed {
            cx.notify();
        }
    }

    /// The「重新加载」click on the external-change note. A clean document
    /// reloads from disk right away; a dirty one confirms first, because
    /// reloading discards the unsaved edits and must never happen silently.
    pub(crate) fn handle_external_reload_click(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        let doc = self.focus_doc();
        if !doc.external_changed || doc.file_path.is_none() {
            return;
        }
        if !doc.dirty {
            self.reload_active_document_from_disk(window, cx);
            return;
        }
        let prompt = window.prompt(
            PromptLevel::Warning,
            "文件已在磁盘上修改",
            Some("重新加载会丢弃未保存的修改。"),
            &[
                PromptButton::ok("重新加载"),
                PromptButton::cancel("取消"),
                PromptButton::new("保留我的版本"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = prompt.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| match choice {
                0 => this.reload_active_document_from_disk(window, cx),
                2 => this.keep_active_document_version(window, cx),
                _ => {
                    this.focus_editor(window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Read the focused document's file back into the editor through the
    /// per-document replace path ([`Self::load_document_at`]), which
    /// recompiles, re-syncs the language-server entry and re-applies
    /// diagnostics. The replace path also re-takes the disk snapshot, so the
    /// note clears.
    fn reload_active_document_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.focus_doc().file_path.clone() else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let ix = self.focus_doc_index();
                self.load_document_at(ix, text, Some(path), window, cx);
            }
            Err(error) => {
                self.show_command_notice(
                    format!("无法重新加载 {}: {error}", path.display()),
                    NoticeKind::Error,
                    cx,
                );
            }
        }
    }

    /// The「保留我的版本」answer: treat the disk content as already seen.
    /// The buffer stays untouched and no recompile runs; the snapshot moves
    /// to the file's current state so only later outside writes notify.
    pub(crate) fn keep_active_document_version(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.focus_doc().file_path.clone() else {
            return;
        };
        let ix = self.focus_doc_index();
        let doc = &mut self.documents[ix];
        doc.disk_snapshot = DiskSnapshot::stat(&path);
        doc.external_changed = false;
        // The auto-save timer the pending conflict suppressed is gone: arm
        // a fresh one so an auto-saved document with unsaved changes still
        // settles onto the disk. A newer edit replaces this timer with its
        // own, and a clean document lets the due check decline.
        let version = self.documents[ix].changed_version;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTO_SAVE_IDLE).await;
            this.update(cx, |this, cx| this.auto_save_if_due(ix, version, cx))
                .ok();
        })
        .detach();
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub fn handle_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        match self.focus_doc().file_path.clone() {
            Some(path) => {
                let _ = self.write_active_document_to(path, cx);
                cx.notify();
            }
            None => self.handle_save_as(window, cx),
        }
    }

    pub fn handle_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let task = cx.prompt_for_new_path(std::path::Path::new(""), None);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = task.await else {
                return;
            };
            let _ = window;
            this.update(cx, |this, cx| {
                this.pending_save_as = Some(path);
                cx.notify();
            })
            .ok();
        })
        .detach();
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

    /// The「固定目录树根…」command: choose a folder and root the directory
    /// tree at it for the rest of the session, above the pinned entry and
    /// the active document. Canceling the dialog changes nothing.
    pub fn handle_pin_tree_root(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let task = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = task.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.pin_tree_root_to(dir, cx))
                .ok();
        })
        .detach();
    }

    /// Ask before replacing or closing a dirty document. Clean documents run
    /// the queued action immediately; dirty ones require save, discard or
    /// cancel so edits are never silently lost.
    /// Ask before an action that discards a dirty document (closing a tab,
    /// quitting). Clean documents run the queued action immediately; dirty
    /// ones require save, discard or cancel so edits are never silently
    /// lost.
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
                        let Ok(task) = this
                            .update_in(cx, |_, _, cx| cx.prompt_for_new_path(Path::new(""), None))
                        else {
                            return;
                        };
                        let Ok(Ok(Some(path))) = task.await else {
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

    pub fn handle_export_pdf(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        // Export must reflect the current preview entry even when automatic
        // preview compilation is paused, so the exported document is the one
        // the user has been looking at.
        self.submit_entry(cx);
        let engine = Arc::clone(&self.engine);
        let task = cx.background_spawn(async move { engine.export_pdf(Duration::from_secs(10)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(bytes) => {
                    this.pending_pdf = Some(bytes);
                    cx.notify();
                }
                Err(EngineError::Timeout) => {
                    this.show_command_notice("导出超时", NoticeKind::Error, cx);
                }
                Err(e) => {
                    this.show_command_notice(format!("导出失败：{e}"), NoticeKind::Error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Export every compiled page as a PNG file into a user-chosen folder.
    /// Compiles the editor snapshot first, so exports always reflect the
    /// current source even when live preview is paused.
    pub fn handle_export_png(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            let Ok(Ok(Some(dirs))) = task.await else {
                return;
            };
            let Some(dir) = dirs.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.export_png_to_directory(dir, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn export_png_to_directory(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = self.focus_doc().file_path.clone();
        let engine = Arc::clone(&self.engine);
        // Like the PDF path, PNG export follows the preview entry so the
        // exported pages match what the preview shows.
        self.submit_entry(cx);
        let task = cx.background_spawn(async move {
            let output = engine
                .compile_blocking(Duration::from_secs(30))
                .map_err(|error| format!("编译失败：{error}"))?;
            if output
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error)
            {
                return Err("存在编译错误，无法导出 PNG".to_string());
            }
            // Encoding and disk writes stay off the UI thread; large
            // documents must not freeze the window.
            let total = output.pages.len();
            for (index, page) in output.pages.iter().enumerate() {
                let path = dir.join(export::png_file_stem(document.as_deref(), index, total));
                let bytes = export::png_bytes(page)?;
                std::fs::write(&path, bytes)
                    .map_err(|error| format!("{}：{error}", path.display()))?;
            }
            Ok::<usize, String>(total)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, _window, cx| match result {
                Ok(count) => {
                    this.show_command_notice(
                        format!("已导出 {count} 页 PNG"),
                        NoticeKind::Info,
                        cx,
                    );
                }
                Err(e) => {
                    this.show_command_notice(format!("PNG 导出失败：{e}"), NoticeKind::Error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    #[doc(hidden)]
    pub fn export_png_to_directory_for_testing(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.export_png_to_directory(dir, window, cx);
    }

    /// Export the document as a standalone HTML file. HTML export is gated
    /// upstream (see `export::html_export_supported`), so this currently
    /// only reports the limitation; the real path lands with engine support.
    pub fn handle_export_html(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if !export::html_export_supported() {
            self.show_command_notice("HTML 导出暂未支持", NoticeKind::Error, cx);
        }
    }

    /// Apply a text transform (from `crate::format`) to the editor's primary
    /// selection as one undoable step, then keep the returned range selected.
    fn apply_format(
        &mut self,
        transform: impl FnOnce(&str, std::ops::Range<usize>) -> crate::format::EditPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        let text = self.editor_text(cx);
        let Some((range, _reversed)) = self
            .focus_doc()
            .editor
            .read(cx)
            .selections()
            .first()
            .map(|(range, reversed)| (range.clone(), *reversed))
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

    /// Open the「新建自模板」picker and prefetch its thumbnails off the UI
    /// thread; the existing picker is updated in place once they are ready.
    fn open_template_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        self.template_picker = Some(build_template_picker(workspace.clone(), HashMap::new(), cx));
        let handle = self
            .template_picker
            .as_ref()
            .expect("picker just mounted")
            .read(cx)
            .focus_handle(cx)
            .clone();
        window.focus(&handle, cx);

        let task = cx.background_spawn(async move {
            let mut thumbnails = HashMap::new();
            for meta in crate::templates::all() {
                if let Some(image) = crate::templates::render_thumbnail(meta.id) {
                    thumbnails.insert(meta.id, image);
                }
            }
            thumbnails
        });
        cx.spawn(async move |this, cx| {
            let thumbnails = task.await;
            this.update(cx, |this, cx| {
                if let Some(picker) = this.template_picker.as_ref() {
                    picker.update(cx, |picker, cx| {
                        picker.set_thumbnails(thumbnails);
                        cx.notify();
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Open the「文字颜色」palette over the workspace. Unlike the template
    /// picker there is no background phase: the palette is built and focused
    /// synchronously, seeded with the recently used colors from settings.
    fn open_color_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let workspace = cx.entity().downgrade();
        let recent = self.settings.recent_colors.clone();
        self.color_palette = Some(build_color_palette(workspace, recent, window, cx));
        let handle = self
            .color_palette
            .as_ref()
            .expect("palette just mounted")
            .read(cx)
            .focus_handle(cx)
            .clone();
        window.focus(&handle, cx);
        cx.notify();
    }

    fn drain_pending_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.pending_open.take() {
            self.open_path(path, window, cx);
        }
        if let Some(path) = self.pending_save_as.take() {
            let _ = self.write_active_document_to(path, cx);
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
                let result = std::fs::write(&pdf_path, bytes);
                this.update(cx, |this, cx| match result {
                    Ok(()) => {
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

    /// The「分屏」command: show or collapse the secondary editor group.
    pub(crate) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.set_split_open(!self.split_open, window, cx);
    }

    /// Show or collapse the secondary group. Opening points it at a
    /// document the left group is not showing, if one is open -- one editor
    /// state must never be mounted twice in the same window, so with a
    /// single document the group starts on its empty placeholder until
    /// another tab is chosen there. Collapsing keeps the left group's
    /// context untouched and hands the entry-following surfaces back to it.
    fn set_split_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.split_open == open {
            return;
        }
        self.split_open = open;
        if open {
            self.secondary_active = (0..self.documents.len()).find(|&ix| ix != self.active);
        } else {
            let secondary_held_focus = self.focused_pane == PaneFocus::Secondary;
            self.secondary_active = None;
            self.focused_pane = PaneFocus::Primary;
            if secondary_held_focus {
                // The entry surfaces were following the secondary group's
                // document; move them back onto the left group's.
                self.refocus_entry(window, cx);
            }
        }
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Make `pane` the focused group and point the entry-following surfaces
    /// at its document. The split closed, there is only the primary group.
    fn set_focused_pane(&mut self, pane: PaneFocus, window: &mut Window, cx: &mut Context<Self>) {
        if pane == PaneFocus::Secondary && !self.split_open {
            return;
        }
        if self.focused_pane == pane {
            return;
        }
        self.focused_pane = pane;
        self.refocus_entry(window, cx);
    }

    /// Point the entry-following surfaces at the focused group's document:
    /// recompile (the entry follows the focus while nothing is pinned),
    /// reset the follow state, balance the language-server entry and
    /// repaint squiggles. The focus click itself already moved the caret
    /// surface; this moves everything that reads the entry.
    fn refocus_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.focus_doc_index();
        let text = self.documents[ix].editor_text(cx);
        if self.pinned_entry.is_none() {
            self.documents[ix].compile_status = CompileStatus::Compiling;
            self.submit_entry(cx);
            self.reset_preview_follow();
        }
        self.lsp_sync_document_uri(ix, &text, cx);
        self.apply_doc_diagnostics(ix, &text, cx);
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Switch the secondary group's tab. The right group never renders the
    /// document the left group is showing (one editor state must not be
    /// mounted twice), so a click on that one tab is a no-op. Clicking any
    /// other tab focuses the right group.
    fn switch_secondary_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.split_open || ix >= self.documents.len() || ix == self.active {
            return;
        }
        if self.secondary_active != Some(ix) {
            self.secondary_active = Some(ix);
            self.activate_secondary_document(window, cx);
            return;
        }
        // Already shown: the click only asks for focus.
        self.set_focused_pane(PaneFocus::Secondary, window, cx);
    }

    /// Point the secondary group's surfaces at its document: re-apply the
    /// per-tab view switches, and -- while nothing is pinned -- move the
    /// compile entry onto it. The left group's editor, cursor label and
    /// follow state stay untouched.
    fn activate_secondary_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self
            .secondary_active
            .filter(|&ix| ix < self.documents.len())
        else {
            return;
        };
        self.focused_pane = PaneFocus::Secondary;
        let text = self.documents[ix].editor_text(cx);
        // Per-tab view switches ride with the tab, exactly as they do when
        // a tab comes forward in the left group.
        let (line_numbers, soft_wrap) = {
            let doc = &self.documents[ix];
            (doc.line_numbers, doc.soft_wrap)
        };
        self.documents[ix].editor.update(cx, |editor, cx| {
            editor.set_line_number(line_numbers, window, cx);
            editor.set_soft_wrap(soft_wrap, window, cx);
        });
        if self.pinned_entry.is_none() {
            self.documents[ix].compile_status = CompileStatus::Compiling;
            self.submit_entry(cx);
            self.reset_preview_follow();
        }
        self.lsp_sync_document_uri(ix, &text, cx);
        self.apply_doc_diagnostics(ix, &text, cx);
        self.focus_editor(window, cx);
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

    /// Toggle live preview and persist the choice. Re-enabling compiles the
    /// preview entry once so the preview catches up instead of waiting for
    /// the next keystroke;「重新编译」keeps working either way.
    pub(crate) fn toggle_live_preview(&mut self, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.settings.live_preview = !self.settings.live_preview;
        if self.settings.live_preview {
            self.submit_entry(cx);
        }
        self.save_settings();
        self.refresh_app_menus(cx);
        cx.notify();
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

    /// Toggle preview-follows-cursor and persist the choice. Re-enabling
    /// follows the caret once right away, so the preview catches up instead
    /// of waiting for the next cursor move.
    pub(crate) fn toggle_scroll_sync(&mut self, cx: &mut Context<Self>) {
        self.settings.scroll_sync = !self.settings.scroll_sync;
        // A toggle kills any pending reverse sync: while sync is off the
        // wheel listener does not schedule one, and re-enabling follows the
        // caret instead of a burst that was already in flight.
        self.reverse_scroll_version += 1;
        if self.settings.scroll_sync {
            self.synced_cursor_byte = None;
            self.scheduled_cursor_byte = None;
            self.sync_preview_to_cursor(cx);
        }
        self.save_settings();
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Whether the focused tab shows the line-number gutter, exposed for UI
    /// verification.
    pub fn line_numbers_enabled(&self) -> bool {
        self.focus_doc().line_numbers
    }

    /// Toggle the line-number gutter of the focused tab and apply it to its
    /// editor. View switches are per tab; a stored document also writes its
    /// switches to the per-path memory, so reopening it seeds from them.
    pub(crate) fn toggle_line_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = {
            let doc = self.focus_doc_mut();
            doc.line_numbers = !doc.line_numbers;
            doc.line_numbers
        };
        self.focus_doc().editor.update(cx, |editor, cx| {
            editor.set_line_number(shown, window, cx);
        });
        self.record_view_override(cx);
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Whether long lines wrap at the pane width in the focused tab,
    /// exposed for UI verification.
    pub fn soft_wrap_enabled(&self) -> bool {
        self.focus_doc().soft_wrap
    }

    /// Toggle soft wrap in the focused tab and apply it to its editor. The
    /// state setter re-lays the text out and keeps the viewport sane across
    /// the change; other tabs keep their own wrap state, and a stored
    /// document writes its switches to the per-path memory.
    pub(crate) fn toggle_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wrap = {
            let doc = self.focus_doc_mut();
            doc.soft_wrap = !doc.soft_wrap;
            doc.soft_wrap
        };
        self.focus_doc().editor.update(cx, |editor, cx| {
            editor.set_soft_wrap(wrap, window, cx);
        });
        self.record_view_override(cx);
        self.refresh_app_menus(cx);
        cx.notify();
    }

    /// Remember the active document's view switches under its path and
    /// persist them through the throttled settings save. An untitled
    /// document has no path to remember under.
    fn record_view_override(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_doc().file_path.clone() else {
            return;
        };
        let doc = self.active_doc();
        self.settings
            .push_view_override(&path, doc.line_numbers, doc.soft_wrap);
        self.schedule_settings_save(cx);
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

    /// Switch the appearance and persist the choice.
    pub fn set_theme_mode(&mut self, mode: settings::ThemeModeSetting, cx: &mut Context<Self>) {
        if self.settings.theme_mode != mode {
            crate::apply_theme_preference(mode, cx);
            self.settings.theme_mode = mode;
            self.save_settings();
            cx.notify();
        }
    }

    fn render_editor_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let pane = self.render_primary_editor_pane(window, cx);
        let tree = self.render_tree_panel(window, cx);

        // The tree is a real column beside the pane, not a layer over it:
        // an overlay would hide the gutter and the starts of every line.
        // Opening it pushes the editor aside with the same slide motion.
        // The secondary group sits to the right of the left group, so the
        // tree keeps anchoring the far edge.
        let row = |column: Option<AnyElement>, extra: Option<AnyElement>| {
            let mut row = h_flex().size_full();
            if let Some(column) = column {
                row = row.child(column);
            }
            row = row.child(pane.flex_1().min_w_0());
            if let Some(extra) = extra {
                row = row.child(extra);
            }
            row.into_any_element()
        };
        match (tree, self.split_open) {
            (Some(column), true) => {
                let secondary = self.render_secondary_editor_pane(cx);
                row(
                    Some(column),
                    Some(secondary.flex_1().min_w_0().into_any_element()),
                )
            }
            (Some(column), false) => row(Some(column), None),
            (None, true) => {
                let secondary = self.render_secondary_editor_pane(cx);
                row(None, Some(secondary.flex_1().min_w_0().into_any_element()))
            }
            (None, false) => row(None, None),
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                    this.set_focused_pane(PaneFocus::Primary, window, cx)
                }),
            )
            .child(tab_strip)
            .child(div().flex_1().min_h_0().child(editor))
            .child(footer);

        with_zoom_gestures(
            v_flex()
                .id("editor-pane")
                .debug_selector(|| "editor-pane".into())
                .size_full()
                .relative()
                .bg(theme.background)
                .child(content),
            ZoomTarget::Editor,
            cx,
        )
        .children(symbols)
        .children(outline)
    }

    /// The right editor group: its own tab strip over the shared document
    /// pool, the editor of the document its pointer names (or a hint while
    /// it has none of its own), and the close button that collapses the
    /// group. No footer: the status bar and the left footer already carry
    /// the global state.
    fn render_secondary_editor_pane(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let editor_zoom = self.settings.editor_zoom;
        let content = match self
            .secondary_active
            .filter(|&ix| ix < self.documents.len())
        {
            Some(ix) => {
                let editor = Editor::new(&self.documents[ix].editor)
                    .size_full()
                    .text_size(theme.mono_font_size * editor_zoom);
                div().flex_1().min_h_0().child(editor).into_any_element()
            }
            None => div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(SMALL_TEXT))
                .text_color(theme.muted_foreground)
                .child("在此组选择一个其他标签即可并排查看")
                .into_any_element(),
        };

        v_flex()
            .id("editor-pane-secondary")
            .debug_selector(|| "editor-pane-secondary".into())
            .size_full()
            .bg(theme.background)
            .border_l_1()
            .border_color(theme.border)
            // Focus follows the press, exactly as in the left group.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                    this.set_focused_pane(PaneFocus::Secondary, window, cx)
                }),
            )
            .child(self.render_secondary_tab_strip(cx))
            .child(content)
    }

    /// The secondary group's tab strip: every open document, the group's
    /// own tab highlighted, each tab closable, plus the button that
    /// collapses the whole group. Clicking the left group's tab is a no-op,
    /// since one editor state must not be mounted twice.
    fn render_secondary_tab_strip(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let workspace = cx.entity().downgrade();
        let selected = self.secondary_active;
        let mut bar = TabBar::new("doc-tabs-secondary")
            .small()
            .selected_index(selected.unwrap_or(self.active))
            .on_click(move |ix, window, cx| {
                if let Some(workspace) = workspace.upgrade() {
                    workspace.update(cx, |this, cx| this.switch_secondary_tab(*ix, window, cx));
                }
            });
        for (ix, doc) in self.documents.iter().enumerate() {
            let workspace = cx.entity().downgrade();
            let id = doc.id;
            let label: SharedString = tab_label(doc).into();
            let dirty = doc.dirty;
            // The pinned entry's tab carries the pin mark so the entry stays
            // identifiable while other tabs are on screen.
            let pinned =
                doc.file_path.is_some() && self.pinned_entry.as_deref() == doc.file_path.as_deref();
            bar = bar.child(
                Tab::new()
                    .debug_selector(move || format!("secondary-tab-{ix}"))
                    .aria_label(format!("分屏标签 {label}"))
                    .label(label)
                    .selected(selected == Some(ix))
                    .when(pinned, |tab| {
                        tab.prefix(
                            div()
                                .id(("secondary-tab-pin", ix))
                                .flex_none()
                                .mr_1()
                                .child(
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
                                .id(("secondary-tab-dirty", ix))
                                .flex_none()
                                .size(px(5.0))
                                .mr_1()
                                .rounded_full()
                                .bg(theme.muted_foreground),
                        )
                    })
                    .suffix(
                        Button::new(("secondary-close-tab", ix))
                            .ghost()
                            .xsmall()
                            .icon(crate::assets::Lucide::X)
                            .tab_stop(false)
                            .tooltip("关闭标签")
                            .debug_selector(move || format!("secondary-close-tab-{ix}"))
                            .on_click(move |_, window, cx| {
                                // Closing must not also select the tab.
                                cx.stop_propagation();
                                if let Some(workspace) = workspace.upgrade() {
                                    workspace.update(cx, |this, cx| {
                                        this.request_close_document(id, window, cx)
                                    });
                                }
                            }),
                    ),
            );
        }
        h_flex()
            .flex_none()
            .min_w_0()
            // Same surface the tab strip itself paints, so the strip and the
            // collapse button read as one bar.
            .bg(theme.tokens.tab_bar)
            .child(bar.flex_1().min_w_0())
            .child(
                Button::new("close-secondary-pane")
                    .ghost()
                    .xsmall()
                    .debug_selector(|| "close-secondary-pane".to_string())
                    .icon(crate::assets::Lucide::X)
                    .tooltip("收起分屏")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.set_split_open(false, window, cx)),
                    ),
            )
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
            let pinned =
                doc.file_path.is_some() && self.pinned_entry.as_deref() == doc.file_path.as_deref();
            bar = bar.child(
                Tab::new()
                    .debug_selector(move || format!("doc-tab-{ix}"))
                    .aria_label(format!("标签 {label}"))
                    .label(label)
                    .selected(ix == self.active)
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
                    ),
            );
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

    pub(crate) fn effective_diagnostics(&self, cx: &App) -> Vec<DiagEntry> {
        // The panel reports the preview entry's results, so its scope always
        // matches what the preview compiled. Without a pin the entry is the
        // focused document and nothing changes.
        if let Some(ix) = self.pinned_doc_index() {
            let doc = &self.documents[ix];
            if self.lsp_bridge_ready {
                return doc.lsp_diagnostics.clone();
            }
            let text = doc.editor_text(cx);
            return convert_engine_diagnostics(&doc.engine_diagnostics, &text);
        }
        if self.pinned_entry.is_some() {
            // The pinned file compiles from disk; its text is re-read here
            // for the byte-range conversion, mirroring what the compile was
            // seeded with.
            let text = self
                .pinned_entry
                .as_deref()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default();
            return convert_engine_diagnostics(&self.pinned_engine_diagnostics, &text);
        }
        let doc = self.focus_doc();
        if self.lsp_bridge_ready {
            doc.lsp_diagnostics.clone()
        } else {
            let text = doc.editor_text(cx);
            convert_engine_diagnostics(&doc.engine_diagnostics, &text)
        }
    }
}

/// Build the「新建自模板」picker wired back into the workspace: picking a
/// template opens it in a new tab; cancelling just closes.
fn build_template_picker(
    workspace: gpui::WeakEntity<WorkspaceView>,
    thumbnails: HashMap<&'static str, Arc<gpui::RenderImage>>,
    cx: &mut App,
) -> Entity<crate::template_dialog::TemplatePicker> {
    let ws_pick = workspace.clone();
    let ws_cancel = workspace;
    cx.new(|picker_cx| {
        crate::template_dialog::TemplatePicker::new(picker_cx, move |id, window, cx| {
            if let Some(workspace) = ws_pick.upgrade() {
                workspace.update(cx, |this, cx| {
                    this.template_picker = None;
                    let content = crate::templates::content(id).to_string();
                    this.open_document_tab(content, None, window, cx);
                });
            }
        })
        .with_on_cancel(move |window, cx| {
            if let Some(workspace) = ws_cancel.upgrade() {
                workspace.update(cx, |this, cx| {
                    this.template_picker = None;
                    this.focus_editor(window, cx);
                    cx.notify();
                });
            }
        })
        .with_thumbnails(thumbnails)
    })
}

/// Build the「文字颜色」palette wired back into the workspace: applying a
/// choice wraps or unwraps the selection through the format primitives,
/// records the color as recently used, closes the palette and reports the
/// change; cancelling just closes.
fn build_color_palette(
    workspace: gpui::WeakEntity<WorkspaceView>,
    recent: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<crate::color_palette::ColorPaletteOverlay> {
    let ws_apply = workspace.clone();
    let ws_cancel = workspace;
    cx.new(|palette_cx| {
        crate::color_palette::ColorPaletteOverlay::new(
            palette_cx,
            recent,
            window,
            move |choice, window, cx| {
                if let Some(workspace) = ws_apply.upgrade() {
                    workspace.update(cx, |this, cx| {
                        let recent_hex: Option<String> = match &choice {
                            crate::color_palette::ColorChoice::Named(name) => {
                                crate::color_palette::named_hex(name).map(str::to_string)
                            }
                            crate::color_palette::ColorChoice::Hex(hex) => {
                                crate::color_palette::normalize_hex(hex)
                            }
                            crate::color_palette::ColorChoice::Clear => None,
                        };
                        let label = match &choice {
                            crate::color_palette::ColorChoice::Named(name) => {
                                format!("文字颜色：{name}")
                            }
                            crate::color_palette::ColorChoice::Hex(hex) => {
                                let normalized = crate::color_palette::normalize_hex(hex)
                                    .unwrap_or_else(|| hex.clone());
                                format!("文字颜色：{normalized}")
                            }
                            crate::color_palette::ColorChoice::Clear => {
                                "已清除文字颜色".to_string()
                            }
                        };
                        match choice {
                            crate::color_palette::ColorChoice::Named(name) => {
                                this.apply_format(
                                    |t, r| {
                                        crate::format::wrap_color_plan(
                                            t,
                                            r,
                                            crate::format::ColorValue::Named(name),
                                        )
                                    },
                                    window,
                                    cx,
                                );
                            }
                            crate::color_palette::ColorChoice::Hex(hex) => {
                                let normalized =
                                    crate::color_palette::normalize_hex(&hex).unwrap_or(hex);
                                this.apply_format(
                                    move |t, r| {
                                        crate::format::wrap_color_plan(
                                            t,
                                            r,
                                            crate::format::ColorValue::Hex(&normalized),
                                        )
                                    },
                                    window,
                                    cx,
                                );
                            }
                            crate::color_palette::ColorChoice::Clear => {
                                this.apply_format(crate::format::unwrap_color_plan, window, cx);
                            }
                        }
                        if let Some(hex) = recent_hex {
                            this.settings.push_recent_color(&hex);
                            this.save_settings();
                        }
                        this.color_palette = None;
                        window.push_notification(
                            gpui_component::notification::Notification::info(label),
                            cx,
                        );
                        this.focus_editor(window, cx);
                    });
                }
            },
        )
        .with_on_cancel(move |window, cx| {
            if let Some(workspace) = ws_cancel.upgrade() {
                workspace.update(cx, |this, cx| {
                    this.color_palette = None;
                    this.focus_editor(window, cx);
                    cx.notify();
                });
            }
        })
    })
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_pending_open(window, cx);
        self.sync_window_title(window);
        let theme = cx.theme().clone();

        let editor_pane = self.render_editor_pane(window, cx).into_any_element();
        let preview_pane = self.render_preview_pane(window, cx).into_any_element();
        let (left, right) = match self.settings.preview_side {
            PreviewSide::Right => (editor_pane, preview_pane),
            PreviewSide::Left => (preview_pane, editor_pane),
        };

        v_flex()
            // Key context for the workspace-scoped key bindings (find,
            // insert link): scoped entries rank below the editor's own
            // context, so its cmd-f / ctrl-k keep working while typing.
            .key_context("Workspace")
            .size_full()
            .text_color(theme.foreground)
            // New and open land in their own tab, so they cannot discard
            // the current document and need no confirmation.
            .on_action(cx.listener(|this, _: &New, window, cx| {
                if this.modal_open() {
                    return;
                }
                this.open_document_tab(String::new(), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Open, _, cx| {
                if this.modal_open() {
                    return;
                }
                this.handle_open(cx);
            }))
            .on_action(cx.listener(|this, action: &OpenRecent, window, cx| {
                if this.modal_open() {
                    return;
                }
                this.open_recent(action.path.clone(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &Close, window, cx| {
                if this.modal_open() {
                    return;
                }
                // cmd-w closes the focused group's document; with the split
                // closed that is simply the active tab. The empty
                // placeholder owns no document, so it never closes one.
                if this.focused_pane == PaneFocus::Secondary && this.secondary_active.is_none() {
                    return;
                }
                let id = this.focus_doc().id;
                this.request_close_document(id, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSplit, window, cx| this.toggle_split(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                this.guard_unsaved_changes(PendingFileAction::Quit, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearRecentFiles, _, cx| {
                this.settings.recent_files.clear();
                this.save_settings();
                this.refresh_app_menus(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &RevealInFinder, _, _| this.reveal_current_document()))
            .on_action(cx.listener(|this, _: &PinPreviewEntry, _, cx| this.pin_preview_entry(cx)))
            .on_action(
                cx.listener(|this, _: &UnpinPreviewEntry, _, cx| this.unpin_preview_entry(cx)),
            )
            .on_action(cx.listener(|this, _: &Save, window, cx| this.handle_save(window, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| this.handle_save_as(window, cx)))
            .on_action(cx.listener(|this, _: &ExportPdf, _, cx| this.handle_export_pdf(cx)))
            .on_action(cx.listener(|this, _: &TogglePreviewSide, _, cx| this.toggle_side(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleSymbols, window, cx| this.toggle_symbols(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleTree, window, cx| this.toggle_tree(window, cx)))
            .on_action(cx.listener(|this, _: &PinTreeRoot, _, cx| this.handle_pin_tree_root(cx)))
            .on_action(cx.listener(|this, _: &UnpinTreeRoot, _, cx| this.unpin_tree_root(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleDiagnostics, _, cx| this.toggle_diagnostics(cx)),
            )
            .on_action(cx.listener(|this, _: &RefreshPreview, _, cx| {
                if this.modal_open() {
                    return;
                }
                this.submit_entry(cx);
                // The status surfaces report the entry; flip whichever slot
                // currently carries it.
                match this.pinned_doc_index() {
                    Some(ix) => this.documents[ix].compile_status = CompileStatus::Compiling,
                    None if this.pinned_entry.is_some() => this.clear_pinned_slots(),
                    None => this.focus_doc_mut().compile_status = CompileStatus::Compiling,
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| {
                this.zoom_focused(Some(settings::ZOOM_STEP), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, window, cx| {
                this.zoom_focused(Some(-settings::ZOOM_STEP), window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ZoomReset, window, cx| this.zoom_focused(None, window, cx)),
            )
            // Appearance: real implementations backed by settings persistence.
            .on_action(cx.listener(|this, _: &SetThemeSystem, _, cx| {
                this.set_theme_mode(settings::ThemeModeSetting::System, cx)
            }))
            .on_action(cx.listener(|this, _: &SetThemeLight, _, cx| {
                this.set_theme_mode(settings::ThemeModeSetting::Light, cx)
            }))
            .on_action(cx.listener(|this, _: &SetThemeDark, _, cx| {
                this.set_theme_mode(settings::ThemeModeSetting::Dark, cx)
            }))
            .on_action(cx.listener(|_, _: &OpenTypstDocs, _, _| open_typst_docs()))
            .on_action(cx.listener(|_, _: &About, window, cx| {
                window.push_notification(
                    gpui_component::notification::Notification::info(format!(
                        "typst-writer {}",
                        env!("CARGO_PKG_VERSION")
                    )),
                    cx,
                );
            }))
            // Real: view switches, auto-save and export actions, all
            // backed by settings or the export module.
            .on_action(
                cx.listener(|this, _: &ToggleLivePreview, _, cx| this.toggle_live_preview(cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleScrollSync, _, cx| this.toggle_scroll_sync(cx)))
            .on_action(cx.listener(|this, _: &ToggleLineNumbers, window, cx| {
                this.toggle_line_numbers(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleSoftWrap, window, cx| {
                    this.toggle_soft_wrap(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleAutoSave, _, cx| this.toggle_auto_save(cx)))
            .on_action(
                cx.listener(|this, _: &ExportPng, window, cx| this.handle_export_png(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ExportHtml, _, cx| this.handle_export_html(cx)))
            // Find and replace open the editor's built-in search overlay
            // (replace adds the replacement row). While the editor holds
            // focus its own cmd-f binding opens the same overlay first, so
            // these handlers answer the menu items and the keys pressed
            // outside the editor.
            .on_action(cx.listener(|this, _: &Find, _, cx| this.open_editor_search(false, cx)))
            .on_action(cx.listener(|this, _: &Replace, _, cx| this.open_editor_search(true, cx)))
            // Insert menu: snippets go through the same one-step undoable
            // EditPlan channel as the format commands; the table and link
            // commands open their dialogs first.
            .on_action(cx.listener(|this, _: &InlineMath, window, cx| {
                this.apply_format(
                    |t, r| crate::insert::insert_snippet(t, r, crate::insert::INLINE_MATH),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &BlockMath, window, cx| {
                this.apply_format(
                    |t, r| crate::insert::insert_snippet(t, r, crate::insert::BLOCK_MATH),
                    window,
                    cx,
                )
            }))
            .on_action(
                cx.listener(|this, _: &InsertTable, window, cx| this.open_table_dialog(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &InsertImage, window, cx| this.insert_image(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &InsertLink, window, cx| this.open_link_dialog(window, cx)),
            )
            .on_action(cx.listener(|this, _: &InsertOutline, window, cx| {
                this.apply_format(
                    |t, r| crate::insert::insert_snippet(t, r, crate::insert::OUTLINE),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &InsertHorizontalRule, window, cx| {
                this.apply_format(
                    |t, r| crate::insert::insert_snippet(t, r, crate::insert::HORIZONTAL_RULE),
                    window,
                    cx,
                )
            }))
            // Navigation: the goto dialog, the outline sidebar and the
            // cursor history commands.
            .on_action(
                cx.listener(|this, _: &GotoLine, window, cx| this.open_goto_dialog(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &GotoOutline, window, cx| this.toggle_outline(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CursorBack, window, cx| this.handle_cursor_back(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CursorForward, window, cx| {
                this.handle_cursor_forward(window, cx)
            }))
            // Wired to the format primitives module and overlay pickers.
            .on_action(cx.listener(|this, _: &NewFromTemplate, window, cx| {
                if this.modal_open() {
                    return;
                }
                this.open_template_picker(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &TextColor, window, cx| this.open_color_palette(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleBold, window, cx| {
                this.apply_format(
                    |t, r| crate::format::wrap_selection_plan(t, r, crate::format::CharStyle::Bold),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleItalic, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(t, r, crate::format::CharStyle::Italic)
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleUnderline, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(
                            t,
                            r,
                            crate::format::CharStyle::Underline,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleStrike, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(t, r, crate::format::CharStyle::Strike)
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ToggleHighlight, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(
                            t,
                            r,
                            crate::format::CharStyle::Highlight,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ClearFormatting, window, cx| {
                this.apply_format(crate::format::clear_formatting_plan, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Blockquote, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(t, r, crate::format::CharStyle::Quote)
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &AlignCenter, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(
                            t,
                            r,
                            crate::format::CharStyle::AlignCenter,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &AlignLeft, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(
                            t,
                            r,
                            crate::format::CharStyle::AlignLeft,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &AlignRight, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::wrap_selection_plan(
                            t,
                            r,
                            crate::format::CharStyle::AlignRight,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Heading1, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(t, r, crate::format::LineOp::Heading(1))
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Heading2, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(t, r, crate::format::LineOp::Heading(2))
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &Heading3, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(t, r, crate::format::LineOp::Heading(3))
                    },
                    window,
                    cx,
                )
            }))
            // Shift the covered heading levels by one; plain lines only gain
            // a heading when demoting (positive shift), and promote never
            // cancels a heading (see `LineOp::HeadingShift`).
            .on_action(cx.listener(|this, _: &HeadingPromote, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(
                            t,
                            r,
                            crate::format::LineOp::HeadingShift(-1),
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &HeadingDemote, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(
                            t,
                            r,
                            crate::format::LineOp::HeadingShift(1),
                        )
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &CodeBlock, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(t, r, crate::format::LineOp::CodeFence)
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &BulletList, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(t, r, crate::format::LineOp::BulletList)
                    },
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &OrderedList, window, cx| {
                this.apply_format(
                    |t, r| {
                        crate::format::transform_lines_plan(
                            t,
                            r,
                            crate::format::LineOp::OrderedList,
                        )
                    },
                    window,
                    cx,
                )
            }))
            .child(self.render_title_bar(cx))
            .child(
                div().flex_1().min_h_0().child(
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
                ),
            )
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

static DOCUMENT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Replace a document atomically: write and sync a sibling temp file, then
/// rename it over the destination. If any step fails, the original file is
/// left untouched and the temp file is cleaned up.
pub(crate) fn write_document_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document.typ".to_string());
    let sequence = DOCUMENT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        sequence
    ));
    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Stable-in-process digest of the document text, to tell "edited back to
/// the saved state" from "edited".
fn digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Disk state a document was last opened, saved or reloaded against:
/// modification time plus size, all a stat can tell without reading the
/// file back. A rewrite that preserves both values (same-size write inside
/// one timestamp step) is indistinguishable at this cost; reloads of dirty
/// documents additionally go through a confirmation, so nothing is ever
/// silently overwritten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiskSnapshot {
    mtime: Option<SystemTime>,
    size: u64,
}

impl DiskSnapshot {
    /// Snapshot `path`'s current disk state; `None` when the file cannot be
    /// stated (missing or inaccessible).
    pub(crate) fn stat(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            mtime: metadata.modified().ok(),
            size: metadata.len(),
        })
    }
}

/// Whether `current` describes a file state other than `baseline`. Either
/// side missing (the file vanished, or there never was a baseline) never
/// counts as a change: with nothing comparable, no note should fire.
fn snapshot_differs(baseline: Option<DiskSnapshot>, current: Option<DiskSnapshot>) -> bool {
    match (baseline, current) {
        (Some(baseline), Some(current)) => baseline != current,
        _ => false,
    }
}

/// Whether `path`'s disk state now differs from `baseline`.
fn disk_differs(baseline: Option<DiskSnapshot>, path: &Path) -> bool {
    snapshot_differs(baseline, DiskSnapshot::stat(path))
}

/// URI used for the active editor document.
fn document_uri(path: Option<&Path>) -> String {
    path.map(crate::providers::path_to_uri)
        .unwrap_or_else(|| "file:///untitled.typ".to_string())
}

/// Directory used by the Typst engine to resolve relative resources.
fn document_root(path: Option<&Path>) -> Option<PathBuf> {
    path.and_then(Path::parent)
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// Virtual path of `path` under `root` in the engine's project form: a
/// leading slash with forward-slash separators (`/chapters/b.typ`). `None`
/// when `path` does not live inside `root` or is the root itself, and for
/// paths with non-UTF-8 components.
fn relative_vpath(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    if relative.as_os_str().is_empty() {
        return None;
    }
    let mut vpath = String::new();
    for component in relative.components() {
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

/// Convert a tw-lsp range into an `lsp_types` range.
fn lsp_range(range: tw_lsp::LspRange) -> lsp_types::Range {
    lsp_types::Range {
        start: lsp_types::Position {
            line: range.start.line,
            character: range.start.character,
        },
        end: lsp_types::Position {
            line: range.end.line,
            character: range.end.character,
        },
    }
}

/// Accumulate engine diagnostics into the badge counts, with the same
/// severity mapping the diagnostics panel uses.
fn add_engine_counts(counts: &mut DiagnosticCounts, diagnostics: &[tw_typst_engine::Diagnostic]) {
    for diagnostic in diagnostics {
        counts.add(match diagnostic.severity {
            Severity::Error => 1,
            Severity::Warning => 2,
        });
    }
}

/// Convert the entry's engine diagnostics into panel rows against `text`.
/// Byte ranges for diagnostics in other files cannot be converted with this
/// text; those rows stay informative and display the originating path.
fn convert_engine_diagnostics(
    diagnostics: &[tw_typst_engine::Diagnostic],
    text: &str,
) -> Vec<DiagEntry> {
    diagnostics
        .iter()
        .filter_map(|d| {
            let (range, line_label) = if d.file.is_some() {
                (
                    lsp_types::Range {
                        start: lsp_types::Position {
                            line: 0,
                            character: 0,
                        },
                        end: lsp_types::Position {
                            line: 0,
                            character: 0,
                        },
                    },
                    String::new(),
                )
            } else {
                let byte_range = d.range.clone()?;
                let range = bridge::byte_range_to_lsp_range(text, byte_range)?;
                (range, (range.start.line + 1).to_string())
            };
            Some(DiagEntry {
                severity: match d.severity {
                    Severity::Error => 1,
                    Severity::Warning => 2,
                },
                message: d.message.clone(),
                range,
                line_label,
                file: d.file.clone(),
            })
        })
        .collect()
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
        let mut counts = DiagnosticCounts::default();
        for severity in [1, 1, 2, 3, 4] {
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
