//! Table dialog: a small centered card with two numeric inputs for the
//! table's row and column counts, in the same overlay pattern as the
//! goto-line dialog.
//!
//! The caller constructs it with [`TableDialog::new`], keeps it in an
//! `Entity` and reacts to the insert/cancel callbacks; the workspace mounts
//! it over the workspace, closes it from either callback and inserts a
//! [`tw_markup::insert::table_skeleton`] built from the confirmed dimensions.
//! Both dimensions are digits-only on the surface and clamped into
//! [`TABLE_DIMENSION_MIN`]..=[`TABLE_DIMENSION_MAX`] before the confirm
//! callback reports them.

use gpui::{
    App, AppContext as _, Context, Entity, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, Styled as _, Window, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputState};
use gpui_component::{ActiveTheme, Sizable as _, box_shadow, h_flex, v_flex};

use crate::assets::Lucide;
use crate::controls::SMALL_TEXT;

/// Width of the dialog card, in logical pixels.
const DIALOG_WIDTH: f32 = 320.0;

/// Smallest table dimension the dialog accepts.
pub const TABLE_DIMENSION_MIN: usize = 1;
/// Largest table dimension the dialog accepts; a bigger grid is a job for
/// real tabular data, not a menu snippet.
pub const TABLE_DIMENSION_MAX: usize = tw_markup::insert::TABLE_DIMENSION_MAX;

/// Parse the raw input as a dimension request. Digits only: anything empty,
/// signed, spaced inside or non-numeric is rejected (the same rule as the
/// goto-line dialog).
pub fn parse_dimension(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

/// Clamp a parsed request into the accepted dimension range.
pub fn clamped_dimension(value: u64) -> usize {
    value.clamp(TABLE_DIMENSION_MIN as u64, TABLE_DIMENSION_MAX as u64) as usize
}

/// The live hint under the inputs: what would be inserted, or why the
/// dialog cannot confirm yet. The flag marks a warning (invalid input, or a
/// number that was clamped into range).
fn table_hint(rows_raw: &str, cols_raw: &str) -> (String, bool) {
    let (Some(rows), Some(cols)) = (parse_dimension(rows_raw), parse_dimension(cols_raw)) else {
        return (
            format!(
                "输入 {} 到 {} 之间的行列数",
                TABLE_DIMENSION_MIN, TABLE_DIMENSION_MAX
            ),
            true,
        );
    };
    let clamped_rows = clamped_dimension(rows);
    let clamped_cols = clamped_dimension(cols);
    // Compare the parsed numbers with what they clamp to, not their spelling:
    // leading zeros (`03`) parse to the same in-range value and are not a
    // clamp, while a bare `0` or a value past the maximum is.
    let clamped = clamped_rows as u64 != rows || clamped_cols as u64 != cols;
    (
        format!("回车插入 {clamped_rows} 行 x {clamped_cols} 列 表格"),
        clamped,
    )
}

/// What the dialog tells the outside world when dimensions are confirmed.
type InsertCallback = dyn Fn(usize, usize, &mut Window, &mut App);
/// What the dialog tells the outside world when it should close.
type CancelCallback = dyn Fn(&mut Window, &mut App);

/// A small modal card asking for a table's row and column counts.
///
/// Keyboard: Enter confirms, Escape cancels; the buttons do the same. The
/// row input takes focus on the first render, and both inputs start
/// prefilled with a 3x3 grid so confirming immediately is a valid choice.
pub struct TableDialog {
    focus: gpui::FocusHandle,
    rows_input: Entity<InputState>,
    cols_input: Entity<InputState>,
    mounted: bool,
    on_insert: Box<InsertCallback>,
    on_cancel: Option<Box<CancelCallback>>,
}

impl TableDialog {
    /// Build the dialog; `on_insert` receives the clamped `(rows, cols)`
    /// pair.
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        on_insert: impl Fn(usize, usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let rows_input = cx.new(|cx| InputState::new(window, cx).placeholder("1 到 20"));
        let cols_input = cx.new(|cx| InputState::new(window, cx).placeholder("1 到 20"));
        // A 3x3 grid is the common starting point; both fields come filled
        // so confirming right away produces a usable skeleton.
        rows_input.update(cx, |state, cx| state.set_value("3", window, cx));
        cols_input.update(cx, |state, cx| state.set_value("3", window, cx));
        Self {
            focus: cx.focus_handle(),
            rows_input,
            cols_input,
            mounted: false,
            on_insert: Box::new(on_insert),
            on_cancel: None,
        }
    }

    /// Attach a callback fired when the dialog should close without inserting.
    pub fn with_on_cancel(mut self, on_cancel: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(on_cancel));
        self
    }

    /// Report the typed dimensions, clamped into the accepted range.
    /// Invalid input does nothing: the hint under the fields says why.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows_input.read(cx).value().to_string();
        let cols = self.cols_input.read(cx).value().to_string();
        let (Some(rows), Some(cols)) = (parse_dimension(&rows), parse_dimension(&cols)) else {
            return;
        };
        (self.on_insert)(clamped_dimension(rows), clamped_dimension(cols), window, cx);
    }

    /// Close without inserting.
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
        match event.keystroke.key.as_str() {
            "enter" => {
                window.prevent_default();
                self.confirm(window, cx);
            }
            "escape" => {
                window.prevent_default();
                self.cancel(window, cx);
            }
            _ => {}
        }
    }
}

impl Focusable for TableDialog {
    fn focus_handle(&self, _cx: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Render for TableDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if !self.mounted {
            self.mounted = true;
            // The row field takes focus directly, so typing starts at once.
            let input = self.rows_input.focus_handle(cx);
            window.focus(&input, cx);
        }
        let rows_raw = self.rows_input.read(cx).value().to_string();
        let cols_raw = self.cols_input.read(cx).value().to_string();
        let (hint, hint_invalid) = table_hint(&rows_raw, &cols_raw);

        div()
            .id("table-dialog-overlay")
            .size_full()
            .bg(hsla(0.0, 0.0, 0.0, 0.32))
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(
                v_flex()
                    .w(px(DIALOG_WIDTH))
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
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child("插入表格"),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("table-dialog-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(Lucide::X)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        // Body: the row and column inputs with a live hint.
                        v_flex()
                            .px(px(16.0))
                            .pb(px(12.0))
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child("行数"),
                            )
                            .child(
                                Input::new(&self.rows_input)
                                    .h(px(28.0))
                                    .text_size(px(13.0))
                                    .aria_label("行数"),
                            )
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child("列数"),
                            )
                            .child(
                                Input::new(&self.cols_input)
                                    .h(px(28.0))
                                    .text_size(px(13.0))
                                    .aria_label("列数"),
                            )
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .when(hint_invalid, |label| label.text_color(theme.warning))
                                    .when(!hint_invalid, |label| {
                                        label.text_color(theme.muted_foreground)
                                    })
                                    .child(hint),
                            ),
                    )
                    .child(
                        // Footer: the two commands.
                        h_flex()
                            .justify_end()
                            .gap(px(8.0))
                            .px(px(16.0))
                            .py(px(10.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .child(
                                Button::new("table-dialog-cancel")
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("table-dialog-confirm")
                                    .primary()
                                    .small()
                                    .label("插入")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm(window, cx);
                                    })),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_digits_only() {
        assert_eq!(parse_dimension("3"), Some(3));
        assert_eq!(parse_dimension(" 12 "), Some(12));
        assert_eq!(parse_dimension("0"), Some(0), "zero parses and clamps up");
        assert_eq!(parse_dimension(""), None);
        assert_eq!(parse_dimension("   "), None);
        assert_eq!(parse_dimension("abc"), None);
        assert_eq!(parse_dimension("-1"), None);
        assert_eq!(parse_dimension("+3"), None);
        assert_eq!(parse_dimension("2.5"), None);
        assert_eq!(parse_dimension("3 4"), None);
        assert_eq!(parse_dimension("三"), None);
    }

    #[test]
    fn clamping_keeps_dimensions_between_one_and_twenty() {
        assert_eq!(clamped_dimension(1), 1);
        assert_eq!(clamped_dimension(5), 5);
        assert_eq!(clamped_dimension(TABLE_DIMENSION_MAX as u64), 20);
        assert_eq!(clamped_dimension(0), 1, "zero clamps up to the minimum");
        assert_eq!(
            clamped_dimension(999),
            20,
            "overshoot clamps to the maximum"
        );
        assert_eq!(clamped_dimension(u64::MAX), TABLE_DIMENSION_MAX);
    }

    #[test]
    fn hint_explains_empty_invalid_clamped_and_ready_input() {
        // Both fields start prefilled, so an empty field means the user
        // cleared it: the hint guides and warns (confirm is blocked).
        let (hint, invalid) = table_hint("", "");
        assert!(hint.contains("1 到 20"), "{hint}");
        assert!(invalid);

        // Non-numeric input warns too.
        let (hint, invalid) = table_hint("abc", "3");
        assert!(hint.contains("1 到 20"), "{hint}");
        assert!(invalid);

        // In range: names the grid without warning.
        let (hint, invalid) = table_hint(" 3 ", "4");
        assert!(hint.contains("3 行 x 4 列"), "{hint}");
        assert!(!invalid);

        // Leading zeros spell the same in-range number; they are not a clamp.
        let (hint, invalid) = table_hint("03", "004");
        assert!(hint.contains("3 行 x 4 列"), "{hint}");
        assert!(!invalid, "leading zeros must not raise the clamp warning");
        let (hint, invalid) = table_hint("00020", "1");
        assert!(hint.contains("20 行 x 1 列"), "{hint}");
        assert!(!invalid, "the maximum with leading zeros is still in range");

        // Out of range: still inserts, but flags the clamp.
        let (hint, invalid) = table_hint("500", "2");
        assert!(hint.contains("20 行 x 2 列"), "{hint}");
        assert!(invalid);
        let (hint, invalid) = table_hint("021", "1");
        assert!(hint.contains("20 行 x 1 列"), "{hint}");
        assert!(invalid, "a value above the maximum still warns");
        let (hint, invalid) = table_hint("0", "2");
        assert!(hint.contains("1 行 x 2 列"), "{hint}");
        assert!(invalid);
    }
}
