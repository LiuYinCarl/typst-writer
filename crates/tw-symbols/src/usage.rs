//! Persisted favorites and recently used symbol paths.

use std::fs;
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

/// The serialized form of the store.
#[derive(Serialize, Deserialize, Debug, Default, PartialEq, Eq)]
struct UsageData {
    format_version: u32,
    favorites: Vec<String>,
    recent: Vec<String>,
}

/// Favorites plus a bounded, deduplicated recent-use list of symbol paths.
///
/// Paths are catalog paths (`alpha`, `arrow.r.long`, ...). Loading never
/// panics: a missing, corrupt or future-version file simply yields an empty
/// store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageStore {
    favorites: Vec<String>,
    recent: Vec<String>,
}

impl UsageStore {
    /// Load the store from `path`, or an empty store if the file is missing,
    /// unreadable, corrupt or written by an incompatible format version.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<UsageData>(&text) {
            Ok(data) if data.format_version == FORMAT_VERSION => {
                let mut recent = deduped(data.recent);
                recent.truncate(MAX_RECENT);
                Self {
                    favorites: deduped(data.favorites),
                    recent,
                }
            }
            _ => Self::default(),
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

    /// Atomically persist the store: write a sibling temp file, then rename it
    /// over `path`.
    pub fn save(&self, path: &Path) -> Result<(), SymbolError> {
        let data = UsageData {
            format_version: FORMAT_VERSION,
            favorites: self.favorites.clone(),
            recent: self.recent.clone(),
        };
        let json = serde_json::to_string_pretty(&data)?;
        let temp = temp_sibling(path);
        fs::write(&temp, json)?;
        match fs::rename(&temp, path) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = fs::remove_file(&temp);
                Err(error.into())
            }
        }
    }
}

/// A temp file path next to `path`, so that rename stays on one filesystem.
fn temp_sibling(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "usage.json".to_string());
    path.with_file_name(format!(".{file_name}.tmp"))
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
    }

    #[test]
    fn load_corrupt_json_is_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = store_path(&dir);
        fs::write(&path, "this is not json").expect("write garbage");
        assert_eq!(UsageStore::load(&path), UsageStore::default());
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
    fn save_to_missing_dir_is_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nope").join("usage.json");
        let result = UsageStore::default().save(&path);
        assert!(matches!(result, Err(SymbolError::Io(_))));
    }

    #[test]
    fn error_display_mentions_store() {
        let error = SymbolError::Io(std::io::Error::other("disk full"));
        assert!(error.to_string().contains("usage store"));
    }
}
