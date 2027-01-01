//! Icons bundled with the application and served through GPUI's asset source.
//!
//! The set is a hand-picked slice of Lucide (see `assets/icons/LICENSE-LUCIDE`
//! and `LICENSE-GPUI-KIT`): the icons the shell draws itself, plus the ones
//! gpui-component's widgets request by path -- some under names the shell
//! also uses ([`Lucide`]), the rest in `COMPONENT_TABLE`. Enabling the
//! `bundled` feature of gpui-kit-assets would embed the whole catalog, but it
//! also drags an HTTP client into a desktop app that never talks to the
//! network, so the files live here instead.
//!
//! A widget that asks for an icon the bundle lacks paints nothing and says
//! nothing: the window controls were blank on Windows and the status bar's
//! spinner everywhere, for as long as nobody looked. So in debug builds an
//! unbundled `icons/` request panics right here, which makes every UI test
//! that renders such a widget fail; release builds keep reporting a miss.
//! Widgets only one platform draws (the window controls) are pinned by the
//! explicit test below instead.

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
/// path, so they ride along without a [`Lucide`] variant. The window controls
/// are what `TitleBar` draws on Windows and Linux (macOS keeps the system's
/// traffic lights), the loader is `Spinner`'s default icon.
const COMPONENT_TABLE: &[(&str, &[u8])] = &[
    (
        "icons/window-minimize.svg",
        include_bytes!("../assets/icons/window-minimize.svg") as &'static [u8],
    ),
    (
        "icons/window-maximize.svg",
        include_bytes!("../assets/icons/window-maximize.svg") as &'static [u8],
    ),
    (
        "icons/window-restore.svg",
        include_bytes!("../assets/icons/window-restore.svg") as &'static [u8],
    ),
    (
        "icons/window-close.svg",
        include_bytes!("../assets/icons/window-close.svg") as &'static [u8],
    ),
    (
        "icons/loader.svg",
        include_bytes!("../assets/icons/loader.svg") as &'static [u8],
    ),
];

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
    FileText => "file-text.svg",
    Folder => "folder.svg",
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
    use gpui_component::IconName;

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
            assert!(bytes.starts_with(b"<svg"), "{path} should be an svg");
        }
    }

    #[test]
    fn unknown_paths_are_reported_as_missing() {
        assert!(Assets.load("does-not-exist.bin").unwrap().is_none());
        assert!(Assets.load("").unwrap().is_none());
    }

    /// The icons only another platform draws never pass through the UI
    /// tests on macOS, so they are pinned by name: the paths come from
    /// gpui-component itself, and a rename there follows along.
    #[test]
    fn title_bar_controls_and_spinner_icons_are_bundled() {
        use gpui_component::IconNamed as _;
        for icon in [
            IconName::WindowMinimize,
            IconName::WindowMaximize,
            IconName::WindowRestore,
            IconName::WindowClose,
            IconName::Loader,
        ] {
            let path = icon.path().to_string();
            let loaded = Assets
                .load(&path)
                .expect("asset lookup succeeds")
                .unwrap_or_else(|| panic!("{path} must be bundled"));
            // window-restore.svg opens with an XML declaration, so this is
            // a containment check rather than the prefix the Lucide set gets.
            assert!(
                loaded.windows(4).any(|window| window == b"<svg"),
                "{path} should be an svg"
            );
        }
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
