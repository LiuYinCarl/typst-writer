//! Foundation file-system helper shared across crates: crash-safe atomic
//! file replacement.
//!
//! Not text-specific; it lives on this foundation because every other
//! workspace crate already depends on it, and a single implementation keeps
//! the durability details (unique temp name, fsync before rename, cleanup
//! on failure) from drifting apart again.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Sequence number backing the per-process unique temp file names.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Write `bytes` to `path` atomically: create the parent directory if
/// needed, write a uniquely named sibling temp file (created with
/// `create_new`, so concurrent writers can never share one), fsync it, then
/// rename it over `path`. If any step fails the original file is left
/// untouched and the temp file is cleaned up.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp: PathBuf = path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        sequence
    ));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_lands_the_bytes_and_cleans_the_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("doc.txt");
        atomic_write(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        // A second write replaces in place and leaves no temp litter.
        atomic_write(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let siblings: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(siblings.len(), 1, "no temp file survives a success");
    }

    #[test]
    fn failure_keeps_the_target_and_cleans_the_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory at the target path makes the final rename fail after
        // the temp file was written: the failure path must clean up the
        // temp file and leave the target untouched.
        let path = dir.path().join("doc.txt");
        std::fs::create_dir(&path).unwrap();
        let error = atomic_write(&path, b"bad").expect_err("rename over a directory fails");
        assert_ne!(error.kind(), std::io::ErrorKind::Other);
        assert!(path.is_dir(), "the failed write never touches the target");
        let litter: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(litter.is_empty(), "the temp file is cleaned up");
    }
}
