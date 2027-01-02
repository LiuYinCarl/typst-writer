//! Foundation file-system helper shared across crates: crash-safe atomic
//! file replacement.
//!
//! Not text-specific; it lives on this foundation because every other
//! workspace crate already depends on it, and a single implementation keeps
//! the durability details (unique temp name, fsync before rename, cleanup
//! on failure) from drifting apart again.
//!
//! What is guaranteed and what is not:
//!
//! - A reader of `path` sees either the old complete file or the new complete
//!   bytes, never a partially written file: the temp sibling is written and
//!   fsynced before it replaces the target with an atomic rename.
//! - Only a temp file this call created is ever removed. Temp names are
//!   created with `create_new`; a collision with a leftover or another
//!   writer's temp file retries with a fresh name instead of taking ownership.
//! - When the target already exists, its `Permissions` (Unix mode bits or the
//!   Windows readonly attribute) are applied to the temp file before the
//!   rename. Owner/group, ACLs, extended attributes and alternate data
//!   streams are not copied.
//! - On Unix the parent directory is fsynced after the rename, making the
//!   rename durable across power loss (subject to the filesystem actually
//!   honoring fsync). Windows has no directory-fsync operation in `std`, so
//!   there the rename is crash-atomic once it returns but not guaranteed to
//!   be durable until the file system flushes its metadata.
//! - A failure before the rename (creating, writing, syncing, copying
//!   permissions or renaming the temp file) leaves the target untouched. A
//!   failure of the Unix parent-directory fsync happens after the rename: it
//!   is reported as an error even though the target already holds the new
//!   bytes, so callers should treat that error as a durability warning rather
//!   than as evidence that the old content survived.
//! - A crash between creating the temp file and renaming it leaves a
//!   `.tmp` sibling behind; this helper cannot safely tell such residue from
//!   another writer's live temp file, so it never deletes unknown temp files.
//! - This is not a concurrency protocol for readers: concurrent writers each
//!   rename their own complete file, so the last successful rename wins and
//!   no writer can observe a mixture of two payloads.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Sequence number backing the per-process unique temp file names.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Upper bound on temp-name collisions before giving up. Collisions only come
/// from stale temp files or another process reusing our pid, so a small
/// number of retries is enough.
const MAX_TEMP_ATTEMPTS: usize = 16;

/// Write `bytes` to `path` atomically: create the parent directory if
/// needed, write a uniquely named sibling temp file (created with
/// `create_new`, so concurrent writers never share one), fsync it, then
/// rename it over `path`.
///
/// If any step before the rename fails, the original file is left untouched,
/// the temp file is cleaned up only when this call created it, and the error
/// is returned. Existing target permissions are preserved before the rename;
/// on Unix the parent directory is fsynced after it (a failure of that final
/// fsync is reported even though the target has already been replaced). See
/// the module docs for the exact crash-safety, durability and ownership
/// boundaries.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_with(path, bytes, || {
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    })
}

/// The temp file name for one sequence number. Kept separate so tests can
/// create a collision deterministically without touching the global counter.
fn temp_path(path: &Path, file_name: &str, sequence: u64) -> PathBuf {
    path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        sequence
    ))
}

/// Implementation behind [`atomic_write`] with an injectable sequence source.
fn atomic_write_with(
    path: &Path,
    bytes: &[u8],
    mut next_sequence: impl FnMut() -> u64,
) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    // Preserve what the target had before replacing it. A missing target is
    // the fresh-file case; other metadata errors are left to the write path.
    let original_permissions = match fs::metadata(path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());

    // Create a temp file that belongs to this call. Never delete a path that
    // hit AlreadyExists: it belongs to another writer or is stale residue
    // this call did not create.
    let mut owned: Option<(PathBuf, File)> = None;
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let sequence = next_sequence();
        let temp = temp_path(path, &file_name, sequence);
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => {
                owned = Some((temp, file));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let Some((temp, mut file)) = owned else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create a unique temp file",
        ));
    };

    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    drop(file);

    let result = (|| -> io::Result<()> {
        if let Some(permissions) = original_permissions {
            fs::set_permissions(&temp, permissions)?;
        }
        fs::rename(&temp, path)?;
        sync_parent_dir(path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Flush the directory entry created by the rename. Unix can open and fsync
/// a directory through `std`; other platforms have no such operation there,
/// so this is a documented no-op outside Unix.
#[cfg(unix)]
fn sync_parent_dir(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    File::open(parent)?.sync_all()
}

#[cfg(not(unix))]
fn sync_parent_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn temp_siblings(path: &Path) -> Vec<PathBuf> {
        fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|entry| entry.to_string_lossy().ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn write_lands_the_bytes_and_cleans_the_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("doc.txt");
        atomic_write(&path, b"first").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");
        // A second write replaces in place and leaves no temp litter.
        atomic_write(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert!(
            temp_siblings(&path).is_empty(),
            "no temp file survives a success"
        );
    }

    #[test]
    fn failure_keeps_the_target_and_cleans_the_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory at the target path makes the final rename fail after
        // the temp file was written: the failure path must clean up the
        // temp file and leave the target untouched.
        let path = dir.path().join("doc.txt");
        fs::create_dir(&path).unwrap();
        let error = atomic_write(&path, b"bad").expect_err("rename over a directory fails");
        assert_ne!(error.kind(), io::ErrorKind::Other);
        assert!(path.is_dir(), "the failed write never touches the target");
        assert!(
            temp_siblings(&path).is_empty(),
            "the temp file is cleaned up"
        );
    }

    #[test]
    fn temp_name_collisions_retry_without_taking_over_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.txt");
        let first = temp_path(&path, "doc.txt", 10);
        let second = temp_path(&path, "doc.txt", 11);
        fs::write(&first, b"foreign one").unwrap();
        fs::write(&second, b"foreign two").unwrap();
        let sequence = AtomicU64::new(10);
        atomic_write_with(&path, b"new", || sequence.fetch_add(1, Ordering::Relaxed)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        // The colliding files were not created by this call, so they remain.
        assert_eq!(fs::read(&first).unwrap(), b"foreign one");
        assert_eq!(fs::read(&second).unwrap(), b"foreign two");
        assert!(!temp_path(&path, "doc.txt", 12).exists());
    }

    #[test]
    fn failed_write_removes_only_its_own_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blocked");
        fs::create_dir(&path).unwrap();
        let foreign = temp_path(&path, "blocked", 20);
        fs::write(&foreign, b"foreign").unwrap();
        let sequence = AtomicU64::new(20);
        let error = atomic_write_with(&path, b"bad", || sequence.fetch_add(1, Ordering::Relaxed))
            .expect_err("rename over a directory fails");
        assert!(error.kind() != io::ErrorKind::Other);
        // The collided file belongs to someone else and stays; the file this
        // call created for sequence 21 is cleaned up.
        assert_eq!(fs::read(&foreign).unwrap(), b"foreign");
        assert!(!temp_path(&path, "blocked", 21).exists());
    }

    #[test]
    fn concurrent_writers_land_one_complete_payload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.txt");
        let payloads: Vec<Vec<u8>> = (0..8).map(|index| vec![b'a' + index; 8 * 1024]).collect();
        let handles: Vec<_> = payloads
            .iter()
            .cloned()
            .map(|payload| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        atomic_write(&path, &payload).expect("concurrent write succeeds");
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let final_bytes = fs::read(&path).unwrap();
        assert!(
            payloads.contains(&final_bytes),
            "the final file is one complete writer's payload"
        );
        assert!(
            temp_siblings(&path).is_empty(),
            "no temp file survives concurrent writes"
        );
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_file_preserves_its_unix_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.txt");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write(&path, b"new").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o640);
    }
}
