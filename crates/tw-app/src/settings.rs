//! Persisted application settings (JSON, atomic write). Saved whole; read
//! back field by field, so that a damaged file costs only the fields that
//! do not read, and a copy of it survives the next save.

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
/// Entries kept in the per-document view override list.
pub const MAX_VIEW_OVERRIDES: usize = 32;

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

/// View switches remembered for one document path. The list holds at most
/// [`MAX_VIEW_OVERRIDES`] entries, most recently touched first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentViewOverride {
    /// Absolute path of the document the switches belong to.
    pub path: PathBuf,
    /// Whether the line-number gutter is shown for this document.
    pub line_numbers: bool,
    /// Whether long lines wrap at the pane width in this document.
    pub soft_wrap: bool,
}

/// User settings persisted across runs. Saved whole; read back by [`parse`]
/// field by field, never as one all-or-nothing document.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Settings {
    pub preview_side: PreviewSide,
    /// Whether the source editor pane is shown. The commands that flip this
    /// keep the invariant「至少一个面板可见」: they never let this and
    /// [`Self::preview_visible`] both be false.
    pub editor_visible: bool,
    /// Whether the preview pane is shown, subject to the same invariant as
    /// [`Self::editor_visible`].
    pub preview_visible: bool,
    pub diagnostics_visible: bool,
    /// Preview zoom multiplier applied on top of fit-width.
    pub zoom: f32,
    /// Source editor font-size multiplier.
    pub editor_zoom: f32,
    /// Whether the symbol drawer is open over the source editor.
    pub symbols_visible: bool,
    /// Whether the directory tree sidebar is open over the source editor.
    pub tree_visible: bool,
    /// The folder opened with「打开目录…」, which the directory tree is
    /// rooted at on the next launch while the folder still exists. `None`
    /// when no folder is open and the tree follows the active document's
    /// folder instead.
    pub workspace_folder: Option<PathBuf>,
    /// Whether the two split editor groups stack vertically (the first
    /// group on top) instead of side by side. Only shapes the editor area's
    /// group containers; the preview keeps its own side setting.
    pub split_vertical: bool,
    /// Appearance selected in the view menu.
    pub theme_mode: ThemeModeSetting,
    /// Whether every edit recompiles the preview. Off shows a paused note in
    /// the status bar until「重新编译」or the toggle turns it back on.
    pub live_preview: bool,
    /// Whether the preview scrolls to keep the page holding the cursor in
    /// view. The linkage only reads the newest compile output; it never
    /// triggers a recompile.
    pub scroll_sync: bool,
    /// Whether a tab with no remembered view state shows the line-number
    /// gutter. The view switches are per tab once opened; a stored document
    /// seeds from [`Self::document_view_overrides`] first and this only
    /// fills the gap.
    pub line_numbers: bool,
    /// Whether long source lines wrap at the pane width in a tab with no
    /// remembered view state. Like [`Self::line_numbers`], this only fills
    /// the gap the per-path overrides leave.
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
    /// View switches remembered per document path, most recently touched
    /// first. Opening a stored document seeds its tab from the entry of its
    /// path when one exists and from the global defaults otherwise; toggling
    /// a view switch in a stored document writes the entry back.
    pub document_view_overrides: Vec<DocumentViewOverride>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preview_side: PreviewSide::Right,
            editor_visible: true,
            preview_visible: true,
            diagnostics_visible: false,
            zoom: 1.0,
            editor_zoom: 1.0,
            symbols_visible: false,
            tree_visible: true,
            workspace_folder: None,
            split_vertical: false,
            theme_mode: ThemeModeSetting::System,
            live_preview: true,
            scroll_sync: true,
            line_numbers: true,
            soft_wrap: true,
            auto_save: true,
            recent_colors: Vec::new(),
            recent_files: Vec::new(),
            document_view_overrides: Vec::new(),
        }
    }
}

impl Settings {
    /// Clamp values that can come from a hand-edited file.
    pub fn sanitized(mut self) -> Self {
        self.zoom = clamped_zoom(self.zoom);
        self.editor_zoom = clamped_zoom(self.editor_zoom);
        // The pane switches cannot both be off; a hand-edited file that
        // hides both is repaired by keeping the editor, the primary
        // surface, so the window always has something to render.
        if !self.editor_visible && !self.preview_visible {
            self.editor_visible = true;
        }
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
        // The override list is newest first; a hand-edited file may hold
        // duplicates or entries without a path, so keep the first occurrence
        // of each path, drop the ones no document can match, and re-cap.
        let stored = std::mem::take(&mut self.document_view_overrides);
        self.document_view_overrides.clear();
        for entry in stored {
            if entry.path.as_os_str().is_empty() {
                continue;
            }
            if self
                .document_view_overrides
                .iter()
                .any(|kept| kept.path == entry.path)
            {
                continue;
            }
            self.document_view_overrides.push(entry);
        }
        self.document_view_overrides.truncate(MAX_VIEW_OVERRIDES);
        // A hand-edited empty string names no folder.
        if self
            .workspace_folder
            .as_ref()
            .is_some_and(|folder| folder.as_os_str().is_empty())
        {
            self.workspace_folder = None;
        }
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

    /// The view switches remembered for `path`, if an entry exists. Relative
    /// spellings resolve against the working directory first, so a lookup
    /// matches whatever [`Self::push_view_override`] stored.
    pub fn view_override(&self, path: &Path) -> Option<(bool, bool)> {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.document_view_overrides
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| (entry.line_numbers, entry.soft_wrap))
    }

    /// Record the view switches of `path`: a new entry lands at the front,
    /// an existing one moves there with its values refreshed, and the list
    /// is capped at [`MAX_VIEW_OVERRIDES`] entries, evicting the oldest.
    pub fn push_view_override(&mut self, path: &Path, line_numbers: bool, soft_wrap: bool) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.document_view_overrides
            .retain(|entry| entry.path != path);
        self.document_view_overrides.insert(
            0,
            DocumentViewOverride {
                path,
                line_numbers,
                soft_wrap,
            },
        );
        self.document_view_overrides.truncate(MAX_VIEW_OVERRIDES);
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

/// How one field of the settings file read: complete, complete but for
/// entries that had to be skipped, or not at all.
enum Read<T> {
    Whole(T),
    Partial(T),
    Unreadable,
}

/// Anything serde reads on its own: a switch, a number, an enum variant.
fn plain<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> Read<T> {
    serde_json::from_value(value.clone())
        .map(Read::Whole)
        .unwrap_or(Read::Unreadable)
}

/// A list entry by entry, so one bad item in a hand-edited list costs that
/// item alone. A value that is not a list does not read.
fn entries<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> Read<Vec<T>> {
    let Some(items) = value.as_array() else {
        return Read::Unreadable;
    };
    let mut kept = Vec::new();
    let mut skipped = 0;
    for item in items {
        match serde_json::from_value(item.clone()) {
            Ok(item) => kept.push(item),
            Err(_) => skipped += 1,
        }
    }
    if skipped == 0 {
        Read::Whole(kept)
    } else {
        Read::Partial(kept)
    }
}

/// The fields of one settings file, read onto the defaults one by one.
struct Loader {
    raw: serde_json::Map<String, serde_json::Value>,
    /// Names of the fields that did not read in full.
    damaged: Vec<String>,
}

impl Loader {
    /// Field `name` as the file holds it, or `fallback` when the file does
    /// not carry it. A field that cannot be read keeps `fallback` as well,
    /// and one that lost entries is kept with its readable rest; both are
    /// remembered as damaged. Unknown fields are not damage: they come from
    /// a newer version of the app.
    fn field<T>(
        &mut self,
        name: &str,
        fallback: T,
        read: impl Fn(&serde_json::Value) -> Read<T>,
    ) -> T {
        let Some(value) = self.raw.get(name) else {
            return fallback;
        };
        match read(value) {
            Read::Whole(value) => value,
            Read::Partial(value) => {
                self.damaged.push(name.to_string());
                value
            }
            Read::Unreadable => {
                self.damaged.push(name.to_string());
                fallback
            }
        }
    }
}

/// What [`parse`] reports when the text is not a settings file at all.
const WHOLE_FILE: &str = "(whole file)";

/// Parse a settings file field by field. Returns the settings and the names
/// of the fields that did not read in full ([`WHOLE_FILE`] when the text is
/// not a JSON object), so the caller can keep a copy before the next save
/// writes over whatever was lost.
fn parse(text: &str) -> (Settings, Vec<String>) {
    let raw = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Object(raw)) => raw,
        _ => return (Settings::default(), vec![WHOLE_FILE.to_string()]),
    };
    let defaults = Settings::default();
    let mut file = Loader {
        raw,
        damaged: Vec::new(),
    };
    let settings = Settings {
        preview_side: file.field("preview_side", defaults.preview_side, plain),
        editor_visible: file.field("editor_visible", defaults.editor_visible, plain),
        preview_visible: file.field("preview_visible", defaults.preview_visible, plain),
        diagnostics_visible: file.field("diagnostics_visible", defaults.diagnostics_visible, plain),
        zoom: file.field("zoom", defaults.zoom, plain),
        editor_zoom: file.field("editor_zoom", defaults.editor_zoom, plain),
        symbols_visible: file.field("symbols_visible", defaults.symbols_visible, plain),
        tree_visible: file.field("tree_visible", defaults.tree_visible, plain),
        workspace_folder: file.field("workspace_folder", defaults.workspace_folder, plain),
        split_vertical: file.field("split_vertical", defaults.split_vertical, plain),
        theme_mode: file.field("theme_mode", defaults.theme_mode, plain),
        live_preview: file.field("live_preview", defaults.live_preview, plain),
        scroll_sync: file.field("scroll_sync", defaults.scroll_sync, plain),
        line_numbers: file.field("line_numbers", defaults.line_numbers, plain),
        soft_wrap: file.field("soft_wrap", defaults.soft_wrap, plain),
        auto_save: file.field("auto_save", defaults.auto_save, plain),
        recent_colors: file.field("recent_colors", defaults.recent_colors, entries),
        recent_files: file.field("recent_files", defaults.recent_files, entries),
        document_view_overrides: file.field(
            "document_view_overrides",
            defaults.document_view_overrides,
            entries,
        ),
    };
    (settings.sanitized(), file.damaged)
}

/// Where [`load`] keeps a damaged settings file: `settings.json.bak` next
/// to `settings.json`.
pub fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

/// Load settings from `path`. A missing file yields the defaults. A damaged
/// file -- not JSON, holding a field of the wrong type, or not valid UTF-8 --
/// keeps every setting that still reads and falls back to the default for the
/// rest, and the original bytes are copied to [`backup_path`] first, so that
/// the next save does not erase what was lost. Other read failures (for
/// example permissions) are reported as warnings and are never mistaken for
/// a missing file or overwritten silently; without readable bytes there is
/// nothing to back up.
pub fn load(path: &Path) -> Settings {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Settings::default();
        }
        Err(error) => {
            log::warn!(
                "tw-app: cannot read settings at {} ({error}); using defaults without touching the file",
                path.display()
            );
            return Settings::default();
        }
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let bytes = error.into_bytes();
            log::warn!(
                "tw-app: settings at {} are not valid UTF-8; the original is kept at {}",
                path.display(),
                backup_path(path).display()
            );
            backup_bytes(path, &bytes);
            return Settings::default();
        }
    };
    let (settings, damaged) = parse(&text);
    if !damaged.is_empty() {
        log::warn!(
            "tw-app: settings at {} damaged ({}); the original is kept at {}",
            path.display(),
            damaged.join(", "),
            backup_path(path).display()
        );
        backup_bytes(path, text.as_bytes());
    }
    settings
}

/// Best effort: failing to write the backup must not keep the app from
/// starting, but the warning still records that the rescue copy is missing.
fn backup_bytes(path: &Path, bytes: &[u8]) {
    let backup = backup_path(path);
    if let Err(error) = std::fs::write(&backup, bytes) {
        log::warn!(
            "tw-app: cannot write settings backup at {} ({error})",
            backup.display()
        );
    }
}

/// Save settings atomically: the shared foundation helper writes a unique
/// temp sibling, fsyncs it and renames it over `path`.
pub fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    let json =
        serde_json::to_string_pretty(settings).map_err(|e| std::io::Error::other(e.to_string()))?;
    tw_text::atomic_write(path, json.as_bytes())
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
        // Both panes ship visible; the commands keep at least one on.
        assert!(s.editor_visible);
        assert!(s.preview_visible);
        assert!(!s.diagnostics_visible);
        assert_eq!(s.zoom, 1.0);
        assert_eq!(s.editor_zoom, 1.0);
        assert!(!s.symbols_visible);
        assert!(s.tree_visible);
        assert!(!s.split_vertical);
        assert_eq!(s.theme_mode, ThemeModeSetting::System);
        assert!(s.live_preview);
        assert!(s.scroll_sync);
        assert!(s.line_numbers);
        assert!(s.soft_wrap);
        assert!(s.auto_save);
        assert!(s.recent_files.is_empty());
        assert!(s.document_view_overrides.is_empty());
    }

    /// A settings value with every field off its default (the editor stays
    /// visible because the preview is hidden; both hidden is repaired).
    fn settings_with_every_field_set() -> Settings {
        Settings {
            preview_side: PreviewSide::Left,
            editor_visible: true,
            preview_visible: false,
            diagnostics_visible: true,
            zoom: 1.5,
            editor_zoom: 1.2,
            symbols_visible: true,
            tree_visible: false,
            workspace_folder: Some(PathBuf::from("/tmp/paper")),
            split_vertical: true,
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
            document_view_overrides: vec![
                DocumentViewOverride {
                    path: PathBuf::from("/tmp/paper/main.typ"),
                    line_numbers: false,
                    soft_wrap: true,
                },
                DocumentViewOverride {
                    path: PathBuf::from("/tmp/笔记.typ"),
                    line_numbers: true,
                    soft_wrap: false,
                },
            ],
        }
    }

    #[test]
    fn roundtrip_preserves_fields() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let s = settings_with_every_field_set();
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
    fn unreadable_file_gives_defaults_and_is_kept_as_backup() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(load(&path), Settings::default());
        // The next save writes the defaults over the file; what was in it
        // survives next to it.
        save(&path, &Settings::default()).unwrap();
        assert_eq!(
            std::fs::read_to_string(backup_path(&path)).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn invalid_utf8_is_backed_up_byte_for_byte() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = [0xff, 0xfe, b'{', b'"', b'z', b'o', b'o', b'm'];
        std::fs::write(&path, original).unwrap();

        assert_eq!(load(&path), Settings::default());
        assert_eq!(
            std::fs::read(backup_path(&path)).unwrap(),
            original,
            "the exact damaged bytes survive the next save"
        );
        // Saving afterwards must not destroy the rescued original.
        save(&path, &Settings::default()).unwrap();
        assert_eq!(std::fs::read(backup_path(&path)).unwrap(), original);
    }

    #[test]
    fn a_read_error_other_than_missing_is_not_backed_up() {
        let dir = tempdir().unwrap();
        // A directory cannot be read as a file, and the error is not
        // NotFound. Without readable bytes there is nothing to rescue.
        let path = dir.path().join("settings.json");
        std::fs::create_dir(&path).unwrap();
        assert_eq!(load(&path), Settings::default());
        assert!(
            !backup_path(&path).exists(),
            "a failed read must not look like a damaged file"
        );
        assert!(path.is_dir(), "load must not remove or rewrite the path");
    }

    #[test]
    fn a_damaged_field_falls_back_to_its_default_and_keeps_the_rest() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut expected = settings_with_every_field_set();
        // `zoom` hand-edited into a string, and a recent file that is not a
        // path: both fields are damaged, nothing else is.
        let mut raw = serde_json::to_value(&expected).unwrap();
        raw["zoom"] = serde_json::json!("1.5");
        raw["recent_files"] = serde_json::json!([expected.recent_files[0], 42]);
        expected.zoom = 1.0;
        expected.recent_files.truncate(1);
        std::fs::write(&path, raw.to_string()).unwrap();

        assert_eq!(load(&path), expected);
        assert_eq!(
            parse(&raw.to_string()).1,
            vec!["zoom".to_string(), "recent_files".to_string()],
            "the damaged fields are named"
        );
        assert_eq!(
            std::fs::read_to_string(backup_path(&path)).unwrap(),
            raw.to_string(),
            "the original is kept as it was"
        );
    }

    #[test]
    fn unknown_fields_load_without_a_backup() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // A field from a newer version is not damage: everything known
        // reads, and no copy is made.
        std::fs::write(&path, r#"{"zoom": 1.5, "right_tab": "Symbols"}"#).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.zoom, 1.5);
        assert!(!backup_path(&path).exists());
    }

    #[test]
    fn every_field_of_the_file_reads_on_its_own() {
        // Walks the file format itself, so a field added to `Settings` must
        // also be read by `parse`: an unreadable value for it would go
        // unexamined otherwise.
        let format = serde_json::to_value(Settings::default()).unwrap();
        for (name, _) in format.as_object().unwrap() {
            let mut raw = serde_json::Map::new();
            raw.insert(name.clone(), serde_json::json!({"not": "a value"}));
            let (settings, damaged) = parse(&serde_json::Value::Object(raw).to_string());
            assert_eq!(
                damaged,
                vec![name.clone()],
                "{name} must be examined by the loader"
            );
            assert_eq!(settings, Settings::default(), "{name} alone falls back");
        }
    }

    /// The remembered folder is optional on disk: absent and `null` both
    /// read as no folder, a path reads as itself, and an empty string names
    /// nothing.
    #[test]
    fn workspace_folder_reads_from_absent_null_and_path() {
        let read = |text: &str| parse(text).0.workspace_folder;
        assert_eq!(read("{}"), None);
        assert_eq!(read(r#"{"workspace_folder": null}"#), None);
        assert_eq!(
            read(r#"{"workspace_folder": "/tmp/notes"}"#),
            Some(PathBuf::from("/tmp/notes"))
        );
        assert_eq!(read(r#"{"workspace_folder": ""}"#), None);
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
        // The directory tree switch written before it existed loads open
        // (the shipped default).
        assert!(loaded.tree_visible);
        // Settings written before the split direction existed load
        // horizontal.
        assert!(!loaded.split_vertical);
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
        // View overrides written before the list existed load empty too.
        assert!(loaded.document_view_overrides.is_empty());
    }

    #[test]
    fn legacy_settings_load_without_pane_visibility_fields() {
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
        // Files written before the pane switches existed show both panes.
        assert!(loaded.editor_visible);
        assert!(loaded.preview_visible);
        // A file that hides both is repaired at load time: the editor, the
        // primary surface, stays.
        std::fs::write(
            &path,
            r#"{
                "preview_side": "Right",
                "editor_visible": false,
                "preview_visible": false
            }"#,
        )
        .unwrap();
        let loaded = load(&path);
        assert!(loaded.editor_visible);
        assert!(!loaded.preview_visible);
    }

    #[test]
    fn sanitize_restores_the_editor_when_both_panes_are_hidden() {
        let s = Settings {
            editor_visible: false,
            preview_visible: false,
            ..Settings::default()
        };
        let sanitized = s.sanitized();
        assert!(sanitized.editor_visible);
        assert!(!sanitized.preview_visible);

        // A single hidden pane is left alone.
        let s = Settings {
            editor_visible: true,
            preview_visible: false,
            ..Settings::default()
        };
        let sanitized = s.sanitized();
        assert!(sanitized.editor_visible);
        assert!(!sanitized.preview_visible);
    }

    #[test]
    fn push_recent_file_dedupes_and_moves_to_front() {
        let dir = tempdir().unwrap();
        let a = dir.path().join("a.typ");
        let b = dir.path().join("b.typ");
        let mut s = Settings::default();
        s.push_recent_file(&a);
        s.push_recent_file(&b);
        s.push_recent_file(&a);
        assert_eq!(s.recent_files, vec![a.clone(), b.clone()]);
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
        let dir = tempdir().unwrap();
        let mut s = Settings::default();
        for i in 0..(MAX_RECENT_FILES + 5) {
            s.push_recent_file(&dir.path().join(format!("doc-{i}.typ")));
        }
        assert_eq!(s.recent_files.len(), MAX_RECENT_FILES);
        // The newest entry survives; the oldest ones fell off the end.
        assert_eq!(
            s.recent_files[0],
            dir.path().join(format!("doc-{}.typ", MAX_RECENT_FILES + 4))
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

    fn override_at(path: &str, line_numbers: bool, soft_wrap: bool) -> DocumentViewOverride {
        DocumentViewOverride {
            path: PathBuf::from(path),
            line_numbers,
            soft_wrap,
        }
    }

    #[test]
    fn push_view_override_moves_updates_to_the_front() {
        let dir = tempdir().unwrap();
        let a = dir.path().join("a.typ");
        let b = dir.path().join("b.typ");
        let mut s = Settings::default();
        s.push_view_override(&a, false, true);
        s.push_view_override(&b, true, false);
        assert_eq!(
            s.view_override(&a),
            Some((false, true)),
            "both entries stay addressable"
        );
        // Re-recording a path refreshes its values and moves it to the front.
        s.push_view_override(&a, true, true);
        assert_eq!(s.document_view_overrides.len(), 2);
        assert_eq!(s.document_view_overrides[0].path, a);
        assert_eq!(
            s.document_view_overrides[0].line_numbers && s.document_view_overrides[0].soft_wrap,
            true
        );
        assert_eq!(
            s.document_view_overrides[1].path, b,
            "the touched entry is newer than the rest"
        );
    }

    #[test]
    fn push_view_override_caps_the_list() {
        let dir = tempdir().unwrap();
        let mut s = Settings::default();
        for i in 0..(MAX_VIEW_OVERRIDES + 5) {
            s.push_view_override(
                &dir.path().join(format!("doc-{i}.typ")),
                i % 2 == 0,
                i % 3 == 0,
            );
        }
        assert_eq!(s.document_view_overrides.len(), MAX_VIEW_OVERRIDES);
        // The newest entry survives at the front; the oldest fell off the end.
        let newest = dir
            .path()
            .join(format!("doc-{}.typ", MAX_VIEW_OVERRIDES + 4));
        assert_eq!(s.document_view_overrides[0].path, newest);
        let oldest = dir.path().join("doc-0.typ");
        assert!(
            !s.document_view_overrides
                .iter()
                .any(|entry| entry.path == oldest),
            "the oldest entry was evicted"
        );
    }

    #[test]
    fn view_override_lookup_matches_relative_spellings() {
        let mut s = Settings::default();
        s.push_view_override(Path::new("doc.typ"), false, true);
        // A relative path is stored absolute, like the recent files are, so
        // the same file looked up by its absolute spelling hits.
        let absolute = std::path::absolute("doc.typ").unwrap();
        assert_eq!(
            s.document_view_overrides[0].path, absolute,
            "the stored path is absolute"
        );
        assert_eq!(s.view_override(&absolute), Some((false, true)));
        // A different document has no remembered state.
        assert_eq!(s.view_override(Path::new("/tmp/other.typ")), None);
    }

    #[test]
    fn view_overrides_survive_a_settings_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut s = Settings::default();
        s.push_view_override(Path::new("/tmp/paper/main.typ"), false, true);
        s.push_view_override(Path::new("/tmp/草稿.typ"), true, false);
        save(&path, &s).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.document_view_overrides, s.document_view_overrides);
        assert_eq!(
            loaded.view_override(Path::new("/tmp/paper/main.typ")),
            Some((false, true))
        );
    }

    #[test]
    fn corrupt_override_entries_are_skipped_on_load() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let broken = dir.path().join("broken.typ");
        let extra = dir.path().join("extra.typ");
        let kept = dir.path().join("kept.typ");
        // One entry misses the switch fields, one holds wrong-typed values,
        // one carries an unknown field, and one is well-formed. Only the
        // well-formed and unknown-field entries survive, and the rest of the
        // settings file is still honored.
        let raw = format!(
            r#"{{
                "zoom": 1.5,
                "document_view_overrides": [
                    {{"path": {}}},
                    {{"path": 123, "line_numbers": true, "soft_wrap": true}},
                    {{"path": {}, "line_numbers": true, "soft_wrap": false, "note": "忽略"}},
                    {{"path": {}, "line_numbers": false, "soft_wrap": false}}
                ]
            }}"#,
            serde_json::to_string(&broken).unwrap(),
            serde_json::to_string(&extra).unwrap(),
            serde_json::to_string(&kept).unwrap(),
        );
        std::fs::write(&path, raw).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.zoom, 1.5, "the rest of the file is still honored");
        assert_eq!(loaded.document_view_overrides.len(), 2);
        assert_eq!(loaded.view_override(&kept), Some((false, false)));
        assert_eq!(
            loaded.view_override(&extra),
            Some((true, false)),
            "unknown fields inside an entry are ignored"
        );
        // Entries were lost, so the original is kept before the next save.
        assert!(backup_path(&path).is_file());
    }

    #[test]
    fn sanitize_dedupes_and_caps_view_overrides() {
        let s = Settings {
            document_view_overrides: vec![
                override_at("/tmp/a.typ", true, true),
                override_at("", true, true),
                override_at("/tmp/b.typ", false, true),
                override_at("/tmp/a.typ", false, false),
            ],
            ..Settings::default()
        };
        let sanitized = s.sanitized();
        // The first occurrence of a path wins, entries without a path drop.
        assert_eq!(
            sanitized.document_view_overrides,
            vec![
                override_at("/tmp/a.typ", true, true),
                override_at("/tmp/b.typ", false, true)
            ]
        );

        let mut many: Vec<DocumentViewOverride> = (0..MAX_VIEW_OVERRIDES + 3)
            .map(|i| override_at(&format!("/tmp/doc-{i}.typ"), true, true))
            .collect();
        many.reverse();
        let s = Settings {
            document_view_overrides: many,
            ..Settings::default()
        };
        assert_eq!(
            s.sanitized().document_view_overrides.len(),
            MAX_VIEW_OVERRIDES
        );
    }
}
