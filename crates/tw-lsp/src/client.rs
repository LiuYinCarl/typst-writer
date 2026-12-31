//! Client core: process spawn, reader/writer threads, request correlation and
//! automatic answers for server-to-client requests.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::LspError;
use crate::framing::{FrameDecoder, frame_message};
use crate::transport::{StdioTransport, Transport, lock};
use crate::types::{SemanticToken, file_uri_from_path, semantic_tokens_from_result};

/// How to launch the tinymist server process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCommand {
    /// Executable name or path, e.g. `tinymist` or `/opt/homebrew/bin/tinymist`.
    pub program: String,
    /// Command line arguments; the standard invocation is `["lsp"]`.
    pub args: Vec<String>,
}

impl Default for ServerCommand {
    fn default() -> Self {
        Self {
            program: "tinymist".to_owned(),
            args: vec!["lsp".to_owned()],
        }
    }
}

impl ServerCommand {
    /// Command for the current installation: the tinymist binary bundled next
    /// to the running executable when one exists, otherwise the bare program
    /// name resolved through PATH. Release packages embed the server next to
    /// the host binary (inside the macOS `.app` bundle's `Contents/MacOS`, or
    /// the same directory on Linux and Windows), so bundled hosts never touch
    /// the machine's own installation; the PATH fallback only fires in
    /// development builds, which bundle nothing.
    pub fn from_environment() -> Self {
        match bundled_server_path() {
            Some(path) => Self {
                program: path.display().to_string(),
                args: vec!["lsp".to_owned()],
            },
            None => Self::default(),
        }
    }
}

/// File name of the tinymist binary bundled next to the host executable.
pub fn bundled_server_binary_name() -> &'static str {
    if cfg!(windows) {
        "tinymist.exe"
    } else {
        "tinymist"
    }
}

/// Path of the tinymist binary shipped alongside the running executable, if
/// any; see [`ServerCommand::from_environment`] for how hosts consume it.
pub fn bundled_server_path() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_owned();
    bundled_server_path_in(&dir)
}

/// [`bundled_server_path`] restricted to an explicit directory; split out so
/// the lookup is testable without depending on where the test binary runs.
fn bundled_server_path_in(dir: &Path) -> Option<PathBuf> {
    let candidate = dir.join(bundled_server_binary_name());
    candidate.is_file().then_some(candidate)
}

/// Configuration for [`spawn`].
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Server process to launch; defaults to `tinymist lsp`.
    pub server_command: ServerCommand,
    /// Passed verbatim as `initializationOptions` in the initialize request.
    pub initialization_options: Option<Value>,
    /// Object the client answers `workspace/configuration` from. Sections are
    /// resolved as dotted paths into this value (e.g. `{"a": {"b": 1}}` for
    /// section `"a.b"`); missing paths answer `null`.
    pub configuration: Option<Value>,
    /// Where the server's own logs (its stderr) go. The default inherits the
    /// host's stderr so standalone users keep server output on their
    /// terminal; graphical hosts pass a file to keep theirs clean.
    pub stderr: LspStderr,
    /// Per-request timeout; defaults to 5 seconds.
    pub request_timeout: Duration,
}

/// Destination for the server process's stderr (its log channel).
#[derive(Debug, Clone, Default)]
pub enum LspStderr {
    /// Inherit the host's stderr.
    #[default]
    Inherit,
    /// Discard the server's stderr.
    Null,
    /// Write the server's stderr to a file, replacing the file's content
    /// each time the server starts: one launch per file, so the log
    /// describes the current session. The parent directory is created if
    /// needed, and an unwritable path degrades to [`LspStderr::Null`].
    File(PathBuf),
}

impl LspStderr {
    /// Materialize the destination as spawn-ready stdio.
    pub(crate) fn to_stdio(&self) -> Stdio {
        match self {
            LspStderr::Inherit => Stdio::inherit(),
            LspStderr::Null => Stdio::null(),
            LspStderr::File(path) => {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(path)
                    .map(Stdio::from)
                    .unwrap_or(Stdio::null())
            }
        }
    }
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            server_command: ServerCommand::default(),
            initialization_options: None,
            configuration: None,
            stderr: LspStderr::default(),
            request_timeout: Duration::from_secs(5),
        }
    }
}

/// Asynchronous pushes from the server, delivered on the channel returned by
/// [`spawn`].
#[derive(Debug, Clone)]
pub enum LspEvent {
    /// Server-pushed diagnostics for one document.
    PublishDiagnostics {
        /// Document URI.
        uri: String,
        /// Document version the diagnostics apply to, if the server tracks it.
        version: Option<i32>,
        /// Diagnostics as typed by lsp-types.
        diagnostics: Vec<lsp_types::Diagnostic>,
    },
    /// Any server message other than diagnostics: unrecognized notifications
    /// (`window/logMessage`, `$/progress`, ...) and, for visibility, server
    /// requests the client answered automatically.
    ServerMessage {
        /// JSON-RPC method name.
        method: String,
        /// Raw params.
        params: Value,
    },
    /// The server connection ended. The string, when present, describes the
    /// exit (status code, signal, transport error).
    Exited(Option<String>),
}

/// Handle to a running language server client. Cheap to clone. Calls split
/// in two: notifications (`did_open`, `did_change`, ...) only queue bytes
/// and return at once, while every request method (`completion`, `hover`,
/// ...) blocks its calling thread until the server replies or the request
/// timeout passes -- which is why the app issues requests from background
/// tasks.
pub struct ClientHandle {
    inner: Arc<Inner>,
}

impl Clone for ClientHandle {
    fn clone(&self) -> Self {
        self.inner.active_handles.fetch_add(1, Ordering::AcqRel);
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl std::fmt::Debug for ClientHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientHandle").finish_non_exhaustive()
    }
}

struct Inner {
    transport: Arc<dyn Transport>,
    writer: Mutex<Option<Sender<WriterCommand>>>,
    pending: Mutex<HashMap<i64, Sender<Result<Value, LspError>>>>,
    next_id: AtomicI64,
    active_handles: AtomicUsize,
    closed: AtomicBool,
    shutdown_lock: Mutex<()>,
    reader_done: Mutex<bool>,
    reader_done_cv: Condvar,
    request_timeout: Duration,
    initialization_options: Option<Value>,
    configuration: Option<Value>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        *self
            .writer
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.transport.close_send();
    }
}

impl Drop for ClientHandle {
    fn drop(&mut self) {
        // When the last handle goes away without an explicit shutdown, close
        // the server's stdin so a well-behaved server exits instead of leaking.
        // The reader thread also owns an `Arc<Inner>`, so handle ownership must
        // be tracked separately from the `Arc` strong count.
        if self.inner.active_handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.inner.closed.store(true, Ordering::SeqCst);
            *lock(&self.inner.writer) = None;
            self.inner.transport.close_send();
        }
    }
}

/// Commands accepted by the writer thread.
enum WriterCommand {
    /// Write one framed message.
    Frame(Vec<u8>),
    /// Acknowledge once every frame queued before this command was written.
    Flush(Sender<()>),
}

/// Launch the configured server process and start the client threads.
///
/// On success, returns a handle for driving the client plus the channel on
/// which server pushes ([`LspEvent`]) arrive. The receiver disconnects after
/// The version every `didOpen` starts from; the app seeds its edit
/// counters with the same value so editor versions and server versions
/// never drift apart.
pub const INITIAL_DOCUMENT_VERSION: i32 = 1;

/// the `Exited` event.
pub fn spawn(config: ClientConfig) -> Result<(ClientHandle, Receiver<LspEvent>), LspError> {
    let command = &config.server_command;
    let stderr = config.stderr.to_stdio();
    let transport = StdioTransport::spawn(&command.program, &command.args, stderr)?;
    Ok(start(config, Arc::new(transport)))
}

/// Start the client threads over an arbitrary transport (test entry point).
pub(crate) fn start(
    config: ClientConfig,
    transport: Arc<dyn Transport>,
) -> (ClientHandle, Receiver<LspEvent>) {
    let (writer_tx, writer_rx) = unbounded::<WriterCommand>();
    let (events_tx, events_rx) = unbounded::<LspEvent>();

    let writer_transport = transport.clone();
    thread::Builder::new()
        .name("tw-lsp-writer".to_owned())
        .spawn(move || {
            while let Ok(command) = writer_rx.recv() {
                match command {
                    WriterCommand::Frame(bytes) => {
                        if let Err(error) = writer_transport.send(&bytes) {
                            log::warn!("tw-lsp: failed to write to language server: {error}");
                        }
                    }
                    WriterCommand::Flush(ack) => {
                        let _ = ack.send(());
                    }
                }
            }
        })
        .expect("failed to spawn tw-lsp writer thread");

    let inner = Arc::new(Inner {
        transport,
        writer: Mutex::new(Some(writer_tx)),
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicI64::new(1),
        active_handles: AtomicUsize::new(1),
        closed: AtomicBool::new(false),
        shutdown_lock: Mutex::new(()),
        reader_done: Mutex::new(false),
        reader_done_cv: Condvar::new(),
        request_timeout: config.request_timeout,
        initialization_options: config.initialization_options,
        configuration: config.configuration,
    });

    let reader_inner = inner.clone();
    let reader_transport = inner.transport.clone();
    thread::Builder::new()
        .name("tw-lsp-reader".to_owned())
        .spawn(move || reader_loop(reader_transport, reader_inner, events_tx))
        .expect("failed to spawn tw-lsp reader thread");

    (ClientHandle { inner }, events_rx)
}

/// Read loop: decode frames, dispatch messages, and tear down on end of stream
/// or protocol failure.
fn reader_loop(transport: Arc<dyn Transport>, inner: Arc<Inner>, events: Sender<LspEvent>) {
    let mut decoder = FrameDecoder::new();
    let reason;
    loop {
        match transport.read() {
            Ok(chunk) if !chunk.is_empty() => match decoder.push(&chunk) {
                Ok(messages) => {
                    for message in messages {
                        dispatch_message(&inner, &events, message);
                    }
                }
                Err(error) => {
                    reason = Some(error.to_string());
                    break;
                }
            },
            Ok(_) => {
                reason = transport.exit_reason();
                break;
            }
            Err(error) => {
                reason = Some(format!("transport error: {error}"));
                break;
            }
        }
    }
    inner.closed.store(true, Ordering::SeqCst);
    fail_all_pending(&inner);
    let _ = events.send(LspEvent::Exited(reason));
    *lock(&inner.reader_done) = true;
    inner.reader_done_cv.notify_all();
}

/// Route one decoded JSON-RPC message.
fn dispatch_message(inner: &Inner, events: &Sender<LspEvent>, message: Value) {
    if message.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics") {
        match publish_diagnostics_params(&message) {
            Some(event) => {
                let _ = events.send(event);
                return;
            }
            None => {
                log::warn!("tw-lsp: malformed publishDiagnostics params; forwarding raw message")
            }
        }
    }
    let id = message.get("id").filter(|value| !value.is_null()).cloned();
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match (id, method) {
        (Some(id), Some(method)) => {
            // Server-to-client request: answer it automatically and still let
            // the application observe it.
            handle_server_request(inner, &id, &method, params.clone());
            let _ = events.send(LspEvent::ServerMessage { method, params });
        }
        (Some(id), None) => handle_response(inner, id, &message),
        (None, Some(method)) => {
            let _ = events.send(LspEvent::ServerMessage { method, params });
        }
        (None, None) => log::warn!("tw-lsp: ignoring message without method or id"),
    }
}

/// Parse `textDocument/publishDiagnostics` params into a typed event.
fn publish_diagnostics_params(message: &Value) -> Option<LspEvent> {
    #[derive(Deserialize)]
    struct Params {
        uri: String,
        #[serde(default)]
        version: Option<i32>,
        #[serde(default)]
        diagnostics: Vec<lsp_types::Diagnostic>,
    }
    let params =
        serde_json::from_value::<Params>(message.get("params").cloned().unwrap_or(Value::Null))
            .ok()?;
    Some(LspEvent::PublishDiagnostics {
        uri: params.uri,
        version: params.version,
        diagnostics: params.diagnostics,
    })
}

/// Match a server reply to its pending request and deliver the result.
fn handle_response(inner: &Inner, id: Value, message: &Value) {
    let Some(id) = id.as_i64() else {
        log::warn!("tw-lsp: dropping reply with non-numeric id: {id}");
        return;
    };
    let reply = lock(&inner.pending).remove(&id);
    let Some(reply) = reply else {
        log::warn!("tw-lsp: dropping reply for unknown request id {id}");
        return;
    };
    let result = match message.get("error") {
        Some(error) => Err(LspError::Server {
            code: error.get("code").and_then(Value::as_i64).unwrap_or(-32603),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }),
        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
    };
    let _ = reply.send(result);
}

/// Automatically answer server-to-client requests so the server never blocks.
fn handle_server_request(inner: &Inner, id: &Value, method: &str, params: Value) {
    let result = match method {
        "workspace/configuration" => {
            let items = params
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            Value::Array(
                items
                    .iter()
                    .map(|item| {
                        resolve_configuration(
                            &inner.configuration,
                            item.get("section").and_then(Value::as_str),
                        )
                    })
                    .collect(),
            )
        }
        "client/registerCapability"
        | "client/unregisterCapability"
        | "window/workDoneProgress/create"
        // The editor refetches semantic tokens on every text change, so a
        // server-driven refresh needs no action beyond acknowledging it.
        | "workspace/semanticTokens/refresh" => Value::Null,
        _ => {
            let response = json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("method not found: {method}") }
            });
            send_to_writer(inner, frame_message(&response));
            return;
        }
    };
    let response = json!({ "jsonrpc": "2.0", "id": id, "result": result });
    send_to_writer(inner, frame_message(&response));
}

/// Resolve a dotted configuration section against the configured map.
fn resolve_configuration(configuration: &Option<Value>, section: Option<&str>) -> Value {
    let Some(root) = configuration else {
        return Value::Null;
    };
    let Some(section) = section else {
        return root.clone();
    };
    let mut current = root;
    for key in section.split('.') {
        match current.get(key) {
            Some(next) => current = next,
            None => return Value::Null,
        }
    }
    current.clone()
}

/// Fail every in-flight request with [`LspError::ConnectionClosed`].
fn fail_all_pending(inner: &Inner) {
    let mut pending = lock(&inner.pending);
    for (_, reply) in pending.drain() {
        let _ = reply.send(Err(LspError::ConnectionClosed));
    }
}

/// Wait until the reader loop has finished, without consuming a one-shot signal.
fn wait_reader_done(inner: &Inner, timeout: Duration) {
    let done = lock(&inner.reader_done);
    if *done {
        return;
    }
    let _ = inner
        .reader_done_cv
        .wait_timeout_while(done, timeout, |finished| !*finished);
}

/// Queue framed bytes on the writer thread.
fn send_to_writer(inner: &Inner, bytes: Vec<u8>) {
    if inner.closed.load(Ordering::SeqCst) {
        return;
    }
    let writer = lock(&inner.writer).clone();
    if let Some(writer) = writer {
        let _ = writer.send(WriterCommand::Frame(bytes));
    }
}

/// Block until the writer thread has written every frame queued so far.
fn flush_writer(inner: &Inner) {
    let (ack, ack_rx) = bounded::<()>(1);
    let writer = lock(&inner.writer).clone();
    if let Some(writer) = writer
        && writer.send(WriterCommand::Flush(ack)).is_ok()
    {
        let _ = ack_rx.recv_timeout(inner.request_timeout.saturating_mul(2));
    }
}

impl ClientHandle {
    /// Run the initialize handshake and return the raw server capabilities.
    ///
    /// Sends the `initialize` request (with `processId`, `rootUri` derived
    /// from `root_path`, client capabilities and the configured
    /// `initializationOptions`), waits for the result, then emits the
    /// `initialized` notification.
    pub fn initialize(&self, root_path: Option<&str>) -> Result<Value, LspError> {
        let params = json!({
            "processId": std::process::id(),
            "rootUri": root_path.map(file_uri_from_path),
            "capabilities": client_capabilities(),
            "initializationOptions": self.inner.initialization_options.clone().unwrap_or(Value::Null),
        });
        let result = self.request("initialize", params)?;
        self.notify("initialized", json!({}));
        Ok(result)
    }

    /// Open a document in the server (full text, language `typst`).
    pub fn did_open(&self, uri: &str, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "typst",
                    "version": INITIAL_DOCUMENT_VERSION,
                    "text": text
                }
            }),
        );
    }

    /// Push a full-text replacement for a document (single change, no range).
    pub fn did_change(&self, uri: &str, version: i32, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [ { "text": text } ]
            }),
        );
    }

    /// Close a document in the server.
    pub fn did_close(&self, uri: &str) {
        self.notify(
            "textDocument/didClose",
            json!({ "textDocument": { "uri": uri } }),
        );
    }

    /// Request completions at a UTF-16 position. A JSON `null` result
    /// means "no completion items" (valid LSP output) and comes back as
    /// `Ok(None)`; a shape that does not parse is a protocol error.
    pub fn completion(
        &self,
        uri: &str,
        line: u32,
        character: u32,
    ) -> Result<Option<lsp_types::CompletionResponse>, LspError> {
        let value = self.position_request("textDocument/completion", uri, line, character)?;
        if value.is_null() {
            return Ok(None);
        }
        serde_json::from_value(value)
            .map(Some)
            .map_err(|error| LspError::Protocol(format!("invalid completion result: {error}")))
    }

    /// Request hover information at a UTF-16 position. A `null` result and
    /// a shape that does not parse both come back as `Ok(None)`, the
    /// caller's cue to show nothing.
    pub fn hover(
        &self,
        uri: &str,
        line: u32,
        character: u32,
    ) -> Result<Option<lsp_types::Hover>, LspError> {
        let value = self.position_request("textDocument/hover", uri, line, character)?;
        if value.is_null() {
            return Ok(None);
        }
        Ok(serde_json::from_value(value).ok())
    }

    /// Request go-to-definition at a UTF-16 position. The LSP result may be
    /// a single `Location`, a single `LocationLink`, arrays of either, or
    /// `null`; every acceptable shape normalizes into `LocationLink`s, and
    /// an unrecognized shape yields an empty vector rather than an error.
    pub fn definition(
        &self,
        uri: &str,
        line: u32,
        character: u32,
    ) -> Result<Vec<lsp_types::LocationLink>, LspError> {
        let value = self.position_request("textDocument/definition", uri, line, character)?;
        if value.is_null() {
            return Ok(Vec::new());
        }
        if let Ok(link) = serde_json::from_value::<lsp_types::LocationLink>(value.clone()) {
            return Ok(vec![link]);
        }
        if let Ok(loc) = serde_json::from_value::<lsp_types::Location>(value.clone()) {
            return Ok(vec![location_to_link(loc)]);
        }
        if let Ok(links) = serde_json::from_value::<Vec<lsp_types::LocationLink>>(value.clone()) {
            return Ok(links);
        }
        if let Ok(locs) = serde_json::from_value::<Vec<lsp_types::Location>>(value) {
            return Ok(locs.into_iter().map(location_to_link).collect());
        }
        Ok(Vec::new())
    }

    /// Request formatted edits for a document.
    pub fn formatting(
        &self,
        uri: &str,
        tab_size: u32,
        insert_spaces: bool,
    ) -> Result<Option<Vec<lsp_types::TextEdit>>, LspError> {
        let result = self.request(
            "textDocument/formatting",
            json!({
                "textDocument": { "uri": uri },
                "options": { "tabSize": tab_size, "insertSpaces": insert_spaces }
            }),
        )?;
        if result.is_null() {
            return Ok(None);
        }
        serde_json::from_value(result)
            .map(Some)
            .map_err(|error| LspError::Protocol(format!("invalid text edits from server: {error}")))
    }

    /// Request the full semantic token set for a document, decoded into
    /// absolute positions (see [`SemanticToken`]).
    ///
    /// The result is `Ok(None)` whenever there is nothing to apply, so
    /// callers can fall back to the built-in highlighting on one path:
    /// a `null` server result, a delta-shaped result that cannot be
    /// reconstructed, or the server rejecting the method as unknown
    /// (`MethodNotFound`, the way a server without semantic token support
    /// answers). Connection failures and timeouts stay errors.
    pub fn semantic_tokens_full(&self, uri: &str) -> Result<Option<Vec<SemanticToken>>, LspError> {
        let result = self.request(
            "textDocument/semanticTokens/full",
            json!({ "textDocument": { "uri": uri } }),
        );
        match result {
            Ok(result) => Ok(semantic_tokens_from_result(&result)),
            Err(LspError::Server {
                code: METHOD_NOT_FOUND,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Shut the server down: `shutdown` request, `exit` notification, wait
    /// for the writer to flush, close the client-to-server pipe, then wait
    /// for the reader thread to finish. Safe to call more than once.
    pub fn shutdown_exit(&self) {
        let _shutdown = lock(&self.inner.shutdown_lock);
        if lock(&self.inner.writer).is_none() {
            return;
        }
        let _ = self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        flush_writer(&self.inner);
        self.inner.transport.close_send();
        *lock(&self.inner.writer) = None;
        wait_reader_done(&self.inner, self.inner.request_timeout.saturating_mul(2));
    }

    /// Send a request at a `textDocument` position.
    fn position_request(
        &self,
        method: &str,
        uri: &str,
        line: u32,
        character: u32,
    ) -> Result<Value, LspError> {
        self.request(
            method,
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": line, "character": character }
            }),
        )
    }

    /// Send a JSON-RPC request and wait for its reply (or the timeout).
    fn request(&self, method: &str, params: Value) -> Result<Value, LspError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(LspError::ConnectionClosed);
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (reply, reply_rx) = bounded::<Result<Value, LspError>>(1);
        lock(&self.inner.pending).insert(id, reply);
        // The reader may have observed EOF between the initial closed check
        // and inserting into the pending map. Recheck so the request fails
        // immediately instead of waiting for its full timeout.
        if self.inner.closed.load(Ordering::SeqCst) {
            lock(&self.inner.pending).remove(&id);
            return Err(LspError::ConnectionClosed);
        }
        let mut message = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        if let Err(error) = self.send_bytes(frame_message(&message)) {
            lock(&self.inner.pending).remove(&id);
            return Err(error);
        }
        match reply_rx.recv_timeout(self.inner.request_timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                lock(&self.inner.pending).remove(&id);
                if self.inner.closed.load(Ordering::SeqCst) {
                    Err(LspError::ConnectionClosed)
                } else {
                    Err(LspError::Timeout)
                }
            }
            Err(RecvTimeoutError::Disconnected) => Err(LspError::ConnectionClosed),
        }
    }

    /// Send a JSON-RPC notification. Failures are swallowed: notifications are
    /// fire-and-forget and the server may already be gone.
    fn notify(&self, method: &str, params: Value) {
        let mut message = json!({ "jsonrpc": "2.0", "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        let _ = self.send_bytes(frame_message(&message));
    }

    /// Queue bytes on the writer thread; fails only when the client is shut down.
    fn send_bytes(&self, bytes: Vec<u8>) -> Result<(), LspError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(LspError::ConnectionClosed);
        }
        let writer = lock(&self.inner.writer).clone();
        match writer {
            Some(writer) => writer
                .send(WriterCommand::Frame(bytes))
                .map_err(|_| LspError::ConnectionClosed),
            None => Err(LspError::ConnectionClosed),
        }
    }
}

/// JSON-RPC error code for an unknown method; a server without semantic
/// token support answers `textDocument/semanticTokens/full` with it.
const METHOD_NOT_FOUND: i64 = -32601;

/// The standard LSP semantic token types, declared so servers advertise
/// their semanticTokensProvider (tinymist rejects the handshake when the
/// declaration is missing). The server's own legend governs the meaning of
/// token type indexes; see [`crate::types::semantic_tokens_legend`].
const SEMANTIC_TOKEN_TYPES: [&str; 23] = [
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "event",
    "function",
    "method",
    "macro",
    "label",
    "comment",
    "string",
    "keyword",
    "number",
    "regexp",
    "operator",
    "decorator",
];

/// Client capabilities matching what tw-lsp actually implements.
fn client_capabilities() -> Value {
    json!({
        "workspace": { "configuration": true },
        "textDocument": {
            "synchronization": { "didSave": false },
            "publishDiagnostics": { "versionSupport": true },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
            "completion": {
                "completionItem": {
                    // tinymist answers every request in snippet format
                    // regardless of this flag (verified 2026-12-21); the
                    // app bridge expands snippets before insertion, so the
                    // advertised capability is honest.
                    "snippetSupport": true,
                    "documentationFormat": ["markdown", "plaintext"]
                }
            },
            "formatting": { "dynamicRegistration": true },
            "semanticTokens": {
                "tokenTypes": SEMANTIC_TOKEN_TYPES,
                "tokenModifiers": ["declaration", "documentation", "readonly", "static"],
                "formats": ["relative"],
                "requests": { "range": false, "full": true },
                "multilineTokenSupport": false,
                "overlappingTokenSupport": false
            }
        }
    })
}

/// Map a JSON `null` result to `None`.
/// Normalize an LSP `Location` into a `LocationLink` with no origin range.
fn location_to_link(loc: lsp_types::Location) -> lsp_types::LocationLink {
    lsp_types::LocationLink {
        origin_selection_range: None,
        target_uri: loc.uri,
        target_range: loc.range,
        target_selection_range: loc.range,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::mock::MockTransport;
    use lsp_types::{Position, Range};

    const EVENT_TIMEOUT: Duration = Duration::from_secs(2);

    fn start_mock(config: ClientConfig) -> (ClientHandle, Receiver<LspEvent>, Arc<MockTransport>) {
        let mock = Arc::new(MockTransport::new());
        let (handle, events) = start(config, mock.clone());
        (handle, events, mock)
    }

    /// Collect client output until at least `count` complete messages arrived.
    fn wait_for_sent(mock: &Arc<MockTransport>, count: usize) -> Vec<Value> {
        let mut raw: Vec<u8> = Vec::new();
        let deadline = Instant::now() + EVENT_TIMEOUT;
        loop {
            raw.extend_from_slice(&mock.take_sent());
            let mut decoder = FrameDecoder::new();
            if let Ok(messages) = decoder.push(&raw)
                && messages.len() >= count
            {
                return messages;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} client messages"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_event(events: &Receiver<LspEvent>, predicate: impl Fn(&LspEvent) -> bool) -> LspEvent {
        let deadline = Instant::now() + EVENT_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(remaining) {
                Ok(event) if predicate(&event) => return event,
                Ok(_) => continue,
                Err(_) => panic!("timed out waiting for the expected event"),
            }
        }
    }

    fn reply(mock: &Arc<MockTransport>, id: Value, result: Value) {
        mock.server_push(&frame_message(
            &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        ));
    }

    #[test]
    fn initialize_handshake_sends_expected_params() {
        let config = ClientConfig {
            initialization_options: Some(json!({ "font": "Songti" })),
            configuration: Some(json!({ "tinymist": { "fontSize": 14 } })),
            ..ClientConfig::default()
        };
        let (handle, events, mock) = start_mock(config);
        let handle_for_init = handle.clone();
        let initialize = thread::spawn(move || handle_for_init.initialize(Some("/tmp/proj space")));

        let messages = wait_for_sent(&mock, 1);
        let request = &messages[0];
        assert_eq!(request["jsonrpc"], "2.0");
        assert_eq!(request["id"], 1);
        assert_eq!(request["method"], "initialize");
        assert_eq!(request["params"]["rootUri"], "file:///tmp/proj%20space");
        assert_eq!(request["params"]["processId"], json!(std::process::id()));
        assert!(request["params"]["capabilities"].is_object());
        assert_eq!(
            request["params"]["initializationOptions"],
            json!({ "font": "Songti" })
        );

        let capabilities = json!({ "capabilities": { "textDocumentSync": 2 } });
        reply(&mock, json!(1), capabilities.clone());
        let returned = initialize
            .join()
            .unwrap()
            .expect("initialize should succeed");
        assert_eq!(returned, capabilities);

        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "initialized");
        assert!(
            events.try_recv().is_err(),
            "the handshake must not emit events"
        );
    }

    #[test]
    fn document_synchronization_messages_have_expected_shape() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());

        handle.did_open("file:///w/doc.typ", "= Title\n");
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/didOpen");
        let document = &messages[0]["params"]["textDocument"];
        assert_eq!(document["uri"], "file:///w/doc.typ");
        assert_eq!(document["languageId"], "typst");
        assert_eq!(document["version"], 1);
        assert_eq!(document["text"], "= Title\n");

        handle.did_change("file:///w/doc.typ", 5, "= Title v2\n");
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/didChange");
        assert_eq!(messages[0]["params"]["textDocument"]["version"], 5);
        let changes = messages[0]["params"]["contentChanges"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["text"], "= Title v2\n");
        assert!(
            changes[0].get("range").is_none(),
            "full-text replacement has no range"
        );

        handle.did_close("file:///w/doc.typ");
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/didClose");
        assert_eq!(
            messages[0]["params"]["textDocument"]["uri"],
            "file:///w/doc.typ"
        );
    }

    #[test]
    fn publish_diagnostics_reaches_the_event_channel_typed() {
        let (_handle, events, mock) = start_mock(ClientConfig::default());
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": "file:///w/doc.typ",
                "version": 7,
                "diagnostics": [ {
                    "range": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 9 } },
                    "severity": 1,
                    "code": "unterminated-str",
                    "message": "unterminated string",
                    "source": "tinymist",
                    "tags": [1]
                } ]
            }
        })));
        let event = wait_event(&events, |event| {
            matches!(event, LspEvent::PublishDiagnostics { .. })
        });
        let LspEvent::PublishDiagnostics {
            uri,
            version,
            diagnostics,
        } = event
        else {
            unreachable!("predicate guarantees the variant");
        };
        assert_eq!(uri, "file:///w/doc.typ");
        assert_eq!(version, Some(7));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].range,
            Range {
                start: Position {
                    line: 0,
                    character: 4
                },
                end: Position {
                    line: 0,
                    character: 9
                },
            }
        );
        assert_eq!(
            diagnostics[0].severity,
            Some(lsp_types::DiagnosticSeverity::ERROR)
        );
        assert_eq!(
            diagnostics[0].code,
            Some(lsp_types::NumberOrString::String(
                "unterminated-str".to_owned()
            ))
        );
        assert_eq!(diagnostics[0].message, "unterminated string");
        assert_eq!(diagnostics[0].source.as_deref(), Some("tinymist"));
    }

    #[test]
    fn unrecognized_notifications_are_forwarded_verbatim() {
        let (_handle, events, mock) = start_mock(ClientConfig::default());
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0",
            "method": "window/logMessage",
            "params": { "type": 3, "message": "hello" }
        })));
        let event = wait_event(&events, |event| {
            matches!(event, LspEvent::ServerMessage { .. })
        });
        let LspEvent::ServerMessage { method, params } = event else {
            unreachable!("predicate guarantees the variant");
        };
        assert_eq!(method, "window/logMessage");
        assert_eq!(params["message"], "hello");
    }

    #[test]
    fn malformed_publish_diagnostics_falls_back_to_server_message() {
        let (_handle, events, mock) = start_mock(ClientConfig::default());
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": 42
        })));
        let event = wait_event(&events, |event| {
            matches!(event, LspEvent::ServerMessage { .. })
        });
        let LspEvent::ServerMessage { method, .. } = event else {
            unreachable!("predicate guarantees the variant");
        };
        assert_eq!(method, "textDocument/publishDiagnostics");
    }

    #[test]
    fn workspace_configuration_is_answered_from_the_config_map() {
        let config = ClientConfig {
            configuration: Some(json!({ "tinymist": { "fontSize": 14 }, "a": { "b": 42 } })),
            ..ClientConfig::default()
        };
        let (handle, events, mock) = start_mock(config);
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0",
            "id": "cfg-1",
            "method": "workspace/configuration",
            "params": { "items": [ { "section": "tinymist" }, { "section": "a.b" }, {} ] }
        })));
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["id"], "cfg-1");
        assert_eq!(
            messages[0]["result"],
            json!([ { "fontSize": 14 }, 42, { "tinymist": { "fontSize": 14 }, "a": { "b": 42 } } ])
        );
        // Answered requests are also surfaced to the application.
        let event = wait_event(
            &events,
            |event| matches!(event, LspEvent::ServerMessage { method, .. } if method == "workspace/configuration"),
        );
        assert!(matches!(event, LspEvent::ServerMessage { .. }));
        let _ = handle;
    }

    #[test]
    fn workspace_configuration_without_a_map_answers_null() {
        let (_handle, _events, mock) = start_mock(ClientConfig::default());
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "workspace/configuration",
            "params": { "items": [ { "section": "tinymist" }, {} ] }
        })));
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["id"], 3);
        assert_eq!(messages[0]["result"], json!([Value::Null, Value::Null]));
    }

    #[test]
    fn register_capability_progress_create_and_unknown_requests_are_auto_answered() {
        let (_handle, _events, mock) = start_mock(ClientConfig::default());
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0", "id": 9, "method": "client/registerCapability",
            "params": { "registrations": [] }
        })));
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0", "id": "tok", "method": "window/workDoneProgress/create",
            "params": { "token": "compile" }
        })));
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0", "id": 5, "method": "tw/unknown", "params": {}
        })));
        let messages = wait_for_sent(&mock, 3);
        let find = |id: &Value| {
            messages
                .iter()
                .find(|message| message.get("id") == Some(id))
                .expect("response for the request must exist")
        };
        assert_eq!(find(&json!(9))["result"], Value::Null);
        assert_eq!(find(&json!("tok"))["result"], Value::Null);
        assert_eq!(find(&json!(5))["error"]["code"], -32601);
    }

    #[test]
    fn position_requests_round_trip() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());

        let handle_for_completion = handle.clone();
        let completion =
            thread::spawn(move || handle_for_completion.completion("file:///w/doc.typ", 3, 7));
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/completion");
        assert_eq!(
            messages[0]["params"]["textDocument"]["uri"],
            "file:///w/doc.typ"
        );
        assert_eq!(
            messages[0]["params"]["position"],
            json!({ "line": 3, "character": 7 })
        );
        reply(
            &mock,
            messages[0]["id"].clone(),
            json!({ "isIncomplete": false, "items": [ { "label": "heading" } ] }),
        );
        let result = completion
            .join()
            .unwrap()
            .unwrap()
            .expect("completion result");
        let items = match &result {
            lsp_types::CompletionResponse::Array(items) => items,
            lsp_types::CompletionResponse::List(list) => &list.items,
        };
        assert_eq!(items[0].label, "heading");

        let handle_for_hover = handle.clone();
        let hover = thread::spawn(move || handle_for_hover.hover("file:///w/doc.typ", 0, 0));
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/hover");
        reply(&mock, messages[0]["id"].clone(), Value::Null);
        assert_eq!(hover.join().unwrap().unwrap(), None);

        let handle_for_definition = handle.clone();
        let definition =
            thread::spawn(move || handle_for_definition.definition("file:///w/doc.typ", 1, 2));
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/definition");
        reply(
            &mock,
            messages[0]["id"].clone(),
            json!([ { "uri": "file:///w/other.typ", "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 4 } } } ]),
        );
        let result = definition.join().unwrap().unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn formatting_returns_typed_text_edits() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());

        let handle_for_format = handle.clone();
        let format =
            thread::spawn(move || handle_for_format.formatting("file:///w/doc.typ", 2, true));
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/formatting");
        assert_eq!(
            messages[0]["params"]["textDocument"]["uri"],
            "file:///w/doc.typ"
        );
        assert_eq!(
            messages[0]["params"]["options"],
            json!({ "tabSize": 2, "insertSpaces": true })
        );
        reply(
            &mock,
            messages[0]["id"].clone(),
            json!([
                { "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 5 } }, "newText": "first" },
                { "range": { "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 8 } }, "newText": "second\nline" }
            ]),
        );
        let edits = format.join().unwrap().unwrap().expect("edits");
        assert_eq!(edits.len(), 2);
        assert_eq!(
            edits[0],
            lsp_types::TextEdit {
                range: Range {
                    start: Position {
                        line: 0,
                        character: 0
                    },
                    end: Position {
                        line: 0,
                        character: 5
                    },
                },
                new_text: "first".to_owned(),
            }
        );
        assert_eq!(edits[1].new_text, "second\nline");

        let handle_for_null = handle.clone();
        let null_format =
            thread::spawn(move || handle_for_null.formatting("file:///w/doc.typ", 4, false));
        let messages = wait_for_sent(&mock, 1);
        reply(&mock, messages[0]["id"].clone(), Value::Null);
        assert_eq!(null_format.join().unwrap().unwrap(), None);

        let handle_for_bad = handle.clone();
        let bad_format =
            thread::spawn(move || handle_for_bad.formatting("file:///w/doc.typ", 2, true));
        let messages = wait_for_sent(&mock, 1);
        reply(&mock, messages[0]["id"].clone(), json!(["not-an-edit"]));
        let error = bad_format.join().unwrap().unwrap_err();
        assert!(matches!(error, LspError::Protocol(_)));
    }

    #[test]
    fn semantic_tokens_full_round_trips_and_decodes() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());

        let handle_for_tokens = handle.clone();
        let tokens =
            thread::spawn(move || handle_for_tokens.semantic_tokens_full("file:///w/doc.typ"));
        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "textDocument/semanticTokens/full");
        assert_eq!(
            messages[0]["params"]["textDocument"]["uri"],
            "file:///w/doc.typ"
        );
        reply(
            &mock,
            messages[0]["id"].clone(),
            // The last quintuple element is the modifier bitmask; the second
            // token carries strong+emph (0b11) and must pass through as-is.
            json!({ "resultId": "1", "data": [0, 0, 1, 16, 0, 1, 0, 3, 2, 3] }),
        );
        let tokens = tokens.join().unwrap().unwrap().expect("tokens");
        assert_eq!(
            tokens,
            vec![
                SemanticToken {
                    line: 0,
                    start_char: 0,
                    length: 1,
                    token_type: 16,
                    token_modifiers: 0
                },
                SemanticToken {
                    line: 1,
                    start_char: 0,
                    length: 3,
                    token_type: 2,
                    token_modifiers: 3
                },
            ]
        );
    }

    #[test]
    fn semantic_tokens_full_null_result_is_none() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());
        let handle_for_tokens = handle.clone();
        let tokens =
            thread::spawn(move || handle_for_tokens.semantic_tokens_full("file:///w/doc.typ"));
        let messages = wait_for_sent(&mock, 1);
        reply(&mock, messages[0]["id"].clone(), Value::Null);
        assert_eq!(tokens.join().unwrap().unwrap(), None);
    }

    #[test]
    fn semantic_tokens_full_method_not_found_is_none() {
        // A server without semantic token support answers MethodNotFound;
        // that is a capability gap, not a failure to surface.
        let (handle, _events, mock) = start_mock(ClientConfig::default());
        let handle_for_tokens = handle.clone();
        let tokens =
            thread::spawn(move || handle_for_tokens.semantic_tokens_full("file:///w/doc.typ"));
        let messages = wait_for_sent(&mock, 1);
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0",
            "id": messages[0]["id"],
            "error": { "code": -32601, "message": "method not found" }
        })));
        assert_eq!(tokens.join().unwrap().unwrap(), None);
    }

    #[test]
    fn semantic_tokens_full_other_server_errors_stay_errors() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());
        let handle_for_tokens = handle.clone();
        let tokens =
            thread::spawn(move || handle_for_tokens.semantic_tokens_full("file:///w/doc.typ"));
        let messages = wait_for_sent(&mock, 1);
        mock.server_push(&frame_message(&json!({
            "jsonrpc": "2.0",
            "id": messages[0]["id"],
            "error": { "code": -32603, "message": "internal error" }
        })));
        let error = tokens.join().unwrap().unwrap_err();
        assert!(matches!(error, LspError::Server { code: -32603, .. }));
    }

    #[test]
    fn initialize_declares_semantic_token_capability() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());
        let handle_for_init = handle.clone();
        let initialize = thread::spawn(move || handle_for_init.initialize(None));
        let messages = wait_for_sent(&mock, 1);
        let semantic_tokens =
            &messages[0]["params"]["capabilities"]["textDocument"]["semanticTokens"];
        assert!(
            semantic_tokens["tokenTypes"]
                .as_array()
                .is_some_and(|types| !types.is_empty()),
            "tinymist rejects an initialize without declared token types"
        );
        assert_eq!(semantic_tokens["requests"]["full"], json!(true));
        assert_eq!(semantic_tokens["formats"], json!(["relative"]));
        reply(
            &mock,
            messages[0]["id"].clone(),
            json!({ "capabilities": {} }),
        );
        initialize.join().unwrap().unwrap();
    }

    #[test]
    fn requests_time_out_when_the_server_does_not_reply() {
        let config = ClientConfig {
            request_timeout: Duration::from_millis(60),
            ..ClientConfig::default()
        };
        let (handle, _events, mock) = start_mock(config);
        let error = handle.hover("file:///w/doc.typ", 0, 0).unwrap_err();
        assert!(matches!(error, LspError::Timeout));
        // The timed-out request was deregistered; later requests still work.
        let error = handle.completion("file:///w/doc.typ", 0, 0).unwrap_err();
        assert!(matches!(error, LspError::Timeout));
        assert_eq!(wait_for_sent(&mock, 2).len(), 2);
    }

    #[test]
    fn server_exit_fails_pending_requests_and_emits_exited() {
        let (handle, events, mock) = start_mock(ClientConfig::default());
        let handle_for_hover = handle.clone();
        let hover = thread::spawn(move || handle_for_hover.hover("file:///w/doc.typ", 0, 0));
        wait_for_sent(&mock, 1);
        mock.server_eof();
        let error = hover.join().unwrap().unwrap_err();
        assert!(matches!(error, LspError::ConnectionClosed));
        let event = wait_event(&events, |event| matches!(event, LspEvent::Exited(_)));
        let LspEvent::Exited(reason) = event else {
            unreachable!("predicate guarantees the variant");
        };
        assert_eq!(reason, None);
        // Requests after the connection closed fail immediately.
        assert!(matches!(
            handle.hover("file:///w/doc.typ", 0, 0),
            Err(LspError::ConnectionClosed)
        ));
    }

    #[test]
    fn dropping_last_handle_closes_transport_while_clones_keep_it_open() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());
        let clone = handle.clone();

        drop(handle);
        assert!(
            !mock.send_closed(),
            "dropping one clone must leave the server connection open"
        );

        drop(clone);
        assert!(
            mock.send_closed(),
            "dropping the last handle must close the server's stdin"
        );
        mock.server_eof();
    }

    #[test]
    fn concurrent_requests_are_matched_by_id() {
        let (handle, _events, mock) = start_mock(ClientConfig::default());
        let handle_for_completion = handle.clone();
        let completion =
            thread::spawn(move || handle_for_completion.completion("file:///w/doc.typ", 1, 1));
        let handle_for_hover = handle.clone();
        let hover = thread::spawn(move || handle_for_hover.hover("file:///w/doc.typ", 2, 2));

        let messages = wait_for_sent(&mock, 2);
        // Either thread may win the race to send first; identify by method.
        let find = |method: &str| {
            messages
                .iter()
                .find(|message| message["method"] == method)
                .expect("both requests must be sent")["id"]
                .clone()
        };
        let completion_id = find("textDocument/completion");
        let hover_id = find("textDocument/hover");

        // Answer in the opposite order of the ids; each caller must get its own result.
        reply(&mock, hover_id, json!({ "contents": "hover-result" }));
        reply(
            &mock,
            completion_id,
            json!({ "isIncomplete": false, "items": [] }),
        );
        let completion = completion
            .join()
            .unwrap()
            .unwrap()
            .expect("completion result");
        let hover = hover.join().unwrap().unwrap().expect("hover result");
        let items = match &completion {
            lsp_types::CompletionResponse::Array(items) => items,
            lsp_types::CompletionResponse::List(list) => &list.items,
        };
        assert!(items.is_empty());
        assert_eq!(
            hover.contents,
            lsp_types::HoverContents::Scalar(lsp_types::MarkedString::String(
                "hover-result".to_owned()
            ))
        );
    }

    #[test]
    fn shutdown_exit_sends_shutdown_then_exit_and_closes_the_send_half() {
        let config = ClientConfig {
            request_timeout: Duration::from_millis(200),
            ..ClientConfig::default()
        };
        let (handle, events, mock) = start_mock(config);
        let handle_for_shutdown = handle.clone();
        let shutdown = thread::spawn(move || handle_for_shutdown.shutdown_exit());

        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "shutdown");
        assert!(messages[0].get("params").is_none());
        reply(&mock, messages[0]["id"].clone(), Value::Null);

        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "exit");
        assert!(
            messages[0].get("id").is_none(),
            "exit must be a notification"
        );

        mock.server_eof();
        shutdown.join().unwrap();
        assert!(
            mock.send_closed(),
            "shutdown must close the send half before returning"
        );

        let event = wait_event(&events, |event| matches!(event, LspEvent::Exited(_)));
        assert!(matches!(event, LspEvent::Exited(None)));

        // Repeating shutdown must return immediately, not wait on a signal
        // that the first call already consumed.
        let repeated = Instant::now();
        handle.shutdown_exit();
        assert!(
            repeated.elapsed() < Duration::from_millis(300),
            "repeated shutdown blocked for {:?}",
            repeated.elapsed()
        );
    }

    /// A server that ignores `exit` and keeps its side of the connection
    /// open: `shutdown_exit` gives up waiting for the reader and returns
    /// while the reader thread is still running. The `closed` flag is not
    /// set then, so the writer the shutdown dropped is the only thing left
    /// between a later frame and the wire. The mock records no bytes after
    /// the send half closes, which is why the refusal is asserted on the
    /// calling thread rather than on "nothing arrived".
    #[test]
    fn shutdown_exit_stops_sending_while_the_server_stays_up() {
        let config = ClientConfig {
            request_timeout: Duration::from_millis(200),
            ..ClientConfig::default()
        };
        let (handle, events, mock) = start_mock(config);
        let handle_for_shutdown = handle.clone();
        let shutdown = thread::spawn(move || handle_for_shutdown.shutdown_exit());

        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "shutdown");
        reply(&mock, messages[0]["id"].clone(), Value::Null);

        let messages = wait_for_sent(&mock, 1);
        assert_eq!(messages[0]["method"], "exit");

        // No `server_eof()`: the fake server keeps the connection open, so
        // `shutdown_exit` returns only once its wait for the reader runs out.
        shutdown.join().unwrap();
        assert!(
            mock.send_closed(),
            "shutdown must close the send half before returning"
        );
        assert!(
            !handle.inner.closed.load(Ordering::SeqCst),
            "the reader must still be running for this test to mean anything"
        );

        // A notification is fire-and-forget: it must neither panic nor hang.
        handle.did_open("file:///w/doc.typ", "text after shutdown");
        assert!(
            matches!(
                handle.hover("file:///w/doc.typ", 0, 0),
                Err(LspError::ConnectionClosed)
            ),
            "a frame after shutdown must be refused on the calling thread"
        );

        // Let the reader finish so the client threads wind down.
        mock.server_eof();
        wait_event(&events, |event| matches!(event, LspEvent::Exited(_)));
    }

    #[test]
    fn spawn_reports_io_errors_for_missing_programs() {
        let config = ClientConfig {
            server_command: ServerCommand {
                program: "/nonexistent/tw-lsp-missing-server".to_owned(),
                args: vec![],
            },
            ..ClientConfig::default()
        };
        let error = spawn(config).unwrap_err();
        assert!(matches!(error, LspError::Io(_)));
    }

    /// Uses `cat` as a stand-in server: it echoes every framed message back,
    /// exercising the real stdio transport end to end without tinymist.
    #[test]
    fn stdio_transport_round_trip_through_cat() {
        let config = ClientConfig {
            server_command: ServerCommand {
                program: "cat".to_owned(),
                args: vec![],
            },
            ..ClientConfig::default()
        };
        let Ok((handle, events)) = spawn(config) else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("skipping: cat is not available");
            }
            return;
        };
        // The echoed initialize request is treated as a server request; the
        // client answers MethodNotFound, and that reply comes back as the
        // error for our request.
        let error = handle.initialize(None).unwrap_err();
        assert!(matches!(error, LspError::Server { code: -32601, .. }));

        handle.did_open("file:///w/doc.typ", "= Doc\n");
        let event = wait_event(
            &events,
            |event| matches!(event, LspEvent::ServerMessage { method, .. } if method == "textDocument/didOpen"),
        );
        let LspEvent::ServerMessage { method, params } = event else {
            unreachable!("predicate guarantees the variant");
        };
        assert_eq!(method, "textDocument/didOpen");
        assert_eq!(params["textDocument"]["uri"], "file:///w/doc.typ");

        handle.shutdown_exit();
        let mut exited = None;
        while let Ok(event) = events.try_recv() {
            if let LspEvent::Exited(reason) = event {
                exited = Some(reason);
            }
        }
        let reason = exited.expect("Exited event after shutdown");
        assert!(
            reason
                .as_deref()
                .is_some_and(|text| text.contains("code 0")),
            "unexpected exit reason: {reason:?}"
        );
    }

    #[test]
    fn bundled_server_path_in_picks_regular_files_only() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(bundled_server_path_in(dir.path()), None);

        std::fs::write(dir.path().join(bundled_server_binary_name()), b"stub").unwrap();
        let found = bundled_server_path_in(dir.path()).unwrap();
        assert_eq!(found, dir.path().join(bundled_server_binary_name()));

        std::fs::remove_file(&found).unwrap();
        std::fs::create_dir(dir.path().join(bundled_server_binary_name())).unwrap();
        assert_eq!(bundled_server_path_in(dir.path()), None);
    }

    #[test]
    fn from_environment_falls_back_to_path_name_without_a_bundle() {
        // Test executables live in target/debug/deps and bundle nothing, so
        // the resolution must degrade to the bare PATH name.
        assert!(bundled_server_path().is_none());
        assert_eq!(ServerCommand::from_environment(), ServerCommand::default());
    }
}
