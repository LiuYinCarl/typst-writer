//! The main workspace: split layout with editor pane on one side and the
//! preview / symbol pane on the other, plus toolbar, diagnostics panel and
//! status bar.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::input::{Editor, EditorState, InputEvent, InputState};
use gpui_component::{ActiveTheme, h_resizable, resizable_panel};
use tw_editor_core::DocumentBuffer;
use tw_symbols::SymbolCatalog;
use tw_typst_engine::{Engine, EngineError, EngineEvent};

use crate::bridge;
use crate::diagnostics_panel::DiagEntry;
use crate::settings::{self, PreviewSide, Settings};
use crate::{
    ExportPdf, New, Open, RefreshPreview, Save, SaveAs, ToggleDiagnostics, TogglePreviewSide,
    ToggleSymbols,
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

点工具栏的"符号面板"按钮，可搜索并插入 α、β、∑、∫ 等符号。

#table(
  columns: 3,
  [功能], [状态], [快捷键],
  [实时预览], [已实现], [自动],
  [PDF 导出], [已实现], [菜单栏],
)"#;

/// How long typing waits before triggering a compile / LSP sync.
const COMPILE_DEBOUNCE: Duration = Duration::from_millis(150);

/// Shared height of the editor and preview pane headers.
pub(crate) const PANE_HEADER_HEIGHT: f32 = 30.0;

/// Compile status shown in the toolbar and status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileStatus {
    Compiling,
    Ok(u64),
    Failed(String),
}

pub struct WorkspaceView {
    pub(crate) editor: Entity<EditorState>,
    pub(crate) symbol_query: Entity<InputState>,
    pub(crate) engine: Arc<Engine>,
    pub(crate) lsp: Option<crate::providers::ConnectedLsp>,
    pub(crate) lsp_bridge_ready: bool,
    pub(crate) file_path: Option<PathBuf>,
    pub(crate) pages: Vec<Arc<gpui::RenderImage>>,
    pub(crate) page_sizes: Vec<(f64, f64)>,
    pub(crate) preview_width: Arc<Mutex<Option<gpui::Pixels>>>,
    pub(crate) page_bounds: Arc<Mutex<Vec<Option<gpui::Bounds<Pixels>>>>>,
    pub(crate) engine_diagnostics: Vec<tw_typst_engine::Diagnostic>,
    pub(crate) lsp_diagnostics: Vec<DiagEntry>,
    pub(crate) last_output: Option<Arc<tw_typst_engine::CompileOutput>>,
    pub(crate) compile_status: CompileStatus,
    pub(crate) stats: tw_editor_core::DocStats,
    pub(crate) settings: Settings,
    pub(crate) settings_path: Option<PathBuf>,
    pub(crate) catalog: SymbolCatalog,
    pub(crate) usage: tw_symbols::UsageStore,
    pub(crate) usage_path: Option<PathBuf>,
    pub(crate) selected_category: Option<tw_symbols::Category>,
    changed_version: u64,
    compiled_version: u64,
    pending_open: Option<PathBuf>,
    pending_save_as: Option<PathBuf>,
    pending_pdf: Option<Vec<u8>>,
}

impl EventEmitter<()> for WorkspaceView {}

impl WorkspaceView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, initial_file: Option<PathBuf>) -> Self {
        let settings_path = settings::settings_path();
        let app_settings = settings_path
            .as_deref()
            .map(settings::load)
            .unwrap_or_default();
        let usage_path = bridge::app_data_dir().map(|dir| dir.join("symbol_usage.json"));
        let usage = usage_path
            .as_deref()
            .map(tw_symbols::UsageStore::load)
            .unwrap_or_default();

        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("typst")
                .default_value(DEFAULT_DOC)
        });
        let symbol_query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索符号…"));

        let engine = Arc::new(Engine::new(Default::default()).expect("engine init"));
        engine.submit(DEFAULT_DOC.to_string());

        let view = cx.entity();
        cx.subscribe(&editor, move |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.on_editor_changed(cx);
            }
        })
        .detach();
        let _ = &view;

        cx.subscribe(&symbol_query, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
                let _ = this;
            }
        })
        .detach();

        let mut this = Self {
            editor,
            symbol_query,
            engine,
            lsp: None,
            lsp_bridge_ready: false,
            file_path: None,
            pages: Vec::new(),
            page_bounds: Arc::new(Mutex::new(Vec::new())),
            page_sizes: Vec::new(),
            preview_width: Arc::new(Mutex::new(None)),
            engine_diagnostics: Vec::new(),
            lsp_diagnostics: Vec::new(),
            last_output: None,
            compile_status: CompileStatus::Compiling,
            stats: DocumentBuffer::from_str(DEFAULT_DOC).stats(),
            settings: app_settings,
            settings_path,
            catalog: SymbolCatalog::build(),
            usage,
            usage_path,
            selected_category: None,
            changed_version: 1,
            compiled_version: 0,
            pending_open: None,
            pending_save_as: None,
            pending_pdf: None,
        };

        // Open the document passed on the command line, if any. Note
        // `set_value` suppresses change events, so the engine and stats are
        // updated explicitly here.
        if let Some(path) = initial_file {
            let path = absolute_path(path);
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    this.file_path = Some(path.clone());
                    this.engine.set_root_dir(document_root(Some(&path)));
                    this.editor.update(cx, |ed, cx| {
                        ed.set_value(text.clone(), window, cx);
                    });
                    this.stats = DocumentBuffer::from_str(&text).stats();
                    this.engine.submit(text);
                }
                Err(e) => {
                    this.compile_status =
                        CompileStatus::Failed(format!("无法读取 {}: {e}", path.display()));
                }
            }
        }

        this.spawn_engine_pump(cx);
        this.spawn_lsp(cx);
        this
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
                let diagnostics = output.diagnostics.clone();
                let status = if output
                    .diagnostics
                    .iter()
                    .any(|d| d.severity == tw_typst_engine::Severity::Error)
                {
                    CompileStatus::Failed(format!(
                        "{} 个错误",
                        output
                            .diagnostics
                            .iter()
                            .filter(|d| d.severity == tw_typst_engine::Severity::Error)
                            .count()
                    ))
                } else {
                    CompileStatus::Ok(output.compile_ms)
                };
                let output = Arc::clone(&output);
                this.update(cx, |this, cx| {
                    this.compiled_version = version;
                    this.pages = pages;
                    this.page_sizes = sizes;
                    *this.page_bounds.lock().unwrap() = vec![None; this.pages.len()];
                    this.last_output = Some(output);
                    this.compile_status = status;
                    this.engine_diagnostics = diagnostics;
                    if !this.lsp_bridge_ready {
                        let text = this.editor_text(cx);
                        this.apply_editor_diagnostics(&text, cx);
                    }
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
        let uri = document_uri(self.file_path.as_deref());
        let root_path = self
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

        // Wire the tinymist-backed providers into the editor (completion,
        // hover, go-to-definition).
        self.install_lsp_providers(client.clone(), uri.clone(), cx);

        self.lsp = Some(crate::providers::ConnectedLsp {
            client,
            uri: uri.clone(),
        });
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
                let Some(active) = self.lsp.as_ref() else {
                    return;
                };
                // Ignore diagnostics left over from a previous document or
                // an older edit version. Tinymist reports batching latency,
                // so results can arrive after the editor has moved on.
                if active.uri != uri
                    || version.is_some_and(|version| {
                        version < 0 || Some(version as u64) != Some(self.changed_version)
                    })
                {
                    return;
                }
                let text = self.editor_text(cx);
                self.lsp_diagnostics = diagnostics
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
                if self.lsp_bridge_ready {
                    self.apply_editor_diagnostics(&text, cx);
                }
                cx.notify();
            }
            tw_lsp::LspEvent::ServerMessage { .. } => {}
            tw_lsp::LspEvent::Exited(_) => {
                self.lsp = None;
                self.lsp_bridge_ready = false;
                self.lsp_diagnostics.clear();
                self.clear_lsp_providers(cx);
                let text = self.editor_text(cx);
                self.apply_editor_diagnostics(&text, cx);
                cx.notify();
            }
        }
    }

    fn install_lsp_providers(
        &self,
        client: tw_lsp::ClientHandle,
        uri: String,
        cx: &mut Context<Self>,
    ) {
        let bridge = std::rc::Rc::new(crate::providers::LspBridge { client, uri });
        self.editor.update(cx, |ed, cx| {
            let lsp = ed.lsp_mut();
            lsp.completion_provider = Some(bridge.clone());
            lsp.hover_provider = Some(bridge.clone());
            lsp.definition_provider = Some(bridge.clone());
            ed.refresh(cx);
        });
    }

    fn clear_lsp_providers(&self, cx: &mut Context<Self>) {
        self.editor.update(cx, |ed, cx| {
            let lsp = ed.lsp_mut();
            lsp.completion_provider = None;
            lsp.hover_provider = None;
            lsp.definition_provider = None;
            ed.refresh(cx);
        });
    }

    /// Reset the language server's view to a newly loaded document and
    /// re-point all editor providers at its URI.
    fn reset_lsp_document(&mut self, uri: String, text: &str, cx: &mut Context<Self>) {
        self.lsp_diagnostics.clear();
        self.changed_version = 1;
        if let Some(lsp) = self.lsp.as_ref() {
            let old_uri = lsp.uri.clone();
            let client = lsp.client.clone();
            client.did_close(&old_uri);
            client.did_open(&uri, text);
            if let Some(lsp) = self.lsp.as_mut() {
                lsp.uri = uri.clone();
            }
            self.install_lsp_providers(client, uri, cx);
        }
    }

    pub(crate) fn editor_text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    fn on_editor_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.editor_text(cx);
        self.stats = DocumentBuffer::from_str(&text).stats();
        self.changed_version += 1;
        let version = self.changed_version;

        self.engine.submit(text.clone());
        if let Some(lsp) = self.lsp.as_ref() {
            lsp.client.did_change(&lsp.uri, version as i32, &text);
        }

        // Debounced follow-up: nothing to do for tinymist (it pushes
        // diagnostics), but if it is absent we surface engine diagnostics on
        // the editor squiggles as soon as the compile lands.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COMPILE_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this.changed_version == version && !this.lsp_bridge_ready {
                    let text = this.editor_text(cx);
                    this.apply_editor_diagnostics(&text, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn apply_editor_diagnostics(&mut self, text: &str, cx: &mut Context<Self>) {
        let source = if self.lsp_bridge_ready {
            self.lsp_diagnostics
                .iter()
                .map(|d| (d.range, d.message.clone(), d.severity))
                .collect::<Vec<_>>()
        } else {
            self.engine_diagnostics
                .iter()
                // Byte ranges for diagnostics in other files are relative to
                // those files and must not be painted onto the main editor.
                .filter(|d| d.file.is_none())
                .filter_map(|d| {
                    let range = d.range.clone()?;
                    let lsp = bridge::byte_range_to_lsp_range(text, range)?;
                    let severity = match d.severity {
                        tw_typst_engine::Severity::Error => 1,
                        tw_typst_engine::Severity::Warning => 2,
                    };
                    Some((lsp, d.message.clone(), severity))
                })
                .collect()
        };

        self.editor.update(cx, |ed, cx| {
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

    pub fn save_settings(&mut self) {
        if let Some(path) = self.settings_path.clone() {
            settings::save(&path, &self.settings).ok();
        }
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
        self.editor.update(cx, |ed, cx| {
            ed.insert(text, window, cx);
        });
        self.usage.record_use(&entry.path);
        self.save_usage();
        cx.notify();
    }

    pub(crate) fn jump_to_byte(
        &mut self,
        byte: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.editor_text(cx);
        let Some(pos) = tw_text::byte_to_utf16_pos(&text, byte) else {
            return;
        };
        self.editor.update(cx, |ed, cx| {
            ed.set_cursor_position(
                lsp_types::Position {
                    line: pos.line,
                    character: pos.character,
                },
                window,
                cx,
            );
        });
        cx.notify();
    }

    fn load_document(
        &mut self,
        text: String,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root_dir = document_root(path.as_deref());
        self.file_path = path;
        let uri = document_uri(self.file_path.as_deref());
        self.editor.update(cx, |ed, cx| {
            ed.set_value(text.clone(), window, cx);
        });
        self.stats = DocumentBuffer::from_str(&text).stats();
        self.engine_diagnostics.clear();
        self.lsp_diagnostics.clear();
        self.last_output = None;
        self.compiled_version = 0;
        self.pages.clear();
        self.page_sizes.clear();
        self.page_bounds.lock().unwrap().clear();
        self.compile_status = CompileStatus::Compiling;
        self.engine.set_root_dir(root_dir);
        self.engine.submit(text.clone());
        self.reset_lsp_document(uri, &text, cx);
        self.apply_editor_diagnostics(&text, cx);
        cx.notify();
    }

    fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = absolute_path(path);
        let Ok(text) = std::fs::read_to_string(&path) else {
            self.compile_status = CompileStatus::Failed(format!("无法读取 {}", path.display()));
            cx.notify();
            return;
        };
        self.load_document(text, Some(path), window, cx);
    }

    fn write_to_path(&mut self, path: PathBuf, _window: &mut Window, cx: &mut Context<Self>) {
        let path = absolute_path(path);
        let text = self.editor_text(cx);
        let path_changed = self.file_path.as_deref() != Some(path.as_path());
        match std::fs::write(&path, &text) {
            Ok(()) => {
                self.file_path = Some(path);
                if path_changed {
                    let uri = document_uri(self.file_path.as_deref());
                    self.engine
                        .set_root_dir(document_root(self.file_path.as_deref()));
                    self.engine.submit(text.clone());
                    self.compile_status = CompileStatus::Compiling;
                    self.reset_lsp_document(uri, &text, cx);
                    self.apply_editor_diagnostics(&text, cx);
                }
            }
            Err(e) => {
                self.compile_status = CompileStatus::Failed(format!("保存失败：{e}"));
            }
        }
        cx.notify();
    }

    pub fn handle_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.file_path.clone() {
            Some(path) => self.write_to_path(path, window, cx),
            None => self.handle_save_as(window, cx),
        }
    }

    pub fn handle_save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub fn handle_export_pdf(&mut self, cx: &mut Context<Self>) {
        let engine = Arc::clone(&self.engine);
        let task = cx.background_spawn(async move { engine.export_pdf(Duration::from_secs(10)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(bytes) => {
                    this.compile_status = CompileStatus::Ok(0);
                    this.pending_pdf = Some(bytes);
                    cx.notify();
                }
                Err(EngineError::Timeout) => {
                    this.compile_status = CompileStatus::Failed("导出超时".to_string());
                    cx.notify();
                }
                Err(e) => {
                    this.compile_status = CompileStatus::Failed(format!("导出失败：{e}"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn drain_pending_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.pending_open.take() {
            self.open_path(path, window, cx);
        }
        if let Some(path) = self.pending_save_as.take() {
            self.write_to_path(path, window, cx);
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
                this.update(cx, |this, cx| {
                    this.compile_status = match result {
                        Ok(()) => CompileStatus::Ok(0),
                        Err(e) => CompileStatus::Failed(format!("PDF 写入失败：{e}")),
                    };
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn toggle_side(&mut self, cx: &mut Context<Self>) {
        self.settings.preview_side = match self.settings.preview_side {
            PreviewSide::Right => PreviewSide::Left,
            PreviewSide::Left => PreviewSide::Right,
        };
        self.save_settings();
        cx.notify();
    }

    /// Show or hide the symbol drawer over the source editor.
    pub fn set_symbols_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.settings.symbols_visible == visible {
            return;
        }
        self.settings.symbols_visible = visible;
        self.save_settings();
        cx.notify();
    }

    fn toggle_symbols(&mut self, cx: &mut Context<Self>) {
        self.set_symbols_visible(!self.settings.symbols_visible, cx);
    }

    /// Current `(editor, preview)` zoom levels, exposed for UI verification.
    pub fn zoom_levels(&self) -> (f32, f32) {
        (self.settings.editor_zoom, self.settings.zoom)
    }

    fn adjust_editor_zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.settings.editor_zoom = settings::adjusted_zoom(self.settings.editor_zoom, delta);
        self.save_settings();
        cx.notify();
    }

    fn adjust_preview_zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.settings.zoom = settings::adjusted_zoom(self.settings.zoom, delta);
        self.save_settings();
        cx.notify();
    }

    fn toggle_diagnostics(&mut self, cx: &mut Context<Self>) {
        self.settings.diagnostics_visible = !self.settings.diagnostics_visible;
        self.save_settings();
        cx.notify();
    }

    fn render_toolbar_button(&self, label: &str, active: bool, cx: &gpui::App) -> gpui::Div {
        let theme = cx.theme().clone();
        let (fg, bg) = if active {
            (theme.accent_foreground, theme.accent)
        } else {
            (theme.secondary_foreground, theme.secondary)
        };
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .text_size(rems(0.8))
            .text_color(fg)
            .bg(bg)
            .hover(move |s| s.bg(theme.secondary_hover))
            .cursor_pointer()
            .child(label.to_string())
    }

    fn render_status_bar(&self, cx: &gpui::App) -> gpui::Div {
        let theme = cx.theme().clone();
        let (status_text, status_color) = match &self.compile_status {
            CompileStatus::Compiling => ("编译中…".to_string(), theme.muted_foreground),
            CompileStatus::Ok(ms) => (format!("已编译（{ms}ms）"), theme.success),
            CompileStatus::Failed(e) => (format!("错误：{e}"), theme.danger),
        };
        let lsp_state = if self.lsp_bridge_ready {
            "tinymist 已连接"
        } else {
            "tinymist 未连接（仅本地检查）"
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(26.))
            .w_full()
            .bg(theme.background)
            .border_t_1()
            .border_color(theme.border)
            .text_size(rems(0.75))
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .text_color(status_color)
                    .child(gpui::SharedString::from(status_text)),
            )
            .child(format!(
                "{} 字 / {} 词 / {} 行",
                self.stats.chars, self.stats.words, self.stats.lines
            ))
            .child(lsp_state)
    }

    fn render_editor_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let editor_zoom = self.settings.editor_zoom;
        let editor = Editor::new(&self.editor)
            .size_full()
            .text_size(theme.mono_font_size * editor_zoom);

        let mut pane = div()
            .size_full()
            .debug_selector(|| "editor-pane".into())
            .relative()
            .flex()
            .flex_col()
            .bg(theme.background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(PANE_HEADER_HEIGHT))
                    .bg(theme.background)
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(rems(0.75))
                    .text_color(theme.muted_foreground)
                    .child("源码")
                    .child(div().flex_1())
                    .child("缩放")
                    .child(zoom_control(
                        "editor-zoom-out",
                        "-",
                        "缩小输入区",
                        editor_zoom > settings::MIN_ZOOM,
                        ZoomTarget::Editor,
                        -settings::ZOOM_STEP,
                        cx,
                    ))
                    .child(
                        div()
                            .id("editor-zoom-label")
                            .role(Role::Label)
                            .aria_label(SharedString::from(format!(
                                "输入区缩放 {:.0}%",
                                editor_zoom * 100.0
                            )))
                            .child(SharedString::from(format!("{:.0}%", editor_zoom * 100.0))),
                    )
                    .child(zoom_control(
                        "editor-zoom-in",
                        "+",
                        "放大输入区",
                        editor_zoom < settings::MAX_ZOOM,
                        ZoomTarget::Editor,
                        settings::ZOOM_STEP,
                        cx,
                    )),
            )
            .child(div().flex_1().min_h_0().child(editor));

        if self.settings.symbols_visible {
            pane = pane.child(self.render_symbols_drawer(window, cx));
        }
        pane
    }

    pub(crate) fn effective_diagnostics(&self, cx: &App) -> Vec<DiagEntry> {
        if self.lsp_bridge_ready {
            self.lsp_diagnostics.clone()
        } else {
            let text = self.editor_text(cx);
            self.engine_diagnostics
                .iter()
                .filter_map(|d| {
                    let (range, line_label) = if d.file.is_some() {
                        // External-file byte ranges cannot be converted with
                        // the main document's text. The row stays informative
                        // and displays the originating path instead.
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
                        let range = bridge::byte_range_to_lsp_range(&text, byte_range)?;
                        (range, (range.start.line + 1).to_string())
                    };
                    Some(DiagEntry {
                        severity: match d.severity {
                            tw_typst_engine::Severity::Error => 1,
                            tw_typst_engine::Severity::Warning => 2,
                        },
                        message: d.message.clone(),
                        range,
                        line_label,
                        file: d.file.clone(),
                    })
                })
                .collect()
        }
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_pending_open(window, cx);
        let theme = cx.theme().clone();

        let editor_pane = self.render_editor_pane(window, cx);
        let preview_pane = self.render_preview_pane(window, cx);
        let (left, right) = match self.settings.preview_side {
            PreviewSide::Right => (editor_pane, preview_pane),
            PreviewSide::Left => (preview_pane, editor_pane),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(|this, _: &New, window, cx| {
                this.load_document(String::new(), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Open, _, cx| this.handle_open(cx)))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.handle_save(window, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| this.handle_save_as(window, cx)))
            .on_action(cx.listener(|this, _: &ExportPdf, _, cx| this.handle_export_pdf(cx)))
            .on_action(cx.listener(|this, _: &TogglePreviewSide, _, cx| this.toggle_side(cx)))
            .on_action(cx.listener(|this, _: &ToggleSymbols, _, cx| this.toggle_symbols(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleDiagnostics, _, cx| this.toggle_diagnostics(cx)),
            )
            .on_action(cx.listener(|this, _: &RefreshPreview, _, cx| {
                this.engine.submit(this.editor_text(cx));
                this.compile_status = CompileStatus::Compiling;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(38.))
                    .w_full()
                    .bg(theme.background)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_size(rems(0.9))
                            .text_color(theme.foreground)
                            .child(SharedString::from(
                                self.file_path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "未命名.typ".into()),
                            )),
                    )
                    .child(gpui::div().flex_1())
                    .child(
                        div()
                            .id("btn-side")
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.toggle_side(cx)),
                            )
                            .child(self.render_toolbar_button("预览换边", false, cx)),
                    )
                    .child(
                        div()
                            .id("btn-symbols")
                            .debug_selector(|| "btn-symbols".into())
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.toggle_symbols(cx)),
                            )
                            .child(self.render_toolbar_button(
                                "符号面板",
                                self.settings.symbols_visible,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("btn-diag")
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.toggle_diagnostics(cx)),
                            )
                            .child(self.render_toolbar_button(
                                "诊断",
                                self.settings.diagnostics_visible,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("btn-pdf")
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.handle_export_pdf(cx)),
                            )
                            .child(self.render_toolbar_button("导出 PDF", false, cx)),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("main-split")
                        .child(
                            resizable_panel()
                                .size_range(px(280.)..px(5000.))
                                .child(left),
                        )
                        .child(
                            resizable_panel()
                                .size_range(px(280.)..px(5000.))
                                .child(right),
                        ),
                ),
            )
            .when(self.settings.diagnostics_visible, |this| {
                this.child(crate::diagnostics_panel::render(self, window, cx))
            })
            .child(self.render_status_bar(cx))
    }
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

/// Resolve a user-supplied path against the current directory so LSP URIs and
/// Typst resource roots are always absolute.
fn absolute_path(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

#[derive(Clone, Copy)]
pub(crate) enum ZoomTarget {
    Editor,
    Preview,
}

pub(crate) fn zoom_control(
    id: &'static str,
    label: &'static str,
    aria_label: &'static str,
    enabled: bool,
    target: ZoomTarget,
    delta: f32,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let theme = cx.theme().clone();
    let background = theme.secondary;
    let hover_background = theme.secondary_hover;
    let foreground = if enabled {
        theme.secondary_foreground
    } else {
        theme.muted_foreground
    };

    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(aria_label)
        .size(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .text_size(rems(0.8))
        .bg(background)
        .text_color(foreground)
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(move |style| style.bg(hover_background))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, cx| match target {
                        ZoomTarget::Editor => this.adjust_editor_zoom(delta, cx),
                        ZoomTarget::Preview => this.adjust_preview_zoom(delta, cx),
                    }),
                )
        })
        .when(!enabled, |button| button.opacity(0.45))
        .child(label)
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
}
