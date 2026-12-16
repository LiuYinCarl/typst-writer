//! Byte-level transports between the client and the server process.

use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard};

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
    /// Spawn `program` with `args`, piping stdin/stdout and inheriting stderr.
    pub(crate) fn spawn(program: &str, args: &[String]) -> io::Result<Self> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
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
