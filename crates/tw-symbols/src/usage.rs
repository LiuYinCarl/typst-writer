//! Persisted favorites and recently used symbol paths.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// On-disk format version. Bump when the JSON layout changes incompatibly.
const FORMAT_VERSION: u32 = 1;

/// Upper bound for the recent-use list.
const MAX_RECENT: usize = 32;

/// Errors produced by [`UsageStore::save`].
#[derive(Debug, thiserror::Error)]
pub enum SymbolError {
    /// Writing or renaming the store file failed.
    #[error("failed to write usage store: {0}")]
    Io(#[from] std::io::Error),
    /// Serializing the store contents failed.
    #[error("failed to serialize usage store: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Why [`UsageStore::load_checked`] could not produce a store.
///
/// The compatibility [`UsageStore::load`] turns every variant into an empty
/// store. The distinction matters to callers that want to report a damaged or
/// future-version file instead of silently replacing it on the next save:
/// a corrupt file is backed up to a free `.bak` sibling before being removed,
/// and an unsupported version is left exactly where it is.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// No file exists at the path.
    #[error("usage store file does not exist: {0}")]
    Missing(PathBuf),
    /// Reading the file failed.
    #[error("failed to read usage store: {0}")]
    Io(#[from] io::Error),
    /// The file is not a valid usage-store JSON document. Its original bytes
    /// were copied to `backup` when a free backup name could be created.
    #[error("usage store is corrupt: {source}")]
    Corrupt {
        /// Path of the corrupt file that was loaded.
        path: PathBuf,
        /// Path of the `.bak` copy, when the backup succeeded.
        backup: Option<PathBuf>,
        /// JSON error that classified the file as corrupt.
        #[source]
        source: serde_json::Error,
    },
    /// The file parsed but declares a different format version. It is left
    /// untouched so a newer application version can still read it.
    #[error("usage store uses unsupported format version {found} (expected {expected}): {path}")]
    UnsupportedVersion {
        /// Path of the file.
        path: PathBuf,
        /// Version found in the file.
        found: u32,
        /// Version this build reads and writes.
        expected: u32,
    },
}

/// The serialized form of the store.
#[derive(Serialize, Deserialize, Debug, Default, PartialEq, Eq)]
struct UsageData {
    format_version: u32,
    favorites: Vec<String>,
    recent: Vec<String>,
}

/// Favorites plus a bounded, deduplicated recent-use list of symbol paths.
///
/// Paths are catalog paths (`alpha`, `arrow.r.long`, ...).
///
/// The compatibility [`UsageStore::load`] never panics: a missing, unreadable,
/// corrupt or future-version file yields an empty store. A corrupt file is
/// first copied to a free `.bak` sibling and then removed, so a subsequent
/// save cannot silently overwrite the only copy of the damaged data. A
/// future-version file is left in place (and backed up by [`UsageStore::save`]
/// before it is replaced). Callers that need the distinction use
/// [`UsageStore::load_checked`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageStore {
    favorites: Vec<String>,
    recent: Vec<String>,
}

impl UsageStore {
    /// Load the store from `path`, or an empty store if the file is missing,
    /// unreadable, corrupt or written by an incompatible format version.
    ///
    /// A corrupt file is backed up to a free `.bak` name before it is removed;
    /// an unsupported version is left untouched. Use [`Self::load_checked`] to
    /// learn which case happened and where a corrupt file was backed up.
    pub fn load(path: &Path) -> Self {
        Self::load_checked(path).unwrap_or_default()
    }

    /// Load the store, distinguishing a missing file, an I/O failure, corrupt
    /// JSON and an unsupported format version.
    ///
    /// A corrupt source is copied to a free `<name>.bak` (then `.bak.2`, ...)
    /// sibling, fsynced, and removed from its original path before
    /// [`LoadError::Corrupt`] is returned. If no backup could be created the
    /// original stays in place and `backup` is `None`. An unsupported version
    /// is never modified.
    pub fn load_checked(path: &Path) -> Result<Self, LoadError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(LoadError::Missing(path.to_path_buf()));
            }
            Err(error) => return Err(LoadError::Io(error)),
        };
        match serde_json::from_str::<UsageData>(&text) {
            Ok(data) if data.format_version == FORMAT_VERSION => Ok(Self::from_data(data)),
            Ok(data) => Err(LoadError::UnsupportedVersion {
                path: path.to_path_buf(),
                found: data.format_version,
                expected: FORMAT_VERSION,
            }),
            Err(source) => {
                let backup = backup_file(path).ok();
                Err(LoadError::Corrupt {
                    path: path.to_path_buf(),
                    backup,
                    source,
                })
            }
        }
    }

    fn from_data(data: UsageData) -> Self {
        let mut recent = deduped(data.recent);
        recent.truncate(MAX_RECENT);
        Self {
            favorites: deduped(data.favorites),
            recent,
        }
    }

    /// Add the path to favorites, or remove it if it is already favorited.
    pub fn toggle_favorite(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        if let Some(position) = self.favorites.iter().position(|item| item == path) {
            self.favorites.remove(position);
        } else {
            self.favorites.push(path.to_string());
        }
    }

    /// Whether the path is currently favorited.
    pub fn is_favorite(&self, path: &str) -> bool {
        self.favorites.iter().any(|item| item == path)
    }

    /// Favorited paths in insertion order.
    pub fn favorites(&self) -> &[String] {
        &self.favorites
    }

    /// Record a use of the path: deduplicated, most recent first, capped at
    /// [`MAX_RECENT`] entries.
    pub fn record_use(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        self.recent.retain(|item| item != path);
        self.recent.insert(0, path.to_string());
        self.recent.truncate(MAX_RECENT);
    }

    /// Up to `n` most recently used paths.
    pub fn recent(&self, n: usize) -> &[String] {
        let end = n.min(self.recent.len());
        &self.recent[..end]
    }

    /// Atomically persist the store: the shared foundation helper writes a
    /// unique temp sibling, fsyncs it and renames it over `path`.
    ///
    /// If an existing file at `path` is corrupt or declares an unsupported
    /// version, it is first copied to a free `.bak` sibling; the save fails if
    /// that backup cannot be created, so foreign data is never silently
    /// overwritten.
    pub fn save(&self, path: &Path) -> Result<(), SymbolError> {
        match inspect_existing(path)? {
            Existing::Missing | Existing::Current => {}
            Existing::Foreign => {
                backup_file(path)?;
            }
        }
        let data = UsageData {
            format_version: FORMAT_VERSION,
            favorites: self.favorites.clone(),
            recent: self.recent.clone(),
        };
        let json = serde_json::to_string_pretty(&data)?;
        tw_text::atomic_write(path, json.as_bytes())?;
        Ok(())
    }
}

/// What currently sits at the store path, as far as overwriting safety cares.
enum Existing {
    Missing,
    /// A readable store in this build's format version: safe to replace.
    Current,
    /// Corrupt JSON or another format version: back it up before replacing.
    Foreign,
}

fn inspect_existing(path: &Path) -> io::Result<Existing> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Existing::Missing),
        Err(error) => return Err(error),
    };
    Ok(match serde_json::from_str::<UsageData>(&text) {
        Ok(data) if data.format_version == FORMAT_VERSION => Existing::Current,
        _ => Existing::Foreign,
    })
}

/// Copy `path` to the first free `<name>.bak`, `<name>.bak.2`, ... sibling,
/// fsync the copy, then remove the original. The copy is created with
/// `create_new`, so an existing backup is never overwritten. The returned
/// path names the synced copy even if removing the original failed.
fn backup_file(path: &Path) -> io::Result<PathBuf> {
    let bytes = fs::read(path)?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "usage.json".to_string());
    for index in 0u64.. {
        let backup_name = if index == 0 {
            format!("{file_name}.bak")
        } else {
            format!("{file_name}.bak.{}", index + 1)
        };
        let backup = path.with_file_name(backup_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
        {
            Ok(mut file) => {
                let result = file.write_all(&bytes).and_then(|()| file.sync_all());
                drop(file);
                if let Err(error) = result {
                    let _ = fs::remove_file(&backup);
                    return Err(error);
                }
                // The backup is durable before the original disappears. A
                // failed remove leaves both copies, which is still safe.
                let _ = fs::remove_file(path);
                return Ok(backup);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("the backup-name loop only returns")
}

/// Remove duplicates while preserving first-occurrence order.
fn deduped(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter(|item| !item.is_empty() && seen.insert(item.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn store_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("usage.json")
    }

    fn sample_store() -> UsageStore {
        let mut store = UsageStore::default();
        store.toggle_favorite("alpha");
        store.toggle_favorite("arrow.r.long");
        store.record_use("plus");
        store.record_use("union");
        store.record_use("plus");
        store
    }

    #[test]
    fn toggle_and_favorites() {
        let mut store = UsageStore::default();
        assert!(!store.is_favorite("alpha"));
        store.toggle_favorite("alpha");
        assert!(store.is_favorite("alpha"));
        assert_eq!(store.favorites(), &["alpha".to_string()]);
        store.toggle_favorite("plus");
        assert_eq!(store.favorites().len(), 2);
        store.toggle_favorite("alpha");
        assert!(!store.is_favorite("alpha"));
        assert_eq!(store.favorites(), &["plus".to_string()]);
        // Empty paths are ignored.
        store.toggle_favorite("");
        assert_eq!(store.favorites().len(), 1);
    }

    #[test]
    fn recent_dedup_and_order() {
        let store = sample_store();
        assert_eq!(store.recent(10), &["plus".to_string(), "union".to_string()]);
        assert_eq!(store.recent(0).len(), 0);
        assert_eq!(store.recent(1).len(), 1);
    }

    #[test]
    fn recent_is_bounded() {
        let mut store = UsageStore::default();
        for index in 0..(MAX_RECENT + 8) {
            store.record_use(&format!("sym{index}"));
        }
        let recent = store.recent(usize::MAX);
        assert_eq!(recent.len(), MAX_RECENT);
        // Most recent first; the oldest entries were evicted.
        assert_eq!(recent[0], format!("sym{}", MAX_RECENT + 7));
        assert_eq!(recent[MAX_RECENT - 1], "sym8");
    }

    #[test]
    fn record_use_ignores_empty() {
        let mut store = UsageStore::default();
        store.record_use("");
        assert!(store.recent(10).is_empty());
    }

    #[test]
    fn save_load_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        let store = sample_store();
        store.save(&path).expect("save");
        let loaded = UsageStore::load(&path);
        assert_eq!(loaded, store);
        assert_eq!(loaded.favorites(), store.favorites());
        assert_eq!(loaded.recent(10), store.recent(10));
    }

    #[test]
    fn save_overwrites_existing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        sample_store().save(&path).expect("first save");
        let mut store = UsageStore::default();
        store.record_use("euro");
        store.save(&path).expect("second save");
        assert_eq!(UsageStore::load(&path), store);
    }

    #[test]
    fn load_missing_file_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(UsageStore::load(&store_path(&dir)), UsageStore::default());
        assert!(matches!(
            UsageStore::load_checked(&store_path(&dir)),
            Err(LoadError::Missing(_))
        ));
    }

    #[test]
    fn load_corrupt_json_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        fs::write(&path, "this is not json").expect("write garbage");
        assert_eq!(UsageStore::load(&path), UsageStore::default());
        // The damaged source was copied aside and removed, so a later save
        // cannot silently overwrite the only copy.
        assert!(!path.exists());
        let backup = dir.path().join("usage.json.bak");
        assert_eq!(
            fs::read_to_string(&backup).expect("backup"),
            "this is not json"
        );
    }

    #[test]
    fn load_wrong_version_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        let future = UsageData {
            format_version: FORMAT_VERSION + 1,
            favorites: vec!["alpha".to_string()],
            recent: Vec::new(),
        };
        fs::write(&path, serde_json::to_string(&future).unwrap()).expect("write");
        assert_eq!(UsageStore::load(&path), UsageStore::default());
        assert!(path.exists(), "a future-version file is left untouched");
        assert!(matches!(
            UsageStore::load_checked(&path),
            Err(LoadError::UnsupportedVersion {
                found,
                expected,
                ..
            }) if found == FORMAT_VERSION + 1 && expected == FORMAT_VERSION
        ));
    }

    #[test]
    fn load_checked_reports_corrupt_with_a_backup_and_io_failures() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        fs::write(&path, "not json").expect("write garbage");
        let error = UsageStore::load_checked(&path).expect_err("corrupt JSON is rejected");
        match error {
            LoadError::Corrupt { backup, .. } => {
                let backup = backup.expect("backup path");
                assert_eq!(fs::read_to_string(backup).unwrap(), "not json");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        // Reading a directory fails as an I/O error rather than as corrupt
        // JSON.
        let directory = dir.path().join("store-dir");
        fs::create_dir(&directory).unwrap();
        assert!(matches!(
            UsageStore::load_checked(&directory),
            Err(LoadError::Io(_))
        ));
    }

    #[test]
    fn corrupt_backup_never_overwrites_an_earlier_backup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        fs::write(&path, "new garbage").expect("write garbage");
        let first_backup = dir.path().join("usage.json.bak");
        fs::write(&first_backup, "older backup").expect("write old backup");
        let _ = UsageStore::load(&path);
        assert_eq!(fs::read_to_string(&first_backup).unwrap(), "older backup");
        let second_backup = dir.path().join("usage.json.bak.2");
        assert_eq!(
            fs::read_to_string(second_backup).expect("numbered backup"),
            "new garbage"
        );
    }

    #[test]
    fn save_backs_up_a_corrupt_or_future_file_before_replacing_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);

        fs::write(&path, "damaged").unwrap();
        let mut store = UsageStore::default();
        store.record_use("euro");
        store.save(&path).expect("save over corrupt file");
        assert_eq!(UsageStore::load(&path), store);
        assert_eq!(
            fs::read_to_string(dir.path().join("usage.json.bak")).unwrap(),
            "damaged"
        );

        let future = UsageData {
            format_version: FORMAT_VERSION + 1,
            favorites: vec!["alpha".to_string()],
            recent: Vec::new(),
        };
        let future_text = serde_json::to_string(&future).unwrap();
        fs::write(&path, &future_text).unwrap();
        let mut next = UsageStore::default();
        next.record_use("plus");
        next.save(&path).expect("save over future version");
        assert_eq!(UsageStore::load(&path), next);
        assert_eq!(
            fs::read_to_string(dir.path().join("usage.json.bak.2")).unwrap(),
            future_text
        );
    }

    #[test]
    fn load_tolerates_empty_strings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        let data = UsageData {
            format_version: FORMAT_VERSION,
            favorites: vec![String::new(), "alpha".to_string(), "alpha".to_string()],
            recent: vec!["x".to_string(), String::new(), "x".to_string()],
        };
        fs::write(&path, serde_json::to_string(&data).unwrap()).expect("write");
        let loaded = UsageStore::load(&path);
        assert_eq!(loaded.favorites(), &["alpha".to_string()]);
        assert_eq!(loaded.recent(10), &["x".to_string()]);
    }

    #[test]
    fn load_enforces_the_recent_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        let data = UsageData {
            format_version: FORMAT_VERSION,
            favorites: Vec::new(),
            recent: (0..(MAX_RECENT + 8))
                .map(|index| format!("sym{index}"))
                .collect(),
        };
        fs::write(&path, serde_json::to_string(&data).unwrap()).expect("write");

        let loaded = UsageStore::load(&path);
        assert_eq!(loaded.recent(usize::MAX).len(), MAX_RECENT);
        assert_eq!(loaded.recent(1), &["sym0".to_string()]);
        assert_eq!(
            loaded.recent(MAX_RECENT).last(),
            Some(&format!("sym{}", MAX_RECENT - 1))
        );
    }

    #[test]
    fn save_creates_a_missing_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nope").join("usage.json");
        UsageStore::default().save(&path).expect("save succeeds");
        assert!(path.is_file(), "the shared atomic write makes parent dirs");
    }

    #[test]
    fn error_display_mentions_store() {
        let error = SymbolError::Io(std::io::Error::other("disk full"));
        assert!(error.to_string().contains("usage store"));
    }
}
