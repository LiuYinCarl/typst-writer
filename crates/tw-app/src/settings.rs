//! Persisted application settings (JSON, atomic write).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Minimum supported content zoom for both the source editor and preview.
pub const MIN_ZOOM: f32 = 0.25;
/// Maximum supported content zoom for both the source editor and preview.
pub const MAX_ZOOM: f32 = 4.0;
/// Increment applied by the pane zoom controls.
pub const ZOOM_STEP: f32 = 0.1;
/// Entries kept in the file menu's「打开最近」list.
pub const MAX_RECENT_FILES: usize = 10;

/// Which side the preview pane occupies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewSide {
    /// Preview on the right (editor on the left).
    Right,
    /// Preview on the left (editor on the right).
    Left,
}

/// Which appearance the interface follows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeModeSetting {
    /// Track the system light/dark appearance.
    #[default]
    System,
    /// Always use the light palette.
    Light,
    /// Always use the dark palette.
    Dark,
}

/// User settings persisted across runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub preview_side: PreviewSide,
    pub diagnostics_visible: bool,
    /// Preview zoom multiplier applied on top of fit-width.
    pub zoom: f32,
    /// Source editor font-size multiplier.
    pub editor_zoom: f32,
    /// Whether the symbol drawer is open over the source editor.
    pub symbols_visible: bool,
    /// Appearance selected in the view menu.
    pub theme_mode: ThemeModeSetting,
    /// Recently opened documents, most recent first.
    pub recent_files: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preview_side: PreviewSide::Right,
            diagnostics_visible: false,
            zoom: 1.0,
            editor_zoom: 1.0,
            symbols_visible: false,
            theme_mode: ThemeModeSetting::System,
            recent_files: Vec::new(),
        }
    }
}

impl Settings {
    /// Clamp values that can come from a hand-edited file.
    pub fn sanitized(mut self) -> Self {
        self.zoom = clamped_zoom(self.zoom);
        self.editor_zoom = clamped_zoom(self.editor_zoom);
        self
    }

    /// Move `path` to the front of the recent list, dropping any older
    /// duplicate first. The path is stored absolute and the list is kept
    /// at [`MAX_RECENT_FILES`] entries.
    pub fn push_recent_file(&mut self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.recent_files.retain(|recent| recent != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    /// Drop recent entries whose files no longer exist on disk. Returns
    /// whether anything was removed, so callers persist only real changes.
    pub fn prune_recent_files(&mut self) -> bool {
        let before = self.recent_files.len();
        self.recent_files.retain(|path| path.exists());
        self.recent_files.len() != before
    }
}

/// Clamp a zoom factor to the supported range and round it to whole-percent
/// precision so repeated +/- steps do not accumulate floating-point drift.
pub fn clamped_zoom(zoom: f32) -> f32 {
    if !zoom.is_finite() {
        return 1.0;
    }
    (zoom.clamp(MIN_ZOOM, MAX_ZOOM) * 100.0).round() / 100.0
}

/// Apply one zoom step and clamp the result.
pub fn adjusted_zoom(current: f32, delta: f32) -> f32 {
    clamped_zoom(current + delta)
}

/// Load settings from `path`; missing or corrupt files yield defaults.
pub fn load(path: &Path) -> Settings {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Settings>(&text)
            .map(Settings::sanitized)
            .unwrap_or_default(),
        Err(_) => Settings::default(),
    }
}

/// Save settings atomically (write temp file, then rename over `path`).
pub fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json =
        serde_json::to_string_pretty(settings).map_err(|e| std::io::Error::other(e.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

/// Default settings file path inside [`crate::bridge::app_data_dir`].
pub fn settings_path() -> Option<PathBuf> {
    crate::bridge::app_data_dir().map(|dir| dir.join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use tempfile::tempdir;

    #[test]
    fn defaults_are_sane() {
        let s = Settings::default();
        assert_eq!(s.preview_side, PreviewSide::Right);
        assert!(!s.diagnostics_visible);
        assert_eq!(s.zoom, 1.0);
        assert_eq!(s.editor_zoom, 1.0);
        assert!(!s.symbols_visible);
        assert_eq!(s.theme_mode, ThemeModeSetting::System);
        assert!(s.recent_files.is_empty());
    }

    #[test]
    fn roundtrip_preserves_fields() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let s = Settings {
            preview_side: PreviewSide::Left,
            diagnostics_visible: true,
            zoom: 1.5,
            editor_zoom: 1.2,
            symbols_visible: true,
            theme_mode: ThemeModeSetting::Dark,
            recent_files: vec![
                PathBuf::from("/tmp/paper/main.typ"),
                PathBuf::from("/tmp/笔记.typ"),
            ],
        };
        save(&path, &s).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded, s);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("missing.json");
        assert_eq!(load(&path), Settings::default());
    }

    #[test]
    fn corrupt_file_gives_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load(&path), Settings::default());
    }

    #[test]
    fn sanitize_clamps_zoom() {
        let s = Settings {
            zoom: 99.0,
            editor_zoom: 0.01,
            ..Settings::default()
        };
        let sanitized = s.sanitized();
        assert_eq!(sanitized.zoom, 4.0);
        assert_eq!(sanitized.editor_zoom, 0.25);
        let s = Settings {
            zoom: f32::NAN,
            editor_zoom: f32::INFINITY,
            ..Settings::default()
        };
        let sanitized = s.sanitized();
        assert_eq!(sanitized.zoom, 1.0);
        assert_eq!(sanitized.editor_zoom, 1.0);
    }

    #[test]
    fn zoom_steps_are_clamped_and_rounded() {
        assert_eq!(adjusted_zoom(1.0, ZOOM_STEP), 1.1);
        assert_eq!(adjusted_zoom(MAX_ZOOM, ZOOM_STEP), MAX_ZOOM);
        assert_eq!(adjusted_zoom(MIN_ZOOM, -ZOOM_STEP), MIN_ZOOM);
        assert_eq!(adjusted_zoom(f32::NAN, ZOOM_STEP), 1.0);
    }

    #[test]
    fn legacy_settings_load_without_new_pane_fields() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{
                "preview_side": "Left",
                "right_tab": "Symbols",
                "diagnostics_visible": true,
                "zoom": 1.5
            }"#,
        )
        .unwrap();

        let loaded = load(&path);
        assert_eq!(loaded.preview_side, PreviewSide::Left);
        assert!(loaded.diagnostics_visible);
        assert_eq!(loaded.zoom, 1.5);
        assert_eq!(loaded.editor_zoom, 1.0);
        assert!(!loaded.symbols_visible);
        // Files written before the field existed follow the system.
        assert_eq!(loaded.theme_mode, ThemeModeSetting::System);
        // Settings written before the recent list existed load empty.
        assert!(loaded.recent_files.is_empty());
    }

    #[test]
    fn push_recent_file_dedupes_and_moves_to_front() {
        let mut s = Settings::default();
        s.push_recent_file(Path::new("/tmp/a.typ"));
        s.push_recent_file(Path::new("/tmp/b.typ"));
        s.push_recent_file(Path::new("/tmp/a.typ"));
        assert_eq!(
            s.recent_files,
            vec![PathBuf::from("/tmp/a.typ"), PathBuf::from("/tmp/b.typ"),]
        );
        // A relative path is stored absolute, so the same file dedupes.
        let cwd = std::env::current_dir().unwrap();
        let relative = cwd.join("relative.typ");
        s.push_recent_file(Path::new("relative.typ"));
        assert!(s.recent_files.contains(&relative));
        let count = s.recent_files.iter().filter(|p| **p == relative).count();
        assert_eq!(count, 1, "relative and absolute spellings dedupe");
    }

    #[test]
    fn push_recent_file_caps_the_list() {
        let mut s = Settings::default();
        for i in 0..(MAX_RECENT_FILES + 5) {
            s.push_recent_file(Path::new(&format!("/tmp/doc-{i}.typ")));
        }
        assert_eq!(s.recent_files.len(), MAX_RECENT_FILES);
        // The newest entry survives; the oldest ones fell off the end.
        assert_eq!(
            s.recent_files[0],
            PathBuf::from(format!("/tmp/doc-{}.typ", MAX_RECENT_FILES + 4))
        );
    }

    #[test]
    fn prune_recent_files_drops_missing_entries() {
        let dir = tempdir().unwrap();
        let kept = dir.path().join("kept.typ");
        std::fs::write(&kept, "= x\n").unwrap();
        let mut s = Settings {
            recent_files: vec![PathBuf::from("/nonexistent/gone.typ"), kept.clone()],
            ..Settings::default()
        };
        assert!(s.prune_recent_files());
        assert_eq!(s.recent_files, vec![kept]);
        // Nothing to remove: the second call reports no change.
        assert!(!s.prune_recent_files());
    }

    #[test]
    fn save_creates_parent_dirs() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a/b/settings.json");
        save(&path, &Settings::default()).unwrap();
        assert!(path.exists());
    }
}
