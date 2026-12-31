//! Language-server pipeline: spawning the tinymist client, wiring the
//! editor providers, keeping `didOpen`/`didClose` balanced per document,
//! and routing pushed diagnostics onto the workspace side. Startup runs
//! off the UI thread and failures are visible in the status bar; an
//! unexpected server exit reconnects a bounded number of times.

use std::time::Duration;

use super::*;

/// Automatic reconnect attempts after a failed or dead start; the wait
/// before each retry doubles from [`LSP_RECONNECT_BACKOFF`].
const LSP_RECONNECT_MAX: u32 = 3;
const LSP_RECONNECT_BACKOFF: Duration = Duration::from_secs(1);

/// The wait before reconnect attempt `used + 1` (0-based), or `None` when
/// the budget is spent and the server is reported unavailable.
fn next_reconnect_delay(used: u32) -> Option<Duration> {
    (used < LSP_RECONNECT_MAX).then(|| LSP_RECONNECT_BACKOFF * (1 << used))
}

/// Test seam: when set, every workspace constructed afterwards starts this
/// command instead of [`tw_lsp::ServerCommand::from_environment`]. Headless
/// tests use it to make the server start slow deterministically, so the
/// "startup must not block" assertion cannot race a fast real tinymist.
/// Production never sets it.
static TEST_SERVER_COMMAND: std::sync::RwLock<Option<tw_lsp::ServerCommand>> =
    std::sync::RwLock::new(None);

/// Override the language server command for every later workspace. Reset
/// with `None`.
#[doc(hidden)]
pub fn set_lsp_server_command_for_testing(command: Option<tw_lsp::ServerCommand>) {
    *TEST_SERVER_COMMAND.write().unwrap() = command;
}

fn server_command() -> tw_lsp::ServerCommand {
    TEST_SERVER_COMMAND
        .read()
        .unwrap()
        .clone()
        .unwrap_or_else(tw_lsp::ServerCommand::from_environment)
}

impl WorkspaceView {
    /// Start a language-server attempt: spawn the process, run the blocking
    /// `initialize` on a thread of its own, and apply the result on the UI
    /// thread when it arrives. Called once from startup and once per
    /// scheduled reconnect.
    ///
    /// The thread is what keeps the window responsive: `initialize` blocks
    /// until the server answers (up to the client's request timeout), and
    /// GPUI's background executor shares the UI thread under the test
    /// scheduler, so an async background task would hang the window here
    /// exactly as before.
    pub(crate) fn begin_lsp_startup(&mut self, cx: &mut Context<Self>) {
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
        let server_command = server_command();
        log::info!("tw-app: language server: {}", server_command.program);
        let config = tw_lsp::ClientConfig {
            server_command,
            stderr,
            ..tw_lsp::ClientConfig::default()
        };
        let (client, events) = match tw_lsp::spawn(config) {
            Ok(pair) => pair,
            Err(error) => {
                // A missing or unusable executable stays missing: retries
                // cannot help, so this failure ends without reconnects.
                log::warn!("tw-app: tinymist spawn failed: {error}");
                self.lsp_status = crate::providers::LspStatus::Unavailable {
                    reason: "未找到 tinymist，补全与诊断不可用",
                };
                self.lsp_reconnects_used = LSP_RECONNECT_MAX;
                cx.notify();
                return;
            }
        };
        self.lsp_generation += 1;
        let generation = self.lsp_generation;
        self.lsp_status = crate::providers::LspStatus::Connecting {
            attempt: self.lsp_reconnects_used + 1,
        };
        cx.notify();

        // Owned so the initialize thread does not borrow from `self`.
        let root_path: Option<String> = self
            .active_doc()
            .file_path
            .as_deref()
            .and_then(Path::parent)
            .filter(|path| !path.as_os_str().is_empty())
            .and_then(Path::to_str)
            .map(str::to_owned);
        let (result_tx, result_rx) = mpsc::unbounded();
        let client_for_init = client.clone();
        std::thread::spawn(move || {
            let _ = result_tx.unbounded_send(client_for_init.initialize(root_path.as_deref()));
        });

        // Pump tinymist notifications into the UI. Events carry the
        // generation they belong to: after a reconnect, whatever the torn
        // down connection still delivers is dropped instead of being
        // mistaken for the new server's exit.
        let (tx, rx) = mpsc::unbounded::<(u64, tw_lsp::LspEvent)>();
        std::thread::spawn(move || {
            while let Ok(event) = events.recv() {
                if tx.unbounded_send((generation, event)).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let mut rx = rx;
            while let Some((pump_generation, event)) = rx.next().await {
                this.update(cx, |this, cx| {
                    if pump_generation == this.lsp_generation {
                        this.on_lsp_event(event, cx);
                    }
                })
                .ok();
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let mut result_rx = result_rx;
            // The channel closes without a value only if the client is
            // dropped mid-startup (workspace teardown); treat that as a
            // failed attempt so nothing hangs.
            let outcome = result_rx
                .next()
                .await
                .unwrap_or(Err(tw_lsp::LspError::ConnectionClosed));
            this.update(cx, move |this, cx| {
                this.finish_lsp_startup(generation, client, outcome, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Apply one start attempt's `initialize` outcome, unless a newer
    /// attempt has superseded it. Success wires the providers and reports
    /// ready; failure counts against the reconnect budget.
    fn finish_lsp_startup(
        &mut self,
        generation: u64,
        client: tw_lsp::ClientHandle,
        outcome: Result<serde_json::Value, tw_lsp::LspError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.lsp_generation {
            return;
        }
        let initialize_result = match outcome {
            Ok(result) => result,
            Err(error) => {
                log::warn!("tw-app: tinymist initialize failed: {error}");
                self.schedule_lsp_reconnect(cx);
                return;
            }
        };
        let connected = crate::providers::ConnectedLsp::from_initialize(client, &initialize_result);
        self.lsp = Some(connected);
        self.lsp_bridge_ready = true;
        self.lsp_status = crate::providers::LspStatus::Ready;
        self.lsp_reconnects_used = 0;

        // Open the active document and wire the tinymist-backed providers
        // into the editor (completion, hover, go-to-definition, semantic
        // tokens when advertised).
        let ix = self.active;
        let text = self.editor_text(cx);
        self.lsp_sync_document_uri(ix, &text, cx);
        cx.notify();

        // The server may have died while this attempt was completing (the
        // exit is recorded by `on_lsp_event`); run the reconnect path so
        // the dead connection is not left reported as ready.
        if std::mem::take(&mut self.lsp_saw_exit) {
            self.schedule_lsp_reconnect(cx);
        }
    }

    /// Tear the language server down and schedule the next attempt, or
    /// report unavailable once the reconnect budget is spent.
    ///
    /// The generation bump invalidates every attempt still in flight: a
    /// late `initialize` result or exit from the torn-down connection must
    /// not arm a second reconnect timer next to this one.
    fn schedule_lsp_reconnect(&mut self, cx: &mut Context<Self>) {
        self.teardown_lsp(cx);
        self.lsp_generation += 1;
        let Some(delay) = next_reconnect_delay(self.lsp_reconnects_used) else {
            self.lsp_status = crate::providers::LspStatus::Unavailable {
                reason: "tinymist 未能启动，已停止重试",
            };
            cx.notify();
            return;
        };
        self.lsp_reconnects_used += 1;
        self.lsp_status = crate::providers::LspStatus::Connecting {
            attempt: self.lsp_reconnects_used + 1,
        };
        let generation = self.lsp_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, move |this, cx| {
                // A start attempt since this timer was armed supersedes it.
                if this.lsp_generation == generation {
                    this.begin_lsp_startup(cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Drop the connected server and everything it wired, leaving the
    /// editors on their local providers.
    fn teardown_lsp(&mut self, cx: &mut Context<Self>) {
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
                        severity: d.severity.unwrap_or(lsp_types::DiagnosticSeverity::WARNING),
                        message: d.message.clone(),
                        range: d.range,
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
            tw_lsp::LspEvent::Exited(reason) => {
                log::info!("tw-app: tinymist exited: {reason:?}");
                if self.lsp_bridge_ready {
                    self.schedule_lsp_reconnect(cx);
                } else {
                    // The exit raced with a start attempt still in flight;
                    // its result applies through `finish_lsp_startup`, which
                    // takes this flag and runs the reconnect path instead of
                    // reporting a dead server as ready.
                    self.lsp_saw_exit = true;
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The reconnect waits double per attempt (1 s, 2 s, 4 s) and stop at
    /// the budget, which is what turns a permanently missing server into a
    /// finite number of tries.
    #[test]
    fn reconnect_backoff_doubles_and_stops_at_the_budget() {
        assert_eq!(next_reconnect_delay(0), Some(Duration::from_secs(1)));
        assert_eq!(next_reconnect_delay(1), Some(Duration::from_secs(2)));
        assert_eq!(next_reconnect_delay(2), Some(Duration::from_secs(4)));
        assert_eq!(next_reconnect_delay(3), None, "budget spent");
        assert_eq!(next_reconnect_delay(9), None);
    }
}
