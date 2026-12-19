//! Persisted application settings (JSON, atomic write).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Minimum supported content zoom for both the source editor and preview.
pub const MIN_ZOOM: f32 = 0.25;
/// Maximum supported content zoom for both the source editor and preview.
pub const MAX_ZOOM: f32 = 4.0;
/// Increment applied by the pane zoom controls.
pub const ZOOM_STEP: f32 = 0.1;
/// How many recently used text colors the settings keep.
pub const RECENT_COLORS_LIMIT: usize = 8;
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
    /// Whether the directory tree sidebar is open over the source editor.
    pub tree_visible: bool,
    /// Appearance selected in the view menu.
    pub theme_mode: ThemeModeSetting,
    /// Whether every edit recompiles the preview. Off shows a paused note in
    /// the status bar until「重新编译」or the toggle turns it back on.
    pub live_preview: bool,
    /// Whether the preview scrolls to keep the page holding the cursor in
    /// view. The linkage only reads the newest compile output; it never
    /// triggers a recompile.
    pub scroll_sync: bool,
    /// Whether a newly opened tab shows the line-number gutter. The view
    /// switches are per tab once opened; this only seeds new tabs.
    pub line_numbers: bool,
    /// Whether long source lines wrap at the pane width in a newly opened
    /// tab. Like [`Self::line_numbers`], this only seeds new tabs.
    pub soft_wrap: bool,
    /// Whether the document is written back to its file automatically after
    /// a short idle following each edit. Untitled documents are never
    /// auto-saved.
    pub auto_save: bool,
    /// Recently used text colors, newest first. Each entry is a lowercase
    /// `#rrggbb` hex string produced by [`crate::color_palette::normalize_hex`].
    pub recent_colors: Vec<String>,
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
            tree_visible: false,
            theme_mode: ThemeModeSetting::System,
            live_preview: true,
            scroll_sync: true,
            line_numbers: true,
            soft_wrap: true,
            auto_save: true,
            recent_colors: Vec::new(),
            recent_files: Vec::new(),
        }
    }
}

impl Settings {
    /// Clamp values that can come from a hand-edited file.
    pub fn sanitized(mut self) -> Self {
        self.zoom = clamped_zoom(self.zoom);
        self.editor_zoom = clamped_zoom(self.editor_zoom);
        // Recent colors written by the app are already canonical and newest
        // first; a hand-edited file may hold anything, so re-normalize while
        // keeping the stored order, dropping duplicates (first occurrence
        // wins) and invalid entries, then re-cap.
        let stored = std::mem::take(&mut self.recent_colors);
        self.recent_colors.clear();
        for color in stored {
            let Some(color) = crate::color_palette::normalize_hex(&color) else {
                continue;
            };
            if self.recent_colors.contains(&color) {
                continue;
            }
            self.recent_colors.push(color);
        }
        self.recent_colors.truncate(RECENT_COLORS_LIMIT);
        self
    }

    /// Record a recently used text color: normalize to lowercase `#rrggbb`,
    /// move an existing equal entry to the front, and cap the list length at
    /// [`RECENT_COLORS_LIMIT`]. Invalid input is ignored.
    pub fn push_recent_color(&mut self, hex: &str) {
        let Some(color) = crate::color_palette::normalize_hex(hex) else {
            return;
        };
        self.recent_colors.retain(|existing| *existing != color);
        self.recent_colors.insert(0, color);
        self.recent_colors.truncate(RECENT_COLORS_LIMIT);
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
        assert!(!s.tree_visible);
        assert_eq!(s.theme_mode, ThemeModeSetting::System);
        assert!(s.live_preview);
        assert!(s.scroll_sync);
        assert!(s.line_numbers);
        assert!(s.soft_wrap);
        assert!(s.auto_save);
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
            tree_visible: true,
            theme_mode: ThemeModeSetting::Dark,
            live_preview: false,
            scroll_sync: false,
            line_numbers: false,
            soft_wrap: false,
            auto_save: false,
            recent_colors: vec!["#ff5500".to_string(), "#aabbcc".to_string()],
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
        // The directory tree switch written before it existed loads closed.
        assert!(!loaded.tree_visible);
        // Files written before the field existed follow the system.
        assert_eq!(loaded.theme_mode, ThemeModeSetting::System);
        // View and auto-save switches written before they existed come back
        // at their defaults.
        assert!(loaded.live_preview);
        assert!(loaded.scroll_sync);
        assert!(loaded.line_numbers);
        assert!(loaded.soft_wrap);
        assert!(loaded.auto_save);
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

    #[test]
    fn push_recent_color_normalizes_and_moves_to_front() {
        let mut s = Settings::default();
        s.push_recent_color("FF5500");
        assert_eq!(s.recent_colors, vec!["#ff5500".to_string()]);
        s.push_recent_color("#AABBCC");
        assert_eq!(
            s.recent_colors,
            vec!["#aabbcc".to_string(), "#ff5500".to_string()]
        );
        // Re-applying an existing color promotes it instead of duplicating.
        s.push_recent_color("ff5500");
        assert_eq!(
            s.recent_colors,
            vec!["#ff5500".to_string(), "#aabbcc".to_string()]
        );
        // Three-digit form expands.
        s.push_recent_color("f0e");
        assert_eq!(s.recent_colors[0], "#ff00ee".to_string());
    }

    #[test]
    fn push_recent_color_ignores_invalid_input() {
        let mut s = Settings::default();
        s.push_recent_color("ff5500");
        for invalid in ["", "ff55", "ff550000", "zzzzzz", "你好"] {
            s.push_recent_color(invalid);
        }
        assert_eq!(s.recent_colors, vec!["#ff5500".to_string()]);
    }

    #[test]
    fn recent_colors_cap_at_the_limit() {
        let mut s = Settings::default();
        // Push more than the limit; the oldest entries fall off the tail.
        for hex in [
            "010203", "040506", "070809", "0a0b0c", "0d0e0f", "101112", "131415", "161718",
            "191a1b", "1c1d1e",
        ] {
            s.push_recent_color(hex);
        }
        assert_eq!(s.recent_colors.len(), RECENT_COLORS_LIMIT);
        assert_eq!(s.recent_colors[0], "#1c1d1e".to_string());
        assert_eq!(
            s.recent_colors[RECENT_COLORS_LIMIT - 1],
            "#070809".to_string()
        );
        assert!(!s.recent_colors.contains(&"#010203".to_string()));
        assert!(!s.recent_colors.contains(&"#040506".to_string()));
    }

    #[test]
    fn sanitize_repairs_hand_edited_recent_colors() {
        let s = Settings {
            recent_colors: vec![
                "FF5500".to_string(),
                "not-a-color".to_string(),
                "#FF5500".to_string(),
                "f0e".to_string(),
            ],
            ..Settings::default()
        };
        let sanitized = s.sanitized();
        // Duplicates collapse onto the canonical lowercase form.
        assert_eq!(
            sanitized.recent_colors,
            vec!["#ff5500".to_string(), "#ff00ee".to_string()]
        );
    }

    #[test]
    fn legacy_settings_load_without_recent_colors() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{
                "preview_side": "Right",
                "diagnostics_visible": false,
                "zoom": 1.0
            }"#,
        )
        .unwrap();
        let loaded = load(&path);
        assert!(loaded.recent_colors.is_empty());
    }
}
