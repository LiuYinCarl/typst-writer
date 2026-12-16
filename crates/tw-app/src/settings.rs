//! Persisted application settings (JSON, atomic write).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Which side the preview pane occupies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewSide {
    /// Preview on the right (editor on the left).
    Right,
    /// Preview on the left (editor on the right).
    Left,
}

/// What the non-editor pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RightTab {
    /// Live rendered pages.
    Preview,
    /// Symbol palette.
    Symbols,
}

/// User settings persisted across runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub preview_side: PreviewSide,
    pub right_tab: RightTab,
    pub diagnostics_visible: bool,
    /// Preview zoom multiplier applied on top of fit-width.
    pub zoom: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preview_side: PreviewSide::Right,
            right_tab: RightTab::Preview,
            diagnostics_visible: false,
            zoom: 1.0,
        }
    }
}

impl Settings {
    /// Clamp values that can come from a hand-edited file.
    pub fn sanitized(mut self) -> Self {
        if !self.zoom.is_finite() {
            self.zoom = 1.0;
        }
        self.zoom = self.zoom.clamp(0.25, 4.0);
        self
    }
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
        assert_eq!(s.right_tab, RightTab::Preview);
        assert!(!s.diagnostics_visible);
        assert_eq!(s.zoom, 1.0);
    }

    #[test]
    fn roundtrip_preserves_fields() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let s = Settings {
            preview_side: PreviewSide::Left,
            right_tab: RightTab::Symbols,
            diagnostics_visible: true,
            zoom: 1.5,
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
            ..Settings::default()
        };
        assert_eq!(s.sanitized().zoom, 4.0);
        let s = Settings {
            zoom: f32::NAN,
            ..Settings::default()
        };
        assert_eq!(s.sanitized().zoom, 1.0);
    }

    #[test]
    fn save_creates_parent_dirs() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a/b/settings.json");
        save(&path, &Settings::default()).unwrap();
        assert!(path.exists());
    }
}
