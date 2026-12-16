//! Engine configuration.

use std::path::PathBuf;

/// Configuration for [`crate::Engine`].
#[derive(Debug, Clone, PartialEq)]
pub struct EngineConfig {
    /// Render resolution in pixels per typographic point. The default of
    /// `2.0` corresponds to a 144 dpi preview.
    pub pixel_per_pt: f32,

    /// Directories scanned recursively for font files (`otf`, `ttf`, `ttc`).
    /// The default covers the macOS system font locations. Files that fail to
    /// parse are counted and skipped, never fatal.
    pub font_dirs: Vec<PathBuf>,

    /// Disk root against which non-main file requests (`#include`, `#read`,
    /// images, ...) are resolved. When `None`, every such request is reported
    /// as not found; the main source is always provided by
    /// [`crate::Engine::submit`] and never touches disk.
    pub root_dir: Option<PathBuf>,

    /// Package cache roots searched (in order) when a document imports
    /// `@preview/...` packages. The layout matches the standard Typst
    /// package storage: `<dir>/<namespace>/<name>/<version>/...`. The
    /// engine never downloads packages itself; the companion tinymist
    /// process populates this cache when it compiles the same document.
    pub package_cache_dirs: Vec<PathBuf>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            pixel_per_pt: 2.0,
            font_dirs: default_font_dirs(),
            root_dir: None,
            package_cache_dirs: default_package_cache_dirs(),
        }
    }
}

/// The default font search directories on macOS (and the extra per-user
/// directory). On other platforms the list is empty; users can still supply
/// their own directories.
fn default_font_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut dirs = vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/System/Library/Fonts/Supplemental"),
            PathBuf::from("/Library/Fonts"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
        dirs
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Standard Typst package storage locations (local installs first, then the
/// download cache), derived from `$HOME`. Empty when `$HOME` is unset.
fn default_package_cache_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    #[cfg(target_os = "macos")]
    {
        vec![
            home.join("Library/Application Support/typst/packages"),
            home.join("Library/Caches/typst/packages"),
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        vec![
            home.join(".local/share/typst/packages"),
            home.join(".cache/typst/packages"),
        ]
    }
}
