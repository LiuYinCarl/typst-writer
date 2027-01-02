//! Text color palette overlay: a centered card for coloring the selection
//! with a predefined named Typst color, a custom hex value, one of the
//! recently used colors, or removing the color wrap entirely.
//!
//! The caller constructs it with [`ColorPaletteOverlay::new`], keeps it in an
//! `Entity` and reacts to the apply/cancel callbacks; the workspace mounts it
//! the same way as the template picker. The named colors are hard-coded
//! identifiers verified against the typst sources (see [`NAMED_COLORS`]), so
//! inserting one never needs runtime reflection.

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, hsla, prelude::FluentBuilder as _,
    px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputState};
use gpui_component::{ActiveTheme, Sizable as _, box_shadow, h_flex, v_flex};

use crate::assets::Lucide;
use crate::controls::SMALL_TEXT;

/// Width of the palette card, in logical pixels.
const PALETTE_WIDTH: f32 = 420.0;
/// Height fraction of the window the card may occupy before its body scrolls.
const PALETTE_MAX_HEIGHT: f32 = 0.8;
/// Named-color tiles per grid row.
const GRID_COLUMNS: usize = 6;
/// Size of one color swatch box.
const SWATCH_SIZE: f32 = 28.0;

/// Typst predefined named colors offered in the palette, as `(name, hex)`
/// pairs.
///
/// Verified against typst 0.15.1 sources: the constants `BLACK`, `GRAY`,
/// `SILVER`, `WHITE`, `NAVY`, `BLUE`, `AQUA`, `TEAL`, `EASTERN`, `PURPLE`,
/// `FUCHSIA`, `MAROON`, `RED`, `ORANGE`, `YELLOW`, `OLIVE`, `GREEN`, `LIME`
/// are defined in `typst-library-0.15.1/src/visualize/color.rs` (`#[scope]
/// impl Color`, lines 290-328) and registered as bare global identifiers in
/// `typst-library-0.15.1/src/lib.rs` lines 359-376 (`global.define("black",
/// Color::BLACK)` and so on). Each hex below is the sRGB conversion of the
/// same constant, so a swatch previews exactly what the named color renders.
/// Twelve of the eighteen names are listed here to keep the grid compact;
/// everything not listed still works when typed as a hex value.
pub(crate) const NAMED_COLORS: &[(&str, &str)] = &[
    ("black", "#000000"),
    ("gray", "#aaaaaa"),
    ("silver", "#dddddd"),
    ("white", "#ffffff"),
    ("red", "#ff4136"),
    ("orange", "#ff851b"),
    ("yellow", "#ffdc00"),
    ("olive", "#3d9970"),
    ("green", "#2ecc40"),
    ("teal", "#39cccc"),
    ("blue", "#0074d9"),
    ("purple", "#b10dc9"),
];

/// What the palette tells the outside world when the user picks an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorChoice {
    /// A predefined Typst color name such as `red`, inserted verbatim.
    Named(&'static str),
    /// A hex color already normalized by [`normalize_hex`].
    Hex(String),
    /// Remove the color wrap from the selection.
    Clear,
}

/// Normalize a user-supplied hex color: trim it, accept an optional leading
/// `#`, lowercase it, validate 3 or 6 hex digits and expand the 3-digit form.
/// Returns the canonical `#rrggbb` form, or `None` for anything invalid.
pub fn normalize_hex(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let lowered = digits.to_ascii_lowercase();
    match lowered.len() {
        6 => Some(format!("#{lowered}")),
        3 => {
            let expanded: String = lowered.chars().flat_map(|c| [c, c]).collect();
            Some(format!("#{expanded}"))
        }
        _ => None,
    }
}

/// The palette hex behind a Typst named color, or `None` when the name is not
/// in [`NAMED_COLORS`].
pub(crate) fn named_hex(name: &str) -> Option<&'static str> {
    NAMED_COLORS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, hex)| *hex)
}

/// Parse a `#rrggbb` (or bare `rrggbb`) string into a GPUI color for swatch
/// backgrounds, or `None` when it is not a 6-digit hex value.
fn swatch_color(hex: &str) -> Option<gpui::Rgba> {
    let digits = hex.strip_prefix('#').unwrap_or(hex);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().map(gpui::rgb)
}

/// Move the grid selection by `delta` entries, clamping at both ends of the
/// named-color list.
fn move_grid_selection(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (current as isize + delta).clamp(0, len as isize - 1) as usize
}

/// What the palette reports when an entry is applied.
type ApplyCallback = dyn Fn(ColorChoice, &mut Window, &mut App);
/// What the palette reports when it should close without applying.
type CancelCallback = dyn Fn(&mut Window, &mut App);

/// A centered modal card for picking a text color.
///
/// Sections: the named-color grid, a clear (remove color) row, a custom hex
/// input with an apply button, and the recently used colors passed in by the
/// caller. Keyboard: arrow keys move the grid selection, Enter applies the
/// selection (or the hex value while the input holds focus), Escape cancels.
/// The mouse applies entries directly on click.
pub struct ColorPaletteOverlay {
    focus: gpui::FocusHandle,
    selected: usize,
    mounted: bool,
    hex_input: Entity<InputState>,
    /// Recently used colors (lowercase `#rrggbb`), newest first, as stored in
    /// the settings. Unparseable entries are skipped at render time.
    recent: Vec<String>,
    on_apply: Box<ApplyCallback>,
    on_cancel: Option<Box<CancelCallback>>,
}

impl ColorPaletteOverlay {
    /// Build the palette; `on_apply` receives the picked color choice.
    pub fn new(
        cx: &mut Context<Self>,
        recent: Vec<String>,
        window: &mut Window,
        on_apply: impl Fn(ColorChoice, &mut Window, &mut App) + 'static,
    ) -> Self {
        let hex_input = cx.new(|cx| InputState::new(window, cx).placeholder("例如 #ff5500"));
        Self {
            focus: cx.focus_handle(),
            selected: 0,
            mounted: false,
            hex_input,
            recent,
            on_apply: Box::new(on_apply),
            on_cancel: None,
        }
    }

    /// Attach a callback fired when the palette should close without applying.
    pub fn with_on_cancel(mut self, on_cancel: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(on_cancel));
        self
    }

    /// Apply the hex value currently typed in the custom input, if valid.
    fn apply_hex_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.hex_input.read(cx).value().to_string();
        let Some(hex) = normalize_hex(&raw) else {
            return;
        };
        (self.on_apply)(ColorChoice::Hex(hex), window, cx);
    }

    /// Apply the currently selected named color.
    fn apply_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&(name, _)) = NAMED_COLORS.get(self.selected) else {
            return;
        };
        (self.on_apply)(ColorChoice::Named(name), window, cx);
    }

    /// Remove the color wrap from the selection.
    fn apply_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.on_apply)(ColorChoice::Clear, window, cx);
    }

    /// Close without applying.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_cancel) = self.on_cancel.as_ref() {
            on_cancel(window, cx);
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key: &str = &event.keystroke.key;
        // While the hex input holds focus it owns caret movement and Enter;
        // the grid keys only apply to the palette's own selection.
        let hex_focused = self.hex_input.read(cx).focus_handle(cx).is_focused(window);
        match key {
            "escape" => {
                window.prevent_default();
                self.cancel(window, cx);
            }
            "enter" => {
                window.prevent_default();
                if hex_focused {
                    self.apply_hex_input(window, cx);
                } else {
                    self.apply_selected(window, cx);
                }
            }
            "left" if !hex_focused => {
                self.selected = move_grid_selection(self.selected, -1, NAMED_COLORS.len());
                cx.notify();
            }
            "right" if !hex_focused => {
                self.selected = move_grid_selection(self.selected, 1, NAMED_COLORS.len());
                cx.notify();
            }
            "up" if !hex_focused => {
                self.selected = move_grid_selection(
                    self.selected,
                    -(GRID_COLUMNS as isize),
                    NAMED_COLORS.len(),
                );
                cx.notify();
            }
            "down" if !hex_focused => {
                self.selected =
                    move_grid_selection(self.selected, GRID_COLUMNS as isize, NAMED_COLORS.len());
                cx.notify();
            }
            _ => {}
        }
    }

    /// One tile of the named-color grid: a swatch box plus the color name.
    fn render_swatch(
        &self,
        index: usize,
        name: &'static str,
        hex: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = index == self.selected;
        let swatch = div()
            .flex_none()
            .size(px(SWATCH_SIZE))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .when(selected, |swatch| {
                swatch.border_2().border_color(theme.foreground)
            });
        let swatch = match swatch_color(hex) {
            Some(color) => swatch.bg(color),
            None => swatch.bg(theme.muted),
        };
        div()
            .id(ElementId::Name(format!("named-color-{name}").into()))
            .flex_none()
            .w(px(56.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .px(px(2.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .when(selected, |tile| tile.bg(theme.secondary))
            .hover(|style| style.bg(theme.secondary_hover))
            .active(|style| style.bg(theme.secondary_active))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = index;
                this.apply_selected(window, cx);
            }))
            .child(swatch)
            .child(
                div()
                    .text_size(px(SMALL_TEXT))
                    .text_color(theme.muted_foreground)
                    .child(name),
            )
            .into_any_element()
    }

    /// The "no color" row that removes the color wrap.
    fn render_clear_row(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("clear-text-color")
            .ghost()
            .small()
            .icon(Lucide::CircleX)
            .label("无颜色（解除）")
            .on_click(cx.listener(|this, _, window, cx| {
                this.apply_clear(window, cx);
            }))
            .into_any_element()
    }

    /// One recently used color chip: small swatch plus its hex text.
    fn render_recent_chip(&self, hex: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let swatch = div()
            .flex_none()
            .size(px(14.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(theme.border);
        let swatch = match swatch_color(hex) {
            Some(color) => swatch.bg(color),
            None => swatch.bg(theme.muted),
        };
        let label = SharedString::from(hex.to_string());
        // The click listener must be 'static, so own the hex text up front.
        let hex_owned = hex.to_string();
        h_flex()
            .id(ElementId::Name(format!("recent-color-{hex}").into()))
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|style| style.bg(theme.secondary_hover))
            .active(|style| style.bg(theme.secondary_active))
            .on_click(cx.listener(move |this, _, window, cx| {
                let choice = ColorChoice::Hex(hex_owned.clone());
                (this.on_apply)(choice, window, cx);
            }))
            .child(swatch)
            .child(
                div()
                    .text_size(px(SMALL_TEXT))
                    .text_color(theme.foreground)
                    .child(label),
            )
            .into_any_element()
    }
}

impl Focusable for ColorPaletteOverlay {
    fn focus_handle(&self, _cx: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Render for ColorPaletteOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if !self.mounted {
            self.mounted = true;
            // Take focus so the keyboard works without a prior click.
            window.focus(&self.focus, cx);
        }

        let grid_rows: Vec<AnyElement> = NAMED_COLORS
            .chunks(GRID_COLUMNS)
            .enumerate()
            .map(|(row_index, row)| {
                h_flex()
                    .gap(px(8.0))
                    .children(row.iter().enumerate().map(|(col_index, &(name, hex))| {
                        self.render_swatch(row_index * GRID_COLUMNS + col_index, name, hex, cx)
                    }))
                    .into_any_element()
            })
            .collect();

        let recent_chips: Vec<AnyElement> = self
            .recent
            .iter()
            .filter(|hex| swatch_color(hex).is_some())
            .map(|hex| self.render_recent_chip(hex, cx))
            .collect();

        // Live validity feedback for the custom hex input.
        let raw = self.hex_input.read(cx).value().trim().to_string();
        let normalized = normalize_hex(&raw);
        let (hint, hint_invalid) = if raw.is_empty() {
            ("例如 #ff5500，支持 3 或 6 位十六进制".to_string(), false)
        } else if let Some(hex) = normalized {
            (format!("将应用为 {hex}"), false)
        } else {
            ("格式无效：需要 3 或 6 位十六进制".to_string(), true)
        };

        div()
            .id("color-palette-dialog-overlay")
            .size_full()
            .bg(hsla(0.0, 0.0, 0.0, 0.32))
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(
                v_flex()
                    .w(px(PALETTE_WIDTH))
                    .max_h(relative(PALETTE_MAX_HEIGHT))
                    .overflow_hidden()
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(px(10.0))
                    .shadow(vec![box_shadow(
                        px(0.0),
                        px(12.0),
                        px(32.0),
                        px(0.0),
                        hsla(0.0, 0.0, 0.0, 0.22),
                    )])
                    .child(
                        // Header: title and close button.
                        h_flex()
                            .items_center()
                            .gap_2()
                            .px(px(16.0))
                            .pt(px(12.0))
                            .pb(px(8.0))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child("文字颜色"),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("color-palette-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(Lucide::X)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        // Body: the scrollable palette sections.
                        v_flex()
                            .id("color-palette-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(16.0))
                            .pb(px(12.0))
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child("命名色"),
                            )
                            .children(grid_rows)
                            .child(self.render_clear_row(cx))
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child("自定义"),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .debug_selector(|| "color-palette-hex-input".into())
                                            .child(
                                                Input::new(&self.hex_input)
                                                    .flex_1()
                                                    .h(px(28.0))
                                                    .text_size(px(12.0)),
                                            ),
                                    )
                                    .child(
                                        Button::new("color-palette-apply-hex")
                                            .primary()
                                            .small()
                                            .label("应用")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.apply_hex_input(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .when(hint_invalid, |label| label.text_color(theme.warning))
                                    .when(!hint_invalid, |label| {
                                        label.text_color(theme.muted_foreground)
                                    })
                                    .child(hint),
                            )
                            .when(!recent_chips.is_empty(), |body| {
                                body.child(
                                    div()
                                        .text_size(px(SMALL_TEXT))
                                        .text_color(theme.muted_foreground)
                                        .child("最近使用"),
                                )
                                .child(h_flex().flex_wrap().gap(px(6.0)).children(recent_chips))
                            }),
                    )
                    .child(
                        // Footer: keyboard hint.
                        h_flex()
                            .justify_center()
                            .px(px(16.0))
                            .py(px(8.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child("方向键选择色块，回车应用，Esc 关闭"),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn named_color_list_is_non_empty_unique_and_valid() {
        assert!(!NAMED_COLORS.is_empty());
        let mut names = HashSet::new();
        let mut hexes = HashSet::new();
        for (name, hex) in NAMED_COLORS {
            assert!(!name.is_empty(), "names must be non-empty");
            assert!(normalize_hex(hex).is_some(), "hex {hex} must be valid");
            assert!(names.insert(*name), "duplicate name {name}");
            assert!(hexes.insert(*hex), "duplicate hex {hex}");
        }
    }

    #[test]
    fn every_named_color_is_a_typst_scope_member() {
        // Names come from the typst predefined list documented in
        // typst-library-0.15.1/src/visualize/color.rs; keep the palette in
        // sync with that closed set.
        let typst_names = [
            "black", "gray", "silver", "white", "navy", "blue", "aqua", "teal", "eastern",
            "purple", "fuchsia", "maroon", "red", "orange", "yellow", "olive", "green", "lime",
        ];
        assert!(NAMED_COLORS.len() >= 10 && NAMED_COLORS.len() <= 12);
        for (name, _) in NAMED_COLORS {
            assert!(
                typst_names.contains(name),
                "{name} is not a predefined typst color"
            );
        }
    }

    #[test]
    fn named_hex_resolves_listed_colors_only() {
        assert_eq!(named_hex("red"), Some("#ff4136"));
        assert_eq!(named_hex("blue"), Some("#0074d9"));
        assert_eq!(named_hex("navy"), None, "navy is not in the palette grid");
        assert_eq!(named_hex("not-a-color"), None);
    }

    #[test]
    fn normalize_hex_adds_hash_and_lowercases() {
        assert_eq!(normalize_hex("ff5500"), Some("#ff5500".to_string()));
        assert_eq!(normalize_hex("#FF5500"), Some("#ff5500".to_string()));
        assert_eq!(normalize_hex("  #AbCdEf  "), Some("#abcdef".to_string()));
    }

    #[test]
    fn normalize_hex_expands_three_digit_form() {
        assert_eq!(normalize_hex("abc"), Some("#aabbcc".to_string()));
        assert_eq!(normalize_hex("#F0E"), Some("#ff00ee".to_string()));
    }

    #[test]
    fn normalize_hex_rejects_invalid_input() {
        assert_eq!(normalize_hex(""), None);
        assert_eq!(normalize_hex("   "), None);
        assert_eq!(normalize_hex("#"), None);
        assert_eq!(normalize_hex("ff55"), None);
        assert_eq!(normalize_hex("ff55000"), None);
        assert_eq!(normalize_hex("zzzzzz"), None);
        assert_eq!(normalize_hex("ff55zz"), None);
        assert_eq!(normalize_hex("你好"), None);
    }

    #[test]
    fn swatch_color_parses_six_digit_hex_only() {
        assert!(swatch_color("#ff4136").is_some());
        assert!(swatch_color("0074d9").is_some());
        assert!(swatch_color("#abc").is_none());
        assert!(swatch_color("nope").is_none());
        assert!(swatch_color("").is_none());
    }

    #[test]
    fn grid_selection_moves_and_clamps() {
        let len = NAMED_COLORS.len();
        assert_eq!(move_grid_selection(0, -1, len), 0);
        assert_eq!(move_grid_selection(0, 1, len), 1);
        assert_eq!(move_grid_selection(0, 1, 0), 0, "empty list stays at zero");
        assert_eq!(move_grid_selection(len - 1, 1, len), len - 1);
        assert_eq!(
            move_grid_selection(3, -(GRID_COLUMNS as isize), len),
            0,
            "jumping above the top clamps at the first entry"
        );
    }
}
