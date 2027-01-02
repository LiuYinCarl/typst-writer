//! Test-only child process for transport integration tests.
//!
//! Modes:
//! - `echo`: copy stdin byte-for-byte to stdout and exit on EOF. Used as a
//!   stand-in language server that exercises the real stdio transport.
//! - `hang`: keep stdout open and never read stdin, so a client writer blocks
//!   once the pipe fills and teardown must kill the child after its grace
//!   period.

use std::io::{self, Read, Write};
use std::time::Duration;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("echo") => echo(),
        Some("hang") => loop {
            std::thread::sleep(Duration::from_secs(60));
        },
        _ => {
            let mut stderr = io::stderr().lock();
            let _ = writeln!(stderr, "usage: tw_lsp_test_child <echo|hang>");
            std::process::exit(2);
        }
    }
}

fn echo() {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut buf = [0u8; 8192];
    loop {
        match input.read(&mut buf) {
            Ok(0) => break,
            Ok(read) => {
                if output.write_all(&buf[..read]).is_err() || output.flush().is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}
