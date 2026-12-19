//! The bundled warm theme pair and its application.
//!
//! The stock gpui-component defaults are cool neutral grays with a pure
//! black dark mode. This module registers the bundled warm pair — a cream
//! paper light theme and an amber-charcoal dark theme — and makes
//! [`apply`] the single funnel every theme switch goes through: after the
//! mode loads its registered theme, the warm pair is swapped in as the
//! per-mode configs, which the theme layer detects and re-projects onto
//! every window.

use std::rc::Rc;

use gpui::{App, Global};
use gpui_component::theme::{Theme, ThemeConfig, ThemeMode, ThemeRegistry};

use crate::settings::ThemeModeSetting;

const WARM_THEMES: &str = include_str!("../assets/themes/warm.json");
const LIGHT_NAME: &str = "暖昼";
const DARK_NAME: &str = "暖夜";

/// The bundled pair, kept alive for the lifetime of the app so every
/// `Theme::change` can be followed by swapping the pair back in.
struct WarmThemes {
    light: Rc<ThemeConfig>,
    dark: Rc<ThemeConfig>,
}

impl Global for WarmThemes {}

/// Parse and register the bundled pair with the theme registry, and stash
/// the parsed configs globally. Call once during app startup, after
/// `gpui_component::init`.
pub fn install(cx: &mut App) {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(WARM_THEMES)
        .expect("bundled warm themes must parse");
    let themes = ThemeRegistry::global(cx).themes().clone();
    let light = themes
        .get(LIGHT_NAME)
        .unwrap_or_else(|| panic!("bundled theme {LIGHT_NAME} must be registered"))
        .clone();
    let dark = themes
        .get(DARK_NAME)
        .unwrap_or_else(|| panic!("bundled theme {DARK_NAME} must be registered"))
        .clone();
    cx.set_global(WarmThemes { light, dark });
}

/// Apply an appearance preference: load the registered theme for the mode
/// (so `TW_THEME` and system switches keep working), then swap in the warm
/// pair as both per-mode configs. The theme layer re-projects the swap onto
/// every window.
pub fn apply(preference: ThemeModeSetting, cx: &mut App) {
    match preference {
        ThemeModeSetting::System => Theme::sync_system_appearance(None, cx),
        ThemeModeSetting::Light => Theme::change(ThemeMode::Light, None, cx),
        ThemeModeSetting::Dark => Theme::change(ThemeMode::Dark, None, cx),
    }
    let pair = cx.global::<WarmThemes>();
    let (light, dark) = (pair.light.clone(), pair.dark.clone());
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    /// The pair must actually project onto the global theme: dark resolves
    /// to the amber-charcoal background, light to the cream paper, and the
    /// swap works both ways (the projection is what every surface paints).
    #[gpui::test]
    fn warm_pair_projects_warm_backgrounds_for_both_modes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx);
            apply(ThemeModeSetting::Dark, cx);
            let background = gpui_component::theme::Theme::global(cx)
                .colors
                .background;
            assert_eq!(
                background,
                gpui::Rgba::from_hex("#262220").into(),
                "dark mode must paint the warm charcoal, not pure black"
            );
        });
        cx.update(|cx| {
            apply(ThemeModeSetting::Light, cx);
            let background = gpui_component::theme::Theme::global(cx)
                .colors
                .background;
            assert_eq!(
                background,
                gpui::Rgba::from_hex("#faf6ea").into(),
                "light mode must paint the cream paper"
            );
        });
    }
}
