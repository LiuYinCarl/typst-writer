//! The in-instance agent server: a loopback TCP listener whose single
//! command channel is bridged onto the UI thread with the same
//! OS-thread -> unbounded channel -> cx.spawn pump pattern the engine and
//! LSP event pumps use.
//!
//! One connection = one command: the client sends a JSON line, the UI
//! thread executes it, the reply comes back as one JSON line and the
//! connection closes. `{port, token, pid}` is published atomically to the
//! endpoint file under `app_data_dir`, where the `TW_APP_DATA_DIR`
//! override isolates tests; the token is defense-in-depth for that
//! user-owned directory.

use std::io::{BufRead, BufReader, Read as _, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use gpui::{AsyncApp, Entity};
use serde_json::json;

use super::{AgentRequest, execute};
use crate::workspace::WorkspaceView;

/// One agent command in flight: the UI side resolves it into a direct
/// reply or a receiver the async command fulfills later.
type PendingCommand = (
    AgentRequest,
    futures::channel::oneshot::Sender<serde_json::Value>,
);

/// Endpoint file fields the client reads.
#[derive(serde::Serialize)]
struct Endpoint {
    port: u16,
    token: String,
    pid: u32,
}

/// Bind the loopback listener, publish the endpoint and wire the pump. The
/// listener thread lives until the process ends; the pump stops when the
/// window goes away and removes the endpoint file at that point, so a
/// client hitting a stale file can tell the instance is gone by connect
/// failure.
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
        if let Some((path, _port)) = endpoint {
            let _ = std::fs::remove_file(path);
        }
    })
    .detach();
}

/// The transport half of the server: command sender, command receiver,
/// and the endpoint file (path + port) the pump cleans up on shutdown.
pub(crate) type Transport = (
    Arc<futures::channel::mpsc::UnboundedSender<PendingCommand>>,
    futures::channel::mpsc::UnboundedReceiver<PendingCommand>,
    Option<(std::path::PathBuf, u16)>,
);

pub(crate) fn start_transport() -> Transport {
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
    let token = new_token(port);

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
        }
    } else {
        log::warn!("tw-app: 无数据目录，agent 端点文件未写");
    }

    let (tx, rx) = futures::channel::mpsc::unbounded::<PendingCommand>();
    let sender = Arc::new(tx);
    let thread_sender = Arc::clone(&sender);
    std::thread::Builder::new()
        .name("agent-listener".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                if let Err(error) = serve_connection(stream, Arc::clone(&thread_sender), &token) {
                    log::debug!("tw-app: agent 连接处理失败：{error}");
                }
            }
        })
        .expect("agent listener thread spawns");
    let file = endpoint.map(|(path, _)| (path, port));
    (sender, rx, file)
}

/// Handle one connection: read one request line, verify the token, hand
/// the command to the UI pump and write one reply line back.
fn serve_connection(
    stream: std::net::TcpStream,
    tx: Arc<futures::channel::mpsc::UnboundedSender<PendingCommand>>,
    token: &str,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(&stream).take(1024 * 1024);
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Err(std::io::Error::other("连接空请求"));
    }
    let request: AgentRequest = serde_json::from_str(&line)
        .map_err(|error| std::io::Error::other(format!("agent request 解析失败：{error}")))?;
    if request.token != token {
        return Err(std::io::Error::other("agent token 不匹配"));
    }

    let (reply_tx, reply_rx) = futures::channel::oneshot::channel();
    tx.unbounded_send((request, reply_tx))
        .map_err(|error| std::io::Error::other(format!("UI 泵不可用：{error}")))?;

    let reply = match futures::executor::block_on(reply_rx) {
        Ok(value) => value,
        Err(_) => json!({ "ok": false, "error": "UI 泵在命令完成前退出" }),
    };
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    writeln!(&stream, "{reply}")
}

/// The endpoint token. On unix it comes from the kernel; elsewhere a mix
/// of per-process entropy through the std hasher (the primary boundary is
/// the user-owned data directory, so this is defense-in-depth).
fn new_token(port: u16) -> String {
    #[cfg(unix)]
    {
        let mut bytes = [0u8; 32];
        if let Ok(mut file) = std::fs::File::open("/dev/urandom")
            && file.read_exact(&mut bytes).is_ok()
        {
            return bytes.iter().map(|b| format!("{b:02x}")).collect();
        }
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&std::process::id(), &mut hasher);
    std::hash::Hash::hash(&port, &mut hasher);
    std::hash::Hash::hash(
        &std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
        &mut hasher,
    );
    std::hash::Hash::hash(&std::ptr::from_ref(&port).addr(), &mut hasher);
    let digest = std::hash::Hasher::finish(&hasher);
    format!("{:016x}{:016x}", digest, port)
}

/// Test entry for the transport: bind a listener, publish the endpoint
/// under the (test-isolated) app data dir, and start the accept thread.
/// The caller acts as the command consumer via the returned receiver.
#[doc(hidden)]
pub fn start_transport_for_testing() -> Transport {
    start_transport()
}
