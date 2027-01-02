//! Byte-level transports between the client and the server process.
//!
//! The writer half is deliberately separate from [`Transport`]: the client
//! writer thread takes exclusive ownership of the server's stdin, so closing
//! the connection never competes with a blocking `write_all` for a mutex.
//! Teardown is bounded: [`Transport::terminate`] closes stdin, gives the
//! child a grace period to exit, and then kills and reaps it.

use std::io::{self, Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The server is a console program, and a graphical host has no console for
/// it to inherit: started with the default flags on Windows, every start (and
/// every reconnect) opens a console window of its own on the desktop. This
/// flag gives the process a console without a window; the piped stdio the
/// protocol runs over is unaffected.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// While the reader observes end of stream, poll briefly for the child's exit
/// status so normal exits report their code. A server that closes stdout but
/// keeps running must not block the reader forever.
const EOF_EXIT_POLL: Duration = Duration::from_millis(200);
/// Upper bound for waiting on a killed child to be reaped.
const REAP_POLL: Duration = Duration::from_secs(2);
/// Poll interval for `try_wait`.
const POLL_INTERVAL: Duration = Duration::from_millis(5);
/// Grace period used when a transport is simply dropped.
const DROP_GRACE: Duration = Duration::from_millis(250);

/// The spawn-ready command for a server process: `program` with `args`,
/// stdin/stdout piped, and the server's stderr — the channel LSP servers use
/// for their own logs — going wherever `stderr` points, keeping the host
/// process's terminal clean.
fn server_command(program: &str, args: &[String], stderr: Stdio) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// Lock a mutex, recovering from poisoning: a panicked sibling thread must not
/// wedge the whole client.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Exclusive client-to-server writer. Dropping it closes the direction so the
/// server observes EOF. The client writer thread is its only owner.
pub(crate) trait SendWriter: Send {
    /// Write all of `bytes`, blocking until the peer consumes them or the
    /// connection breaks. A broken connection must return a real I/O error
    /// (typically `BrokenPipe`) so the client can fail its pending requests.
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
}

/// Byte stream abstraction so the client core can run against a real process
/// or an in-memory mock. The reader and handle threads share one transport;
/// the write direction is owned by a single [`SendWriter`].
pub(crate) trait Transport: Send + Sync + 'static {
    /// Take the exclusive writer half. Fails if the direction is already
    /// closed or another writer owns it.
    fn open_writer(&self) -> io::Result<Box<dyn SendWriter>>;

    /// Read the next available chunk of raw bytes. Blocks until data arrives;
    /// an empty vec signals end of stream (server gone).
    fn read(&self) -> io::Result<Vec<u8>>;

    /// Best-effort bounded teardown: close the send direction, wait up to
    /// `grace` for the peer to exit, then forcibly kill and reap it. Must not
    /// block indefinitely, and must be safe to call more than once.
    fn terminate(&self, grace: Duration);

    /// Best-effort description of why the server exited; consulted once after
    /// [`Transport::read`] reports end of stream.
    fn exit_reason(&self) -> Option<String> {
        None
    }
}

/// Transport backed by a spawned child process over stdio.
pub(crate) struct StdioTransport {
    /// The server's stdin until [`Transport::open_writer`] hands it to the
    /// client writer thread. After that the writer thread owns it exclusively.
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<ChildStdout>,
    child: Mutex<Option<Child>>,
    exit_status: Mutex<Option<String>>,
}

impl StdioTransport {
    /// Spawn `program` with `args`, piping stdin/stdout. See
    /// [`server_command`] for the stdio wiring and the Windows console
    /// handling.
    pub(crate) fn spawn(program: &str, args: &[String], stderr: Stdio) -> io::Result<Self> {
        let mut child = server_command(program, args, stderr).spawn()?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(
                "server process has no piped stdin after spawn",
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(
                "server process has no piped stdout after spawn",
            ));
        };
        Ok(Self {
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(stdout),
            child: Mutex::new(Some(child)),
            exit_status: Mutex::new(None),
        })
    }

    /// Poll `try_wait` until the child exits or `timeout` expires. Returns
    /// true once the child has been reaped (or was already gone).
    fn poll_exit(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let exited = {
                let mut guard = lock(&self.child);
                match guard.as_mut() {
                    None => true,
                    Some(child) => match child.try_wait() {
                        Ok(Some(status)) => {
                            *lock(&self.exit_status) = describe_exit_status(status);
                            *guard = None;
                            true
                        }
                        Ok(None) => false,
                        Err(error) => {
                            *lock(&self.exit_status) =
                                Some(format!("failed to wait on server process: {error}"));
                            true
                        }
                    },
                }
            };
            if exited {
                return true;
            }
            if timeout.is_zero() {
                return false;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            std::thread::sleep(POLL_INTERVAL.min(deadline - now));
        }
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        self.terminate(DROP_GRACE);
    }
}

impl Transport for StdioTransport {
    fn open_writer(&self) -> io::Result<Box<dyn SendWriter>> {
        let stdin = lock(&self.stdin).take().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "server stdin is closed or already owned",
            )
        })?;
        Ok(Box::new(StdioWriter { stdin: Some(stdin) }))
    }

    fn read(&self) -> io::Result<Vec<u8>> {
        let mut buf = [0u8; 16 * 1024];
        let read = lock(&self.stdout).read(&mut buf)?;
        if read > 0 {
            return Ok(buf[..read].to_vec());
        }
        // End of stream: reap the child if it has already exited, but do not
        // wait indefinitely for a server that closed stdout and stayed alive.
        self.poll_exit(EOF_EXIT_POLL);
        Ok(Vec::new())
    }

    fn terminate(&self, grace: Duration) {
        // If no writer took stdin, closing it here still lets a well-behaved
        // child observe EOF. Otherwise the client drops the writer half.
        let stdin = lock(&self.stdin).take();
        drop(stdin);
        if self.poll_exit(grace) {
            return;
        }
        {
            let mut guard = lock(&self.child);
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
        if self.poll_exit(REAP_POLL) {
            return;
        }
        // The child did not die within the reap bound. Try one last kill, but
        // never fall back to an unbounded blocking wait: teardown must stay
        // bounded even for a process the OS refuses to terminate.
        let mut guard = lock(&self.child);
        if let Some(child) = guard.as_mut() {
            let _ = child.kill();
        }
        lock(&self.exit_status)
            .get_or_insert_with(|| "server process did not exit after kill".to_owned());
    }

    fn exit_reason(&self) -> Option<String> {
        lock(&self.exit_status).clone()
    }
}

/// Writer half owning the server's stdin until it is dropped.
struct StdioWriter {
    stdin: Option<ChildStdin>,
}

impl SendWriter for StdioWriter {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self.stdin.as_mut() {
            Some(stdin) => stdin.write_all(bytes),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "server stdin is closed",
            )),
        }
    }
}

fn describe_exit_status(status: std::process::ExitStatus) -> Option<String> {
    if let Some(code) = status.code() {
        return Some(format!("server exited with code {code}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Some(format!("server terminated by signal {signal}"));
        }
    }
    Some("server process terminated".to_owned())
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;
    #[cfg(unix)]
    use crate::client::LspStderr;

    #[test]
    fn lock_recovers_the_inner_value_from_a_poisoned_mutex() {
        let mutex = Mutex::new(vec![1u8, 2, 3]);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = lock(&mutex);
            panic!("poison the mutex while holding the guard");
        }));
        assert_eq!(
            *lock(&mutex),
            vec![1, 2, 3],
            "the panicked sibling's data must survive the poisoning"
        );
    }

    #[test]
    fn spawn_reports_io_error_for_a_missing_program() {
        let Err(error) =
            StdioTransport::spawn("/nonexistent/tw-lsp-missing-program", &[], Stdio::null())
        else {
            panic!("missing programs cannot spawn");
        };
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn open_writer_reports_a_broken_pipe_after_the_direction_closed() {
        let transport = StdioTransport::spawn("rustc", &["--version".to_owned()], Stdio::null())
            .or_else(|_| StdioTransport::spawn("cargo", &["--version".to_owned()], Stdio::null()))
            .expect("at least one cargo toolchain command is available");
        let writer = transport.open_writer().expect("first writer");
        drop(writer);
        let error = transport
            .open_writer()
            .err()
            .expect("a second writer must be refused");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[cfg(unix)]
    #[test]
    fn read_echoes_bytes_then_reports_a_clean_exit_once() {
        let transport = StdioTransport::spawn("cat", &[], Stdio::null()).expect("cat is available");
        let mut writer = transport.open_writer().expect("writer half");
        // No exit information is available before the stream ended.
        assert_eq!(transport.exit_reason(), None);

        writer.write_all(b"ping").expect("write to the live server");
        let mut received = Vec::new();
        while !received.starts_with(b"ping") {
            let chunk = transport.read().expect("read while the server is alive");
            assert!(!chunk.is_empty(), "server stream ended before the echo");
            received.extend_from_slice(&chunk);
        }
        assert_eq!(received, b"ping");

        // Dropping the writer ends cat's stdin; the next read reports end of
        // stream and reaps the child.
        drop(writer);
        assert_eq!(transport.read().expect("final read").len(), 0);
        assert_eq!(
            transport.exit_reason().as_deref(),
            Some("server exited with code 0")
        );
        // Reads after the end of stream stay at EOF without re-waiting on the
        // already reaped child, and the recorded reason is preserved.
        assert_eq!(transport.read().expect("post-eof read").len(), 0);
        assert_eq!(
            transport.exit_reason().as_deref(),
            Some("server exited with code 0")
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_reports_signal_termination() {
        let transport = StdioTransport::spawn(
            "sh",
            &["-c".to_owned(), "kill -TERM $$".to_owned()],
            Stdio::null(),
        )
        .expect("sh is available");
        loop {
            let chunk = transport.read().expect("read until the stream ends");
            if chunk.is_empty() {
                break;
            }
        }
        let reason = transport
            .exit_reason()
            .expect("a signal death always has a reason");
        assert!(
            reason.contains("terminated by signal 15"),
            "SIGTERM must be reported as such, got: {reason}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn describe_exit_status_covers_code_signal_and_other_terminations() {
        use std::os::unix::process::ExitStatusExt;

        let exited = std::process::ExitStatus::from_raw(0);
        assert_eq!(
            describe_exit_status(exited).as_deref(),
            Some("server exited with code 0")
        );
        // Raw wait status 3: terminated by signal 3.
        let signaled = std::process::ExitStatus::from_raw(3);
        assert_eq!(
            describe_exit_status(signaled).as_deref(),
            Some("server terminated by signal 3")
        );
        // A stopped status carries neither an exit code nor a signal; the
        // generic description keeps the client informed instead of returning
        // nothing.
        let stopped = std::process::ExitStatus::from_raw(0x7f);
        assert_eq!(
            describe_exit_status(stopped).as_deref(),
            Some("server process terminated")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_child_exit_is_reported() {
        let transport = StdioTransport::spawn(
            "cmd",
            &["/C".to_owned(), "exit 0".to_owned()],
            Stdio::null(),
        )
        .expect("cmd is available on Windows");
        loop {
            let chunk = transport.read().expect("read until the stream ends");
            if chunk.is_empty() {
                break;
            }
        }
        assert_eq!(
            transport.exit_reason().as_deref(),
            Some("server exited with code 0")
        );
    }

    /// File-mode stderr: the server's own log channel lands in the file,
    /// keeping the host terminal clean — the behavior graphical hosts use.
    #[cfg(unix)]
    #[test]
    fn file_stderr_captures_the_server_log_channel() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log_path = dir.path().join("logs").join("lsp-stderr.log");
        let stderr = LspStderr::File(log_path.clone()).to_stdio();
        let transport = StdioTransport::spawn(
            "sh",
            &[
                "-c".to_owned(),
                "echo tw-lsp-noise >&2; exec cat".to_owned(),
            ],
            stderr,
        )
        .expect("sh is available");
        let mut writer = transport.open_writer().expect("writer half");
        writer.write_all(b"ping").expect("write to the live server");
        drop(writer);
        while !transport.read().expect("read until eof").is_empty() {}

        let captured = std::fs::read_to_string(&log_path).expect("stderr file written");
        assert!(
            captured.contains("tw-lsp-noise"),
            "the server's stderr must land in the log file: {captured:?}"
        );

        // The nested logs directory is created on demand.
    }
}
