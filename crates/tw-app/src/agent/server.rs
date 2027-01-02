//! The in-instance agent server: a loopback TCP listener whose single
//! command channel is bridged onto the UI thread with the same
//! OS-thread -> unbounded channel -> cx.spawn pump pattern the engine and
//! LSP event pumps use.
//!
//! One connection = one command: the client sends a JSON line, the UI
//! thread executes it, the reply comes back as one JSON line and the
//! connection closes. Each accepted connection gets its own thread, so a
//! slow command (an export, say) never blocks another CLI call; a bounded
//! connection count keeps a runaway client from spawning threads forever.
//! `{port, token, pid}` is published atomically to the endpoint file under
//! `app_data_dir`, where the `TW_APP_DATA_DIR` override isolates tests; the
//! token is defense-in-depth for that user-owned directory.

use std::io::{BufRead, BufReader, Read as _, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::StreamExt as _;
use gpui::{AsyncApp, Entity};
use serde_json::{Value, json};

use super::{AgentRequest, MAX_LINE_BYTES, SERVER_REPLY_TIMEOUT, execute};
use crate::workspace::WorkspaceView;

/// One agent command in flight: the UI side resolves it into a direct
/// reply or a receiver the async command fulfills later.
type PendingCommand = (AgentRequest, std::sync::mpsc::Sender<Value>);

/// Concurrent connections beyond this are refused with a clear JSON error
/// instead of growing the thread count without bound.
const MAX_CONNECTIONS: usize = 64;

/// Per-socket read/write timeout for the transport framing itself (not the
/// command execution wait, which is `SERVER_REPLY_TIMEOUT`).
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// Endpoint file fields the client reads.
#[derive(serde::Serialize)]
struct Endpoint {
    port: u16,
    token: String,
    pid: u32,
}

/// Bind the loopback listener, publish the endpoint and wire the pump. The
/// listener thread lives until the process ends; the pump stops when the
/// window goes away and removes the endpoint file at that point -- but only
/// while the file still belongs to this instance (token + pid), so a second
/// instance's endpoint is never deleted by the first one shutting down.
pub(crate) fn spawn<V: gpui::Render>(
    workspace: Entity<WorkspaceView>,
    window: gpui::WindowHandle<V>,
    cx: &mut AsyncApp,
) {
    let (_sender, mut rx, endpoint) = start_transport();
    cx.spawn(async move |cx| {
        while let Some((request, reply)) = rx.next().await {
            let outcome = window.update(cx, |_root, window, cx| {
                workspace.update(cx, |this, cx| {
                    execute(this, window, cx, &request.command, &request.args)
                })
            });
            match outcome {
                Ok(super::Outcome::Done(value)) => {
                    let _ = reply.send(value);
                }
                Ok(super::Outcome::Async(receiver)) => {
                    // The command finishes on its own schedule; forward its
                    // value to the client when it lands.
                    let forwarder = async move {
                        let value = match receiver.await {
                            Ok(value) => value,
                            Err(_) => json!({ "ok": false, "error": "异步命令在完成前退出" }),
                        };
                        let _ = reply.send(value);
                    };
                    let task = cx.spawn(async move |_| forwarder.await);
                    task.detach();
                }
                Err(error) => {
                    log::debug!("tw-app: agent 命令无法送达 UI：{error}");
                    let _ = reply.send(json!({ "ok": false, "error": "窗口已关闭" }));
                    break;
                }
            }
        }
        if let Some((path, _port, token)) = endpoint
            && !remove_endpoint_if_owned(&path, &token, std::process::id())
            && path.exists()
        {
            log::debug!("tw-app: agent 端点文件已属于另一实例，保留");
        }
    })
    .detach();
}

/// The transport half of the server: command sender, command receiver,
/// and the endpoint file (path, port, token) the pump cleans up on shutdown.
pub(crate) type Transport = (
    Arc<futures::channel::mpsc::UnboundedSender<PendingCommand>>,
    futures::channel::mpsc::UnboundedReceiver<PendingCommand>,
    Option<(std::path::PathBuf, u16, String)>,
);

pub(crate) fn start_transport() -> Transport {
    start_transport_with_reply_timeout(SERVER_REPLY_TIMEOUT)
}

fn start_transport_with_reply_timeout(reply_timeout: Duration) -> Transport {
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(error) => {
            log::warn!("tw-app: agent 端口绑定失败，agent CLI 不可用：{error}");
            return (
                Arc::new(futures::channel::mpsc::unbounded().0),
                futures::channel::mpsc::unbounded().1,
                None,
            );
        }
    };
    let port = listener
        .local_addr()
        .map(|addr| addr.port())
        .expect("bound listener has an address");
    let token = new_token();

    let endpoint = super::endpoint_path().map(|path| {
        (
            path.clone(),
            json!(Endpoint {
                port,
                token: token.clone(),
                pid: std::process::id(),
            }),
        )
    });
    if let Some((path, value)) = &endpoint {
        let bytes = serde_json::to_vec_pretty(value).expect("endpoint serializes");
        if let Err(error) = tw_text::atomic_write(path, &bytes) {
            log::warn!("tw-app: agent 端点文件写入失败：{error}");
        } else {
            restrict_endpoint_permissions(path);
        }
    } else {
        log::warn!("tw-app: 无数据目录，agent 端点文件未写");
    }

    let (tx, rx) = futures::channel::mpsc::unbounded::<PendingCommand>();
    let sender = Arc::new(tx);
    let thread_sender = Arc::clone(&sender);
    let thread_token = token.clone();
    std::thread::Builder::new()
        .name("agent-listener".to_owned())
        .spawn(move || {
            let active = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                    active.fetch_sub(1, Ordering::AcqRel);
                    let _ = send_line(
                        &stream,
                        &json!({
                            "ok": false,
                            "error": "实例正忙：agent 并发连接已达上限，请稍后重试",
                        }),
                    );
                    continue;
                }
                let tx = Arc::clone(&thread_sender);
                let token = thread_token.clone();
                let active_guard = Arc::clone(&active);
                let spawned = std::thread::Builder::new()
                    .name("agent-connection".to_owned())
                    .spawn(move || {
                        if let Err(error) = serve_connection(stream, tx, &token, reply_timeout) {
                            log::debug!("tw-app: agent 连接处理失败：{error}");
                        }
                        active_guard.fetch_sub(1, Ordering::AcqRel);
                    });
                if let Err(error) = spawned {
                    log::warn!("tw-app: agent 连接线程创建失败：{error}");
                    active.fetch_sub(1, Ordering::AcqRel);
                }
            }
        })
        .expect("agent listener thread spawns");
    let file = endpoint.map(|(path, _)| (path, port, token));
    (sender, rx, file)
}

/// Handle one connection: read one bounded request line, verify the token,
/// hand the command to the UI pump and write one reply line back. Every
/// failure after a line (or a frame-level failure) is answered with a JSON
/// error line instead of silently closing the socket.
fn serve_connection(
    stream: TcpStream,
    tx: Arc<futures::channel::mpsc::UnboundedSender<PendingCommand>>,
    token: &str,
    reply_timeout: Duration,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    let read = {
        let mut limited = (&mut reader).take((MAX_LINE_BYTES + 2) as u64);
        limited.read_line(&mut line)
    };
    let too_long = match &read {
        Ok(0) => false,
        Ok(_) => {
            let payload = line.trim_end_matches(['\r', '\n']);
            payload.len() > MAX_LINE_BYTES
        }
        Err(_) => false,
    };
    if let Err(error) = read {
        let _ = send_line(
            &stream,
            &json!({ "ok": false, "error": format!("读取请求失败或超时：{error}") }),
        );
        return Ok(());
    }
    if line.trim_end_matches(['\r', '\n']).is_empty() {
        let _ = send_line(
            &stream,
            &json!({ "ok": false, "error": "空请求（需要一行 JSON）" }),
        );
        return Ok(());
    }
    if too_long {
        // Drain (without buffering) the rest of the oversized line so the
        // client can finish its write before reading the error reply. The
        // drain is capped too: an endless line still gets cut off.
        drain_remaining_line(&mut reader, MAX_LINE_BYTES);
        let _ = send_line(
            &stream,
            &json!({
                "ok": false,
                "error": format!(
                    "请求超过单行 {MAX_LINE_BYTES} 字节上限；请拆分内容后再发送"
                ),
            }),
        );
        return Ok(());
    }
    let request: AgentRequest = match serde_json::from_str(&line) {
        Ok(request) => request,
        Err(error) => {
            let _ = send_line(
                &stream,
                &json!({ "ok": false, "error": format!("agent request 解析失败：{error}") }),
            );
            return Ok(());
        }
    };
    if request.token != token {
        let _ = send_line(
            &stream,
            &json!({ "ok": false, "error": "agent token 不匹配" }),
        );
        return Ok(());
    }

    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    if let Err(error) = tx.unbounded_send((request, reply_tx)) {
        let _ = send_line(
            &stream,
            &json!({ "ok": false, "error": format!("UI 泵不可用：{error}") }),
        );
        return Ok(());
    }

    let reply = match reply_rx.recv_timeout(reply_timeout) {
        Ok(value) => value,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => json!({
            "ok": false,
            "error": format!(
                "命令执行超时（等待 UI 线程超过 {} 秒）",
                reply_timeout.as_secs()
            ),
        }),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            json!({ "ok": false, "error": "UI 泵在命令完成前退出" })
        }
    };
    send_line(&stream, &reply)
}

fn drain_remaining_line(reader: &mut impl BufRead, cap: usize) {
    let mut drained = 0usize;
    loop {
        let buf = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(_) => return,
        };
        if buf.is_empty() {
            return;
        }
        if let Some(position) = buf.iter().position(|byte| *byte == b'\n') {
            reader.consume(position + 1);
            return;
        }
        let len = buf.len();
        reader.consume(len);
        drained += len;
        if drained > cap {
            return;
        }
    }
}

fn send_line(stream: &TcpStream, value: &Value) -> std::io::Result<()> {
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut writer = stream;
    writeln!(writer, "{value}")
}

/// The endpoint token. Unix and Windows both take 32 bytes from the OS
/// CSPRNG (`/dev/urandom` / `BCryptGenRandom`); only if that call fails do
/// we fall back to `RandomState` (its per-process keys are seeded by the OS
/// random source), mixing in pid and time so the fallback is not constant.
fn new_token() -> String {
    let mut bytes = [0u8; 32];
    if !fill_os_random(&mut bytes) {
        use std::hash::{BuildHasher as _, Hash as _, Hasher as _};
        let state = std::collections::hash_map::RandomState::new();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        for (index, chunk) in bytes.chunks_mut(8).enumerate() {
            let mut hasher = state.build_hasher();
            std::process::id().hash(&mut hasher);
            now.hash(&mut hasher);
            index.hash(&mut hasher);
            let digest = hasher.finish().to_le_bytes();
            chunk.copy_from_slice(&digest[..chunk.len()]);
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn fill_os_random(bytes: &mut [u8]) -> bool {
    #[cfg(unix)]
    {
        if let Ok(mut file) = std::fs::File::open("/dev/urandom")
            && file.read_exact(bytes).is_ok()
        {
            return true;
        }
    }
    #[cfg(windows)]
    {
        if windows_bcrypt_random(bytes) {
            return true;
        }
    }
    let _ = bytes;
    false
}

/// `BCryptGenRandom` from the Windows CNG library with the system-preferred
/// RNG. Declared directly so the CLI needs no extra crate just for entropy.
#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_bcrypt_random(bytes: &mut [u8]) -> bool {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut core::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let Ok(len) = u32::try_from(bytes.len()) else {
        return false;
    };
    // SAFETY: the buffer is valid for `len` writable bytes, the null
    // algorithm handle is allowed with the system-preferred RNG flag, and
    // the call only writes into the supplied buffer.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    status >= 0
}

/// Tighten the endpoint file to the current user on Unix. The directory is
/// already user-owned; this keeps the token out of other local accounts
/// that can read the data directory's parents.
fn restrict_endpoint_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
            log::warn!("tw-app: agent 端点文件权限收紧失败：{error}");
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Remove the endpoint file only when it still names this instance (token
/// and pid). A second instance starting replaces the file; the first
/// instance shutting down must leave the second's endpoint alone.
fn remove_endpoint_if_owned(path: &Path, token: &str, pid: u32) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    let owned = value.get("token").and_then(Value::as_str) == Some(token)
        && value.get("pid").and_then(Value::as_u64) == Some(u64::from(pid));
    if !owned {
        return false;
    }
    std::fs::remove_file(path).is_ok()
}

/// Test entry for the transport: bind a listener, publish the endpoint
/// under the (test-isolated) app data dir, and start the accept thread.
/// The caller acts as the command consumer via the returned receiver.
#[doc(hidden)]
pub fn start_transport_for_testing() -> Transport {
    start_transport()
}

/// Like [`start_transport_for_testing`] with a short server-side wait so the
/// timeout path can be tested without sleeping for minutes.
#[doc(hidden)]
pub fn start_transport_with_reply_timeout_for_testing(reply_timeout: Duration) -> Transport {
    start_transport_with_reply_timeout(reply_timeout)
}

/// Ownership-checked endpoint cleanup, for the multi-instance/restart tests.
#[doc(hidden)]
pub fn remove_endpoint_if_owned_for_testing(path: &Path, token: &str, pid: u32) -> bool {
    remove_endpoint_if_owned(path, token, pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_32_random_bytes_as_hex() {
        let first = new_token();
        let second = new_token();
        assert_eq!(first.len(), 64);
        assert!(first.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn endpoint_cleanup_requires_matching_token_and_pid() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("agent-endpoint.json");
        let value = json!({ "port": 1234, "token": "abc", "pid": 99 });
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(!remove_endpoint_if_owned(&path, "wrong", 99));
        assert!(!remove_endpoint_if_owned(&path, "abc", 100));
        assert!(path.exists());
        assert!(remove_endpoint_if_owned(&path, "abc", 99));
        assert!(!path.exists());
        assert!(!remove_endpoint_if_owned(&path, "abc", 99));
    }
}
