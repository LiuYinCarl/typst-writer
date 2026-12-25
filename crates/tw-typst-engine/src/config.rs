//! Engine configuration.

use std::ffi::OsString;
use std::path::PathBuf;

/// Configuration for [`crate::Engine`].
#[derive(Debug, Clone, PartialEq)]
pub struct EngineConfig {
    /// Render resolution in pixels per typographic point. The default of
    /// `2.0` corresponds to a 144 dpi preview.
    pub pixel_per_pt: f32,

    /// Directories scanned recursively for font files (`otf`, `ttf`, `ttc`).
    /// The default covers the standard system and per-user font locations for
    /// macOS, Windows and Linux/Unix. Files that fail to parse are counted and
    /// skipped, never fatal.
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

/// The default font search directories for the current platform.
fn default_font_dirs() -> Vec<PathBuf> {
    font_dirs_for(std::env::consts::OS, |key| std::env::var_os(key))
}

fn font_dirs_for(os: &str, lookup: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match os {
        "macos" => {
            dirs.push(PathBuf::from("/System/Library/Fonts"));
            dirs.push(PathBuf::from("/System/Library/Fonts/Supplemental"));
            dirs.push(PathBuf::from("/Library/Fonts"));
            if let Some(home) = lookup("HOME") {
                push_unique(&mut dirs, PathBuf::from(home).join("Library/Fonts"));
            }
        }
        "windows" => {
            if let Some(windir) = lookup("WINDIR").or_else(|| lookup("SystemRoot")) {
                push_unique(&mut dirs, PathBuf::from(windir).join("Fonts"));
            }
            if let Some(local) = lookup("LOCALAPPDATA") {
                push_unique(
                    &mut dirs,
                    PathBuf::from(local)
                        .join("Microsoft")
                        .join("Windows")
                        .join("Fonts"),
                );
            }
        }
        _ => {
            dirs.push(PathBuf::from("/usr/share/fonts"));
            dirs.push(PathBuf::from("/usr/local/share/fonts"));
            if let Some(data) = lookup("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| lookup("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            {
                push_unique(&mut dirs, data.join("fonts"));
            }
            if let Some(home) = lookup("HOME") {
                push_unique(&mut dirs, PathBuf::from(home).join(".fonts"));
            }
        }
    }
    dirs
}

/// Standard Typst package storage locations (local installs first, then the
/// download cache), matching `typst-kit`'s `dirs`-based resolution.
fn default_package_cache_dirs() -> Vec<PathBuf> {
    package_cache_dirs_for(std::env::consts::OS, |key| std::env::var_os(key))
}

fn package_cache_dirs_for(os: &str, lookup: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match os {
        "macos" => {
            if let Some(home) = lookup("HOME") {
                let home = PathBuf::from(home);
                dirs.push(
                    home.join("Library")
                        .join("Application Support")
                        .join("typst")
                        .join("packages"),
                );
                dirs.push(
                    home.join("Library")
                        .join("Caches")
                        .join("typst")
                        .join("packages"),
                );
            }
        }
        "windows" => {
            if let Some(data) = lookup("APPDATA") {
                dirs.push(PathBuf::from(data).join("typst").join("packages"));
            }
            if let Some(cache) = lookup("LOCALAPPDATA") {
                dirs.push(PathBuf::from(cache).join("typst").join("packages"));
            }
        }
        _ => {
            if let Some(data) = lookup("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| lookup("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            {
                dirs.push(data.join("typst").join("packages"));
            }
            if let Some(cache) = lookup("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| lookup("HOME").map(|home| PathBuf::from(home).join(".cache")))
            {
                dirs.push(cache.join("typst").join("packages"));
            }
        }
    }
    dirs
}

fn push_unique(dirs: &mut Vec<PathBuf>, path: PathBuf) {
    if !dirs.contains(&path) {
        dirs.push(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn font_dirs_cover_macos_windows_and_linux_locations() {
        let mac = font_dirs_for("macos", env(&[("HOME", "/Users/me")]));
        assert!(mac.contains(&PathBuf::from("/System/Library/Fonts")));
        assert!(mac.contains(&PathBuf::from("/Users/me/Library/Fonts")));

        let windows = font_dirs_for(
            "windows",
            env(&[
                ("WINDIR", "C:/Windows"),
                ("LOCALAPPDATA", "C:/Users/me/AppData/Local"),
            ]),
        );
        assert!(windows.contains(&PathBuf::from("C:/Windows").join("Fonts")));
        assert!(
            windows.contains(
                &PathBuf::from("C:/Users/me/AppData/Local")
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts")
            )
        );

        // Linux: the two system directories come first, then the per-user
        // ones; without a home the list is still not empty.
        let linux = font_dirs_for(
            "linux",
            env(&[("XDG_DATA_HOME", "/home/me/.data"), ("HOME", "/home/me")]),
        );
        assert_eq!(
            linux,
            vec![
                PathBuf::from("/usr/share/fonts"),
                PathBuf::from("/usr/local/share/fonts"),
                PathBuf::from("/home/me/.data/fonts"),
                PathBuf::from("/home/me/.fonts"),
            ]
        );
        assert_eq!(
            font_dirs_for("linux", env(&[])),
            vec![
                PathBuf::from("/usr/share/fonts"),
                PathBuf::from("/usr/local/share/fonts"),
            ],
            "no home: only the system directories"
        );
    }

    #[test]
    fn package_dirs_match_each_platform_standard() {
        let mac = package_cache_dirs_for("macos", env(&[("HOME", "/Users/me")]));
        assert_eq!(
            mac,
            vec![
                PathBuf::from("/Users/me/Library/Application Support/typst/packages"),
                PathBuf::from("/Users/me/Library/Caches/typst/packages"),
            ]
        );

        let windows = package_cache_dirs_for(
            "windows",
            env(&[
                ("APPDATA", "C:/Users/me/AppData/Roaming"),
                ("LOCALAPPDATA", "C:/Users/me/AppData/Local"),
            ]),
        );
        assert_eq!(
            windows,
            vec![
                PathBuf::from("C:/Users/me/AppData/Roaming/typst/packages"),
                PathBuf::from("C:/Users/me/AppData/Local/typst/packages"),
            ]
        );

        let linux = package_cache_dirs_for(
            "linux",
            env(&[("XDG_DATA_HOME", "/data"), ("XDG_CACHE_HOME", "/cache")]),
        );
        assert_eq!(
            linux,
            vec![
                PathBuf::from("/data/typst/packages"),
                PathBuf::from("/cache/typst/packages"),
            ]
        );
    }

    #[test]
    fn package_dirs_fall_back_to_home_on_linux() {
        assert_eq!(
            package_cache_dirs_for("linux", env(&[("HOME", "/home/me")])),
            vec![
                PathBuf::from("/home/me/.local/share/typst/packages"),
                PathBuf::from("/home/me/.cache/typst/packages"),
            ]
        );
    }
}
