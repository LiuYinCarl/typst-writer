//! Goto-line dialog: a small centered card with a single numeric input for
//! jumping to a line, in the same overlay pattern as the color palette.
//!
//! The caller constructs it with [`GotoDialog::new`], keeps it in an
//! `Entity` and reacts to the confirm/cancel callbacks; the workspace mounts
//! it over the workspace and closes it from either callback. Line numbers
//! are 1-based on the surface (what the status bar shows) and clamped into
//! the document before the confirm callback reports a 0-based line.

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

/// Parse the raw input as a 1-based line request. Digits only: anything
/// empty, signed, spaced inside or non-numeric is rejected (`0` parses and
/// clamps up to the first line).
pub fn parse_line_request(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

/// Clamp a parsed 1-based request into the document: the result is the
/// 0-based line to jump to, never out of `0..line_count`.
pub fn clamped_line_0based(line_1based: u64, line_count: usize) -> usize {
    if line_count == 0 {
        return 0;
    }
    let count = line_count as u64;
    (line_1based.clamp(1, count) - 1) as usize
}

/// The live hint under the input: where the number would land, or why the
/// input cannot jump yet. The flag marks a warning (invalid input, or a
/// number that clamps to the last line).
fn goto_hint(raw: &str, line_count: usize) -> (String, bool) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (format!("输入 1 到 {line_count} 之间的行号"), false);
    }
    match parse_line_request(trimmed) {
        Some(line) => {
            let target = clamped_line_0based(line, line_count);
            (
                format!("回车跳转到第 {} 行", target + 1),
                line > line_count as u64,
            )
        }
        None => ("请输入纯数字行号".to_string(), true),
    }
}

/// What the dialog tells the outside world when a line is confirmed, as a
/// 0-based line index already clamped against the line count it was built
/// with.
type ConfirmCallback = dyn Fn(usize, &mut Window, &mut App);
/// What the dialog tells the outside world when it should close.
type CancelCallback = dyn Fn(&mut Window, &mut App);

/// A small modal card asking for a line number.
///
/// Keyboard: Enter confirms, Escape cancels; the buttons do the same. The
/// input takes focus on the first render, so typing starts immediately.
pub struct GotoDialog {
    focus: gpui::FocusHandle,
    line_input: Entity<InputState>,
    /// Line count of the document when the dialog opened, for clamping and
    /// for the live hint.
    line_count: usize,
    mounted: bool,
    on_confirm: Box<ConfirmCallback>,
    on_cancel: Option<Box<CancelCallback>>,
}

impl GotoDialog {
    /// Build the dialog; `on_confirm` receives the clamped 0-based line.
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        line_count: usize,
        on_confirm: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let line_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(format!("1 到 {line_count}")));
        Self {
            focus: cx.focus_handle(),
            line_input,
            line_count,
            mounted: false,
            on_confirm: Box::new(on_confirm),
            on_cancel: None,
        }
    }

    /// Attach a callback fired when the dialog should close without jumping.
    pub fn with_on_cancel(mut self, on_cancel: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(on_cancel));
        self
    }

    /// Parse the typed line number and report it, clamped into the document.
    /// Invalid input does nothing: the hint under the field says why.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.line_input.read(cx).value().to_string();
        let Some(line) = parse_line_request(&raw) else {
            return;
        };
        (self.on_confirm)(clamped_line_0based(line, self.line_count), window, cx);
    }

    /// Close without jumping.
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

impl Focusable for GotoDialog {
    fn focus_handle(&self, _cx: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Render for GotoDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if !self.mounted {
            self.mounted = true;
            // The input takes focus directly, so digits land in it at once.
            let input = self.line_input.focus_handle(cx);
            window.focus(&input, cx);
        }
        let raw = self.line_input.read(cx).value().to_string();
        let (hint, hint_invalid) = goto_hint(&raw, self.line_count);

        div()
            .id("goto-line-dialog-overlay")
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
                                    .child("跳转到行"),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("goto-dialog-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(Lucide::X)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        // Body: the line input with its live hint.
                        v_flex()
                            .px(px(16.0))
                            .pb(px(12.0))
                            .gap(px(6.0))
                            .child(
                                Input::new(&self.line_input)
                                    .h(px(28.0))
                                    .text_size(px(13.0))
                                    .aria_label("行号"),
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
                                Button::new("goto-dialog-cancel")
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("goto-dialog-confirm")
                                    .primary()
                                    .small()
                                    .label("跳转")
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
        assert_eq!(parse_line_request("3"), Some(3));
        assert_eq!(parse_line_request(" 42 "), Some(42));
        assert_eq!(parse_line_request("0"), Some(0), "zero parses and clamps");
        assert_eq!(parse_line_request(""), None);
        assert_eq!(parse_line_request("   "), None);
        assert_eq!(parse_line_request("abc"), None);
        assert_eq!(parse_line_request("3.5"), None);
        assert_eq!(parse_line_request("-1"), None);
        assert_eq!(parse_line_request("+3"), None);
        assert_eq!(parse_line_request("1 2"), None);
        assert_eq!(parse_line_request("三"), None);
    }

    #[test]
    fn clamping_keeps_the_line_inside_the_document() {
        assert_eq!(clamped_line_0based(1, 10), 0);
        assert_eq!(clamped_line_0based(3, 10), 2);
        assert_eq!(clamped_line_0based(10, 10), 9, "the last line is reachable");
        assert_eq!(
            clamped_line_0based(0, 10),
            0,
            "zero clamps to the first line"
        );
        assert_eq!(
            clamped_line_0based(999, 10),
            9,
            "overshoot clamps to the last line"
        );
        assert_eq!(clamped_line_0based(1, 1), 0);
        assert_eq!(clamped_line_0based(0, 0), 0, "an empty document stays at 0");
        assert_eq!(clamped_line_0based(u64::MAX, 3), 2);
    }

    #[test]
    fn hint_explains_empty_invalid_and_clamped_input() {
        let (hint, invalid) = goto_hint("", 20);
        assert!(hint.contains("1 到 20"), "{hint}");
        assert!(!invalid);

        let (hint, invalid) = goto_hint("abc", 20);
        assert!(hint.contains("纯数字"), "{hint}");
        assert!(invalid);

        // In range: names the target line without warning.
        let (hint, invalid) = goto_hint(" 5 ", 20);
        assert!(hint.contains("第 5 行"), "{hint}");
        assert!(!invalid);

        // Beyond the end: still jumps, but flags the clamp.
        let (hint, invalid) = goto_hint("500", 20);
        assert!(hint.contains("第 20 行"), "{hint}");
        assert!(invalid);
    }
}
