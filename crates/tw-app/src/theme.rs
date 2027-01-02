//! The bundled warm theme pair and its application.
//!
//! The stock gpui-component defaults are cool neutral grays with a pure
//! black dark mode. This module registers the bundled warm pair -- a cream
//! paper light theme and an amber-charcoal dark theme -- and makes
//! [`apply`] the single funnel every appearance switch goes through, from
//! startup and the `TW_THEME` override to the view menu commands:
//! [`install`] runs once after `gpui_component::init`, and each `apply`
//! makes the pair both per-mode configs before the mode is loaded from
//! them, so every window repaints in the warm palette.

use std::rc::Rc;

use gpui::{App, Global};
use gpui_component::theme::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};

use crate::settings::ThemeModeSetting;

const WARM_THEMES: &str = include_str!("../assets/themes/warm.json");
const LIGHT_NAME: &str = "暖昼";
const DARK_NAME: &str = "暖夜";

/// The bundled pair, kept alive for the lifetime of the app so every
/// appearance switch can swap it back in.
struct WarmThemes {
    light: Rc<ThemeConfig>,
    dark: Rc<ThemeConfig>,
}

impl Global for WarmThemes {}

/// Parse and register the bundled pair, both with the theme registry (so
/// the pair's names resolve like any other theme) and as the global
/// [`WarmThemes`] that [`apply`] reads. Call once during app startup, right
/// after `gpui_component::init` has created the theme layer.
pub fn install(cx: &mut App) {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(WARM_THEMES)
        .expect("bundled warm themes must parse");
    let registry = ThemeRegistry::global(cx);
    let light = registry.themes().get(LIGHT_NAME).cloned();
    let dark = registry.themes().get(DARK_NAME).cloned();
    let (Some(light), Some(dark)) = (light, dark) else {
        panic!("bundled themes {LIGHT_NAME} and {DARK_NAME} must be registered");
    };
    cx.set_global(WarmThemes { light, dark });
}

/// The appearance to start in. `TW_THEME=dark|light` overrides everything
/// (for screenshots and theme debugging); any other value is no override
/// and restores `saved`; unset restores `saved` as well, the preference the
/// user picked in the view menu. An invalid override must not silently
/// replace a saved Light/Dark choice with `System`.
pub(crate) fn startup_preference(
    env_theme: Option<&str>,
    saved: ThemeModeSetting,
) -> ThemeModeSetting {
    match env_theme {
        Some("dark") => ThemeModeSetting::Dark,
        Some("light") => ThemeModeSetting::Light,
        Some(_) => saved,
        None => saved,
    }
}

/// Bring the theme layer up the way the app starts: once
/// `gpui_component::init` has created it, install the warm pair and apply
/// the appearance the launch asks for. `env_theme` is `TW_THEME`
/// (see [`startup_preference`]); `saved` is the preference the user picked
/// in the view menu, which the workspace persists into the settings.
pub fn init(env_theme: Option<&str>, saved: ThemeModeSetting, cx: &mut App) {
    install(cx);
    apply(startup_preference(env_theme, saved), cx);
}

/// Apply an appearance preference in the warm pair. The pair is swapped in
/// as both per-mode configs first; the mode load that follows (the system
/// appearance included) then reads its colors from the pair. The reverse
/// order would paint the stock theme once and only turn warm the next time
/// around, because a swap alone reloads nothing.
pub fn apply(preference: ThemeModeSetting, cx: &mut App) {
    let pair = cx.global::<WarmThemes>();
    let (light, dark) = (pair.light.clone(), pair.dark.clone());
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    match preference {
        ThemeModeSetting::System => Theme::sync_system_appearance(None, cx),
        ThemeModeSetting::Light => Theme::change(ThemeMode::Light, None, cx),
        ThemeModeSetting::Dark => Theme::change(ThemeMode::Dark, None, cx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    /// The `Hsla` a theme file's `#rrggbb` stands for.
    fn warm(hex: u32) -> gpui::Hsla {
        gpui::rgb(hex).into()
    }

    fn background(cx: &App) -> gpui::Hsla {
        Theme::global(cx).colors.background
    }

    /// The startup entry on a fresh theme layer: `TW_THEME` wins over the
    /// saved preference, and without it the saved one is restored -- each
    /// time painting the warm pair, so the very first frame is already warm.
    #[gpui::test]
    fn startup_applies_the_launch_appearance_in_the_pair(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        for (env_theme, saved, expected) in [
            (Some("dark"), ThemeModeSetting::Light, warm(0x262220)),
            (Some("light"), ThemeModeSetting::Dark, warm(0xfaf6ea)),
            (None, ThemeModeSetting::Dark, warm(0x262220)),
            (None, ThemeModeSetting::Light, warm(0xfaf6ea)),
        ] {
            cx.update(|cx| {
                init(env_theme, saved, cx);
                assert_eq!(
                    background(cx),
                    expected,
                    "{env_theme:?} over the saved {saved:?}"
                );
            });
        }
    }

    /// The pair must actually project onto the global theme: dark resolves
    /// to the amber-charcoal background, light to the cream paper, and the
    /// switch works both ways, repeatedly (the projection is what every
    /// surface paints).
    #[gpui::test]
    fn warm_pair_projects_warm_backgrounds_for_both_modes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx);
        });
        for (preference, expected) in [
            (ThemeModeSetting::Dark, warm(0x262220)),
            (ThemeModeSetting::Light, warm(0xfaf6ea)),
            (ThemeModeSetting::Dark, warm(0x262220)),
            (ThemeModeSetting::Light, warm(0xfaf6ea)),
        ] {
            cx.update(|cx| {
                apply(preference, cx);
                assert_eq!(
                    background(cx),
                    expected,
                    "{preference:?} must paint the warm background"
                );
            });
        }
    }

    /// An appearance switch that lands on the mode already current must
    /// still repaint in the pair: the startup path applies right after
    /// `gpui_component::init` loaded the stock light theme, without a mode
    /// change in between.
    #[gpui::test]
    fn apply_repaints_the_current_mode_in_the_pair(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            assert_eq!(Theme::global(cx).mode, ThemeMode::Light, "init loads light");
            install(cx);
            apply(ThemeModeSetting::Light, cx);
            assert_eq!(
                background(cx),
                warm(0xfaf6ea),
                "light must turn warm without a mode change"
            );
        });
    }

    /// The editor surface must follow the pair. gpui-component's stock
    /// highlight themes paint `#ffffff` (light) and `#0a0a0a` (dark), and a
    /// theme file without a `highlight` section keeps those verbatim -- which
    /// is exactly what the editor showed against the warm chrome. The warm
    /// pair ships its own editor surface colors, so both modes resolve to the
    /// warm paper / charcoal here.
    #[gpui::test]
    fn editor_surface_follows_the_warm_pair(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx);
            apply(ThemeModeSetting::Light, cx);
            assert_eq!(
                Theme::global(cx).highlight_theme.style.editor_background,
                Some(warm(0xfbf8ee)),
                "light editor surface must be the warm paper, not the stock white"
            );
            apply(ThemeModeSetting::Dark, cx);
            assert_eq!(
                Theme::global(cx).highlight_theme.style.editor_background,
                Some(warm(0x262220)),
                "dark editor surface must be the warm charcoal, not the stock near-black"
            );
        });
    }

    #[test]
    fn startup_preference_env_override_beats_the_saved_choice() {
        let saved = ThemeModeSetting::Dark;
        assert_eq!(
            startup_preference(Some("dark"), saved),
            ThemeModeSetting::Dark
        );
        assert_eq!(
            startup_preference(Some("light"), saved),
            ThemeModeSetting::Light
        );
        assert_eq!(
            startup_preference(Some("sepia"), saved),
            saved,
            "an unrecognized value is no override: the saved choice stays"
        );
        assert_eq!(
            startup_preference(Some(""), ThemeModeSetting::Light),
            ThemeModeSetting::Light,
            "an empty value is not a valid override either"
        );
        assert_eq!(startup_preference(None, saved), saved);
    }
}
