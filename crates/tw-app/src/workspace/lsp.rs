//! Language-server pipeline: spawning the tinymist client, wiring the
//! editor providers, keeping `didOpen`/`didClose` balanced per document,
//! and routing pushed diagnostics onto the workspace side.

use super::*;

impl WorkspaceView {
    pub(crate) fn spawn_lsp(&mut self, cx: &mut Context<Self>) {
        // The server logs its own progress on stderr. Routing it to a file
        // keeps the terminal that launched the app readable; `TW_LSP_STDERR
        // =inherit` restores the terminal feed, `=off` discards it.
        let stderr = match std::env::var("TW_LSP_STDERR").as_deref() {
            Ok("inherit") => tw_lsp::LspStderr::Inherit,
            Ok("off") => tw_lsp::LspStderr::Null,
            _ => crate::bridge::app_data_dir()
                .map(|dir| tw_lsp::LspStderr::File(dir.join("logs").join("lsp-stderr.log")))
                .unwrap_or(tw_lsp::LspStderr::Null),
        };
        // Release packages bundle tinymist next to the executable and that
        // copy wins; the bare PATH name only serves development builds.
        let server_command = tw_lsp::ServerCommand::from_environment();
        log::info!("tw-app: language server: {}", server_command.program);
        let config = tw_lsp::ClientConfig {
            server_command,
            stderr,
            ..tw_lsp::ClientConfig::default()
        };
        let spawned = tw_lsp::spawn(config);
        let (client, events) = match spawned {
            Ok(pair) => pair,
            Err(_) => return,
        };
        let root_path = self
            .active_doc()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|path| !path.as_os_str().is_empty())
            .and_then(Path::to_str);
        let initialize_result = match client.initialize(root_path) {
            Ok(result) => result,
            Err(error) => {
                log::warn!("tw-app: tinymist initialize failed: {error}");
                return;
            }
        };
        let connected = crate::providers::ConnectedLsp::from_initialize(client, &initialize_result);

        self.lsp = Some(connected);
        self.lsp_bridge_ready = true;

        // Open the active document and wire the tinymist-backed providers into
        // the editor (completion, hover, go-to-definition, semantic tokens when
        // advertised).
        let ix = self.active;
        let text = self.editor_text(cx);
        self.lsp_sync_document_uri(ix, &text, cx);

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
        semantic_tokens: Option<Arc<crate::semantic_tokens::SemanticTokenMap>>,
        uri: String,
        cx: &mut Context<Self>,
    ) {
        let bridge = std::rc::Rc::new(crate::providers::LspBridge {
            client,
            uri,
            semantic_tokens,
        });
        self.documents[ix].editor.update(cx, |ed, cx| {
            crate::providers::install_providers_on_editor(ed, bridge, cx);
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
    pub(crate) fn lsp_sync_document_uri(&mut self, ix: usize, text: &str, cx: &mut Context<Self>) {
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
            self.install_lsp_providers(
                ix,
                lsp.client.clone(),
                lsp.semantic_tokens.clone(),
                uri,
                cx,
            );
        }
    }

    /// Tell the language server a document tab is gone, keeping
    /// `didOpen`/`didClose` balanced.
    pub(crate) fn lsp_close_document(&mut self, ix: usize) {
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

    /// [`Self::apply_doc_diagnostics`] for the left group's document.
    pub(crate) fn apply_editor_diagnostics(&mut self, text: &str, cx: &mut Context<Self>) {
        let ix = self.active;
        self.apply_doc_diagnostics(ix, text, cx);
    }
}
