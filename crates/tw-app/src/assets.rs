//! Icons bundled with the application and served through GPUI's asset source.
//!
//! The set is a hand-picked slice of Lucide (see `assets/icons/LICENSE-LUCIDE`
//! and `LICENSE-GPUI-KIT`): the icons the shell draws itself ([`Lucide`]),
//! plus every icon gpui-component's own code may request by path
//! (`COMPONENT_TABLE`). Enabling the `bundled` feature of gpui-kit-assets
//! would embed the whole catalog, but it also drags an HTTP client into a
//! desktop app that never talks to the network, so the files live here instead.
//!
//! A widget that asks for an icon the bundle lacks paints nothing and says
//! nothing: the window controls were blank on Windows and the status bar's
//! spinner everywhere, for as long as nobody looked. Two guards keep the
//! table honest:
//!
//! - a test reads the compiled gpui-component sources and checks that every
//!   icon they name is bundled, so a rename or a new widget upstream fails
//!   the gate rather than blanking a widget;
//! - in debug builds an unbundled `icons/` request panics right here instead
//!   of painting nothing. (Headless UI tests never reach it: GPUI's test
//!   app has its own empty asset source, which is why the scan above exists.)
//!   Release builds keep reporting a plain miss.

use std::borrow::Cow;

use gpui::{AnyElement, AssetSource, Result, SharedString, svg};

macro_rules! lucide_icons {
    ($($variant:ident => $file:literal),* $(,)?) => {
        /// A bundled Lucide icon.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Lucide {
            $($variant,)*
        }

        impl Lucide {
            /// Every bundled icon with its asset path.
            pub const ALL: &'static [(Lucide, &'static str)] = &[$((Lucide::$variant, concat!("icons/", $file))),*];

            /// The asset path of this icon.
            pub const fn path(self) -> &'static str {
                match self {
                    $(Lucide::$variant => concat!("icons/", $file),)*
                }
            }

            /// A GPUI svg element; it takes its size and color from the text
            /// style around it.
            pub fn svg(self) -> gpui::Svg {
                svg().path(self.path())
            }

            /// The icon as a gpui-component `Icon`.
            pub fn icon(self) -> gpui_component::Icon {
                gpui_component::Icon::default().path(self.path())
            }

            /// The icon as an element, sized by the surrounding text.
            pub fn element(self) -> AnyElement {
                self.icon().into()
            }
        }

        impl From<Lucide> for gpui_component::Icon {
            fn from(icon: Lucide) -> Self {
                icon.icon()
            }
        }

        impl From<Lucide> for AnyElement {
            fn from(icon: Lucide) -> Self {
                icon.element()
            }
        }

        const TABLE: &'static [(&'static str, &[u8])] = &[
            $((concat!("icons/", $file), include_bytes!(concat!("../assets/icons/", $file)) as &'static [u8])),*
        ];
    };
}

/// Icons no shell code names: gpui-component's own widgets request them by
/// path, so they ride along without a [`Lucide`] variant -- every icon the
/// library names, whether or not the shell draws that widget today, so that
/// adopting one later cannot blank it. The `every_icon_the_component_library
/// _requests_is_bundled` test holds this list to the library's sources.
macro_rules! component_icons {
    ($($file:literal),* $(,)?) => {
        const COMPONENT_TABLE: &[(&str, &[u8])] = &[
            $((concat!("icons/", $file), include_bytes!(concat!("../assets/icons/", $file)) as &'static [u8])),*
        ];
    };
}

component_icons! {
    "arrow-down.svg",
    "arrow-up.svg",
    "ban.svg",
    "calendar.svg",
    "chevron-up.svg",
    "chevrons-up-down.svg",
    "delete.svg",
    "ellipsis.svg",
    "external-link.svg",
    "github.svg",
    "inbox.svg",
    "inspector.svg",
    "loader.svg",
    "maximize.svg",
    "mic.svg",
    "minimize.svg",
    "panel-bottom-open.svg",
    "panel-bottom.svg",
    "panel-left.svg",
    "panel-right.svg",
    "sort-ascending.svg",
    "sort-descending.svg",
    "square.svg",
    "user.svg",
}

/// Every bundled asset, by path.
fn all_assets() -> impl Iterator<Item = &'static (&'static str, &'static [u8])> {
    TABLE.iter().chain(COMPONENT_TABLE)
}

lucide_icons! {
    // Drawn by the shell.
    Asterisk => "asterisk.svg",
    CaseSensitive => "case-sensitive.svg",
    Check => "check.svg",
    CircleAlert => "circle-alert.svg",
    CircleCheck => "circle-check.svg",
    CircleX => "circle-x.svg",
    Clock => "clock.svg",
    FileDown => "file-down.svg",
    FilePlus => "file-plus.svg",
    FileText => "file-text.svg",
    Folder => "folder.svg",
    FolderPlus => "folder-plus.svg",
    FolderTree => "folder-tree.svg",
    Info => "info.svg",
    Minus => "minus.svg",
    PanelLeftClose => "panel-left-close.svg",
    PanelLeftOpen => "panel-left-open.svg",
    PanelRightClose => "panel-right-close.svg",
    PanelRightOpen => "panel-right-open.svg",
    Pin => "pin.svg",
    PinOff => "pin-off.svg",
    Plus => "plus.svg",
    RefreshCw => "refresh-cw.svg",
    Search => "search.svg",
    Sigma => "sigma.svg",
    SquareRadical => "square-radical.svg",
    Star => "star.svg",
    StarFill => "star-fill.svg",
    TriangleAlert => "triangle-alert.svg",
    WindowClose => "window-close.svg",
    WindowMaximize => "window-maximize.svg",
    WindowMinimize => "window-minimize.svg",
    WindowRestore => "window-restore.svg",
    X => "x.svg",
    // Requested by path from gpui-component's input widgets (find bar,
    // fold markers, clear buttons).
    ChevronDown => "chevron-down.svg",
    ChevronLeft => "chevron-left.svg",
    ChevronRight => "chevron-right.svg",
    Close => "close.svg",
    Copy => "copy.svg",
    Eye => "eye.svg",
    EyeOff => "eye-off.svg",
    File => "file.svg",
    Replace => "replace.svg",
    WholeWord => "whole-word.svg",
    // Drawn by the format ribbon (see ribbon.rs).
    AlignCenter => "align-center.svg",
    AlignLeft => "align-left.svg",
    AlignRight => "align-right.svg",
    Bold => "bold.svg",
    BookOpen => "book-open.svg",
    CodeXml => "code-xml.svg",
    Eraser => "eraser.svg",
    FunctionSquare => "function-square.svg",
    Heading1 => "heading-1.svg",
    Heading2 => "heading-2.svg",
    Image => "image.svg",
    Italic => "italic.svg",
    Link => "link.svg",
    List => "list.svg",
    ListOrdered => "list-ordered.svg",
    Palette => "palette.svg",
    Strikethrough => "strikethrough.svg",
    Table => "table.svg",
    TextQuote => "text-quote.svg",
    Underline => "underline.svg",
}

/// Asset source that answers with the bundled [`Lucide`] icons.
#[derive(Debug, Default, Clone, Copy)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let found = all_assets()
            .find(|(asset, _)| *asset == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes));
        //
        // Not reached by the headless UI tests (see the module docs); it is
        // what a debug run of the app sees instead of a blank widget.
        debug_assert!(
            found.is_some() || !path.starts_with("icons/"),
            "icon asset not bundled: {path} (add it to crates/tw-app/src/assets.rs)"
        );
        Ok(found)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(all_assets()
            .filter(|(asset, _)| asset.starts_with(path))
            .map(|(asset, _)| SharedString::new(*asset))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn every_icon_lists_a_distinct_embedded_asset() {
        let mut paths: Vec<_> = Lucide::ALL.iter().map(|(_, path)| *path).collect();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), Lucide::ALL.len(), "icon paths must be unique");

        for (icon, path) in Lucide::ALL {
            assert_eq!(icon.path(), *path);
            let loaded = Assets.load(path).expect("asset lookup succeeds");
            let bytes = loaded.expect("every declared icon has an asset");
            let text = std::str::from_utf8(&bytes).expect("svg source is utf-8");
            // Some icons carry an XML prolog before the root element.
            let body = if let Some(rest) = text.strip_prefix("<?xml") {
                rest.split_once("?>")
                    .map_or(rest, |(_, after)| after.trim_start())
            } else {
                text
            };
            assert!(body.starts_with("<svg"), "{path} should be an svg");
        }
    }

    #[test]
    fn unknown_paths_are_reported_as_missing() {
        assert!(Assets.load("does-not-exist.bin").unwrap().is_none());
        assert!(Assets.load("").unwrap().is_none());
    }

    /// Icons gpui-component names but does not ship in its own default
    /// bundle either: its settings page asks for `Undo2`, a file the crate
    /// has never carried. Nothing to copy, so the scan lets it pass.
    const KNOWN_UPSTREAM_GAPS: &[&str] = &["icons/undo2.svg"];

    /// Every icon gpui-component's own code may request, read off its
    /// sources at test time, so the bundle follows a rename or a new widget
    /// without anyone remembering to update a list here. The library only
    /// names icons as `IconName::Variant` constants, each resolving to
    /// `icons/<kebab-case variant>.svg`.
    #[test]
    fn every_icon_the_component_library_requests_is_bundled() {
        let requested = component_icon_requests();
        assert!(
            requested.len() > 40,
            "the scan must find the library's requests, got {requested:?}"
        );
        for path in &requested {
            if KNOWN_UPSTREAM_GAPS.contains(&path.as_str()) {
                continue;
            }
            assert!(
                Assets.load(path).unwrap().is_some(),
                "{path} is requested by gpui-component but not bundled; copy it \
                 from gpui-kit-assets into crates/tw-app/assets/icons and list it \
                 in COMPONENT_TABLE"
            );
        }
        // The probe is not vacuous: a name the library uses and the bundle
        // had been missing (the window controls, the spinner) is in the scan.
        for path in [
            "icons/window-minimize.svg",
            "icons/window-close.svg",
            "icons/loader.svg",
        ] {
            assert!(requested.contains(path), "{path} must be in the scan");
        }
    }

    /// Paths of every icon named as `IconName::Variant` anywhere in the
    /// compiled gpui-component sources, located through `cargo metadata` so
    /// registry, path and git dependencies all resolve.
    fn component_icon_requests() -> BTreeSet<String> {
        // `--filter-platform` limits resolution to the platform the test
        // runs on: the offline flag makes metadata refuse to download
        // anything, and unfiltered resolution needs every other platform's
        // dependencies on disk (the macOS gate never builds them), so a
        // fresh runner fails on a Windows-only crate. The component's
        // source path appears either way.
        let host = Command::new("rustc")
            .args(["--version", "--verbose"])
            .output()
            .expect("rustc runs");
        let host = String::from_utf8_lossy(&host.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .expect("rustc prints its host triple")
            .trim()
            .to_string();
        let output = Command::new(env!("CARGO"))
            .args([
                "metadata",
                "--format-version",
                "1",
                "--offline",
                "--filter-platform",
                &host,
                "--manifest-path",
            ])
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
            .output()
            .expect("cargo metadata runs");
        assert!(
            output.status.success(),
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let metadata: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("cargo metadata prints JSON");
        let manifest_path = metadata["packages"]
            .as_array()
            .expect("packages array")
            .iter()
            .find(|package| package["name"] == "gpui-component")
            .expect("gpui-component is a dependency")["manifest_path"]
            .as_str()
            .expect("manifest path");
        let sources = Path::new(manifest_path)
            .parent()
            .expect("manifest directory")
            .join("src");
        let mut requests = BTreeSet::new();
        collect_icon_requests(&sources, &mut requests);
        requests
    }

    fn collect_icon_requests(dir: &Path, requests: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).expect("readable source directory") {
            let path = entry.expect("readable directory entry").path();
            if path.is_dir() {
                collect_icon_requests(&path, requests);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let source = std::fs::read_to_string(&path).expect("readable source file");
                for after in source.split("IconName::").skip(1) {
                    let variant: String = after
                        .chars()
                        .take_while(char::is_ascii_alphanumeric)
                        .collect();
                    // Associated items and trait paths start lowercase
                    // (`IconName::path`); constants are PascalCase.
                    if variant.starts_with(|first: char| first.is_ascii_uppercase()) {
                        requests.insert(format!("icons/{}.svg", kebab_case(&variant)));
                    }
                }
            }
        }
    }

    /// The variant-to-file rule of gpui-kit-assets' build script: each
    /// uppercase letter starts a new dash-separated word.
    fn kebab_case(variant: &str) -> String {
        let mut kebab = String::with_capacity(variant.len() + 4);
        for (index, ch) in variant.chars().enumerate() {
            if index > 0 && ch.is_ascii_uppercase() {
                kebab.push('-');
            }
            kebab.push(ch.to_ascii_lowercase());
        }
        kebab
    }

    /// The guard that turns a silent blank into a failing test: a debug
    /// build refuses to serve nothing for an icon.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "icon asset not bundled: icons/does-not-exist.svg")]
    fn an_unbundled_icon_request_fails_loudly_in_debug() {
        let _ = Assets.load("icons/does-not-exist.svg");
    }

    /// Release builds keep the plain miss report; the guard is debug-only.
    #[cfg(not(debug_assertions))]
    #[test]
    fn an_unbundled_icon_is_a_plain_miss_in_release() {
        assert!(Assets.load("icons/does-not-exist.svg").unwrap().is_none());
    }

    #[test]
    fn list_filters_by_prefix() {
        let icons = Assets.list("icons/").unwrap();
        assert_eq!(icons.len(), Lucide::ALL.len() + COMPONENT_TABLE.len());
        assert!(Assets.list("fonts/").unwrap().is_empty());
        let circles = Assets.list("icons/circle-").unwrap();
        assert_eq!(circles.len(), 3);
    }
}
