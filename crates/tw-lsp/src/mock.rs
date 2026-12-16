//! In-memory transport for the scripted fake-server tests.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

use crate::transport::{Transport, lock};

/// Memory duplex queue standing in for a server process.
///
/// The test thread queues byte chunks via [`MockTransport::server_push`]
/// (each chunk is delivered to the reader thread as one [`Transport::read`])
/// and inspects everything the client wrote via [`MockTransport::take_sent`].
pub(crate) struct MockTransport {
    inbound: Mutex<VecDeque<Vec<u8>>>,
    inbound_ready: Condvar,
    eof: AtomicBool,
    outbound: Mutex<Vec<u8>>,
    send_closed: AtomicBool,
}

impl MockTransport {
    pub(crate) fn new() -> Self {
        Self {
            inbound: Mutex::new(VecDeque::new()),
            inbound_ready: Condvar::new(),
            eof: AtomicBool::new(false),
            outbound: Mutex::new(Vec::new()),
            send_closed: AtomicBool::new(false),
        }
    }

    /// Queue a chunk of server-to-client bytes.
    pub(crate) fn server_push(&self, bytes: &[u8]) {
        let mut inbound = lock(&self.inbound);
        inbound.push_back(bytes.to_vec());
        self.inbound_ready.notify_one();
    }

    /// Close the server-to-client direction, as when the process exits.
    pub(crate) fn server_eof(&self) {
        self.eof.store(true, Ordering::SeqCst);
        drop(lock(&self.inbound));
        self.inbound_ready.notify_all();
    }

    /// Whether the client has closed its write half of the connection.
    pub(crate) fn send_closed(&self) -> bool {
        self.send_closed.load(Ordering::SeqCst)
    }

    /// Remove and return everything the client has written so far.
    pub(crate) fn take_sent(&self) -> Vec<u8> {
        std::mem::take(&mut *lock(&self.outbound))
    }
}

impl Transport for MockTransport {
    fn send(&self, bytes: &[u8]) -> io::Result<()> {
        if self.send_closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        lock(&self.outbound).extend_from_slice(bytes);
        Ok(())
    }

    fn read(&self) -> io::Result<Vec<u8>> {
        let mut inbound = lock(&self.inbound);
        loop {
            if let Some(chunk) = inbound.pop_front() {
                return Ok(chunk);
            }
            if self.eof.load(Ordering::SeqCst) {
                return Ok(Vec::new());
            }
            inbound = self
                .inbound_ready
                .wait(inbound)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn close_send(&self) {
        self.send_closed.store(true, Ordering::SeqCst);
    }
}
