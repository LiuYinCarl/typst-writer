//! In-memory transport for the scripted fake-server tests.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::transport::{SendWriter, Transport, lock};

/// Memory duplex queue standing in for a server process.
///
/// The test thread queues byte chunks via [`MockTransport::server_push`]
/// (each chunk is delivered to the reader thread as one [`Transport::read`])
/// and inspects everything the client wrote via [`MockTransport::take_sent`].
pub(crate) struct MockTransport {
    inner: Arc<MockInner>,
}

struct MockInner {
    inbound: Mutex<VecDeque<Vec<u8>>>,
    inbound_ready: Condvar,
    eof: AtomicBool,
    outbound: Mutex<Vec<u8>>,
    send_closed: AtomicBool,
    writer_taken: AtomicBool,
    write_failure: Mutex<Option<(io::ErrorKind, String)>>,
    block_writes: Mutex<bool>,
    write_gate: Condvar,
}

impl MockTransport {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(MockInner {
                inbound: Mutex::new(VecDeque::new()),
                inbound_ready: Condvar::new(),
                eof: AtomicBool::new(false),
                outbound: Mutex::new(Vec::new()),
                send_closed: AtomicBool::new(false),
                writer_taken: AtomicBool::new(false),
                write_failure: Mutex::new(None),
                block_writes: Mutex::new(false),
                write_gate: Condvar::new(),
            }),
        }
    }

    /// Queue a chunk of server-to-client bytes.
    pub(crate) fn server_push(&self, bytes: &[u8]) {
        let mut inbound = lock(&self.inner.inbound);
        inbound.push_back(bytes.to_vec());
        self.inner.inbound_ready.notify_one();
    }

    /// Close the server-to-client direction, as when the process exits.
    pub(crate) fn server_eof(&self) {
        self.inner.eof.store(true, Ordering::SeqCst);
        drop(lock(&self.inner.inbound));
        self.inner.inbound_ready.notify_all();
    }

    /// Whether the client has closed its write half of the connection.
    pub(crate) fn send_closed(&self) -> bool {
        self.inner.send_closed.load(Ordering::SeqCst)
    }

    /// Remove and return everything the client has written so far.
    pub(crate) fn take_sent(&self) -> Vec<u8> {
        std::mem::take(&mut *lock(&self.inner.outbound))
    }

    /// Make every subsequent write fail with `kind`/`message` instead of
    /// succeeding, modelling a broken server stdin while the client still
    /// considers the connection open.
    pub(crate) fn fail_writes(&self, kind: io::ErrorKind, message: &str) {
        *lock(&self.inner.write_failure) = Some((kind, message.to_owned()));
    }

    /// Make the next write block until [`Transport::terminate`] tears the
    /// connection down. Writes already in the buffer still drain first.
    pub(crate) fn block_writes(&self) {
        *lock(&self.inner.block_writes) = true;
    }
}

struct MockWriter {
    inner: Arc<MockInner>,
}

impl SendWriter for MockWriter {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut blocked = lock(&self.inner.block_writes);
        while *blocked && !self.inner.send_closed.load(Ordering::SeqCst) {
            blocked = self
                .inner
                .write_gate
                .wait(blocked)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        drop(blocked);
        if self.inner.send_closed.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "server stdin is closed",
            ));
        }
        if let Some((kind, message)) = &*lock(&self.inner.write_failure) {
            return Err(io::Error::new(*kind, message.clone()));
        }
        lock(&self.inner.outbound).extend_from_slice(bytes);
        Ok(())
    }
}

impl Drop for MockWriter {
    fn drop(&mut self) {
        self.inner.send_closed.store(true, Ordering::SeqCst);
        self.inner.write_gate.notify_all();
    }
}

impl Transport for MockTransport {
    fn open_writer(&self) -> io::Result<Box<dyn SendWriter>> {
        if self.inner.send_closed.load(Ordering::SeqCst)
            || self.inner.writer_taken.swap(true, Ordering::SeqCst)
        {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "server stdin is closed",
            ));
        }
        Ok(Box::new(MockWriter {
            inner: self.inner.clone(),
        }))
    }

    fn read(&self) -> io::Result<Vec<u8>> {
        let mut inbound = lock(&self.inner.inbound);
        loop {
            if let Some(chunk) = inbound.pop_front() {
                return Ok(chunk);
            }
            if self.inner.eof.load(Ordering::SeqCst) {
                return Ok(Vec::new());
            }
            inbound = self
                .inner
                .inbound_ready
                .wait(inbound)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn terminate(&self, _grace: Duration) {
        // A real transport kills the child, which breaks any blocked write.
        self.inner.send_closed.store(true, Ordering::SeqCst);
        *lock(&self.inner.block_writes) = false;
        self.inner.write_gate.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_write_half_behaves_like_a_real_broken_pipe() {
        let transport = MockTransport::new();
        let mut writer = transport.open_writer().expect("first writer");
        writer.write_all(b"payload").expect("write while open");
        assert_eq!(transport.take_sent(), b"payload");
        drop(writer);
        assert!(transport.send_closed());
        let error = transport
            .open_writer()
            .err()
            .expect("a closed direction must refuse a new writer");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn an_injected_write_failure_returns_the_injected_error() {
        let transport = MockTransport::new();
        transport.fail_writes(io::ErrorKind::BrokenPipe, "peer went away");
        let mut writer = transport.open_writer().expect("writer");
        let error = writer.write_all(b"payload").expect_err("injected failure");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert!(transport.take_sent().is_empty());
        transport.terminate(Duration::ZERO);
    }
}
