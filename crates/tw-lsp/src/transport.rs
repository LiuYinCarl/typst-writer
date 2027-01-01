//! Byte-level transports between the client and the server process.

use std::io::{self, Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard};

/// The server is a console program, and a graphical host has no console for
/// it to inherit: started with the default flags on Windows, every start (and
/// every reconnect) opens a console window of its own on the desktop. This
/// flag gives the process a console without a window; the piped stdio the
/// protocol runs over is unaffected.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

/// Byte stream abstraction so the client core can run against a real process
/// or an in-memory mock. Implementations must be internally synchronized:
/// the reader, writer, and handle threads share one transport.
pub(crate) trait Transport: Send + Sync + 'static {
    /// Write framed bytes to the server. Blocks until fully written.
    fn send(&self, bytes: &[u8]) -> io::Result<()>;

    /// Read the next available chunk of raw bytes. Blocks until data arrives;
    /// an empty vec signals end of stream (server gone).
    fn read(&self) -> io::Result<Vec<u8>>;

    /// Close the client-to-server direction (EOF on the server's stdin).
    fn close_send(&self);

    /// Best-effort description of why the server exited; consulted once after
    /// [`Transport::read`] reports end of stream.
    fn exit_reason(&self) -> Option<String> {
        None
    }
}

/// Transport backed by a spawned child process over stdio.
pub(crate) struct StdioTransport {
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
        let stdin = child.stdin.take().expect("stdin was configured as piped");
        let stdout = child.stdout.take().expect("stdout was configured as piped");
        Ok(Self {
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(stdout),
            child: Mutex::new(Some(child)),
            exit_status: Mutex::new(None),
        })
    }
}

impl Transport for StdioTransport {
    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        let mut guard = lock(&self.stdin);
        match guard.as_mut() {
            Some(stdin) => stdin.write_all(bytes),
            None => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "server stdin is closed",
            )),
        }
    }

    fn read(&self) -> io::Result<Vec<u8>> {
        let mut buf = [0u8; 16 * 1024];
        let read = lock(&self.stdout).read(&mut buf)?;
        if read > 0 {
            return Ok(buf[..read].to_vec());
        }
        // End of stream: reap the child so it does not linger as a zombie.
        let mut guard = lock(&self.child);
        if let Some(mut child) = guard.take() {
            let reason = match child.wait() {
                Ok(status) => describe_exit_status(status),
                Err(error) => Some(format!("failed to wait on server process: {error}")),
            };
            *lock(&self.exit_status) = reason;
        }
        Ok(Vec::new())
    }

    fn close_send(&self) {
        // Dropping ChildStdin closes the pipe, so the server observes EOF.
        *lock(&self.stdin) = None;
    }

    fn exit_reason(&self) -> Option<String> {
        lock(&self.exit_status).clone()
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
    use crate::client::LspStderr;

    /// Spawn a helper program, or return `None` when it is unavailable so the
    /// test degrades to a no-op on minimal systems instead of failing.
    fn spawn_or_skip(program: &str, args: &[String]) -> Option<StdioTransport> {
        match StdioTransport::spawn(program, args, Stdio::null()) {
            Ok(transport) => Some(transport),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => panic!("unexpected spawn failure: {error}"),
        }
    }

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
    fn send_after_close_send_reports_a_broken_pipe() {
        let Some(transport) = spawn_or_skip("cat", &[]) else {
            return;
        };
        transport.close_send();
        let error = transport
            .send(b"x")
            .expect_err("writes to a closed stdin must fail");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn read_echoes_bytes_then_reports_a_clean_exit_once() {
        let Some(transport) = spawn_or_skip("cat", &[]) else {
            return;
        };
        // No exit information is available before the stream ended.
        assert_eq!(transport.exit_reason(), None);

        transport.send(b"ping").expect("write to the live server");
        let mut received = Vec::new();
        while !received.starts_with(b"ping") {
            let chunk = transport.read().expect("read while the server is alive");
            assert!(!chunk.is_empty(), "server stream ended before the echo");
            received.extend_from_slice(&chunk);
        }
        assert_eq!(received, b"ping");

        // Closing the write half ends cat's stdin; the next read reports end
        // of stream and reaps the child.
        transport.close_send();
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
        let Some(transport) = spawn_or_skip("sh", &["-c".to_owned(), "kill -TERM $$".to_owned()])
        else {
            return;
        };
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
    /// File-mode stderr: the server's own log channel lands in the file,
    /// keeping the host terminal clean — the behavior graphical hosts use.
    #[test]
    fn file_stderr_captures_the_server_log_channel() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log_path = dir.path().join("logs").join("lsp-stderr.log");
        let stderr = LspStderr::File(log_path.clone()).to_stdio();
        let Ok(transport) = StdioTransport::spawn(
            "sh",
            &[
                "-c".to_owned(),
                "echo tw-lsp-noise >&2; exec cat".to_owned(),
            ],
            stderr,
        ) else {
            return;
        };
        transport.send(b"ping").expect("write to the live server");
        transport.close_send();
        while !transport.read().expect("read until eof").is_empty() {}

        let captured = std::fs::read_to_string(&log_path).expect("stderr file written");
        assert!(
            captured.contains("tw-lsp-noise"),
            "the server's stderr must land in the log file: {captured:?}"
        );

        // The nested logs directory is created on demand.
    }
}
