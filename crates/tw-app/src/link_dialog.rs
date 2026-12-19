//! Link dialog: a small centered card with a URL input and a display-text
//! input, in the same overlay pattern as the goto-line dialog.
//!
//! The caller constructs it with [`LinkDialog::new`], keeps it in an
//! `Entity` and reacts to the insert/cancel callbacks; the workspace mounts
//! it over the workspace, closes it from either callback and applies the
//! link to the editor selection. A URL input that is only whitespace leaves
//! the dialog open: there is nothing to insert yet.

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
use tw_markup::insert::escape_typst_string;

/// Width of the dialog card, in logical pixels.
const DIALOG_WIDTH: f32 = 360.0;

/// Validate and normalize one dialog submission: the URL must be non-empty
/// after trimming; the display text comes back trimmed (an empty text is
/// the caller's cue to fall back to the URL as the label).
pub fn parse_link_request(url: &str, text: &str) -> Option<(String, String)> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    Some((url.to_string(), text.trim().to_string()))
}

/// Build the `#link("url")[text]` call.
///
/// An empty or whitespace-only display text falls back to the URL itself,
/// so the call always renders something visible. Quotes and backslashes in
/// the URL are escaped to keep the string literal intact.
pub fn link_snippet(url: &str, text: &str) -> String {
    let label = if text.trim().is_empty() { url } else { text };
    format!(
        "#link(\"{}\")[{}]",
        escape_typst_string(url),
        escape_typst_markup_text(label)
    )
}

/// Escape characters that carry markup meaning inside a content block so the
/// display label stays literal and cannot close `#link(...)[...]` early.
fn escape_typst_markup_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(
            ch,
            '\\' | '#' | '$' | '*' | '_' | '`' | '[' | ']' | '<' | '@' | '~'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// What the dialog tells the outside world when a link is confirmed.
type InsertCallback = dyn Fn(String, String, &mut Window, &mut App);
/// What the dialog tells the outside world when it should close.
type CancelCallback = dyn Fn(&mut Window, &mut App);

/// A small modal card asking for a link target and its display text.
///
/// Keyboard: Enter confirms, Escape cancels; the buttons do the same. The
/// URL input takes focus on the first render, so typing starts immediately.
pub struct LinkDialog {
    focus: gpui::FocusHandle,
    url_input: Entity<InputState>,
    text_input: Entity<InputState>,
    mounted: bool,
    on_insert: Box<InsertCallback>,
    on_cancel: Option<Box<CancelCallback>>,
}

impl LinkDialog {
    /// Build the dialog; `on_insert` receives the trimmed `(url, text)`
    /// pair. `initial_text` seeds the display input, prefilled with the
    /// editor selection when one exists.
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        initial_text: &str,
        on_insert: impl Fn(String, String, &mut Window, &mut App) + 'static,
    ) -> Self {
        let url_input = cx.new(|cx| InputState::new(window, cx).placeholder("https://…"));
        let text_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("链接文字，留空时显示地址");
            if !initial_text.is_empty() {
                // Undo history of the dialog input is irrelevant; the
                // prefill is just a starting point.
                state.set_value(initial_text, window, cx);
            }
            state
        });
        Self {
            focus: cx.focus_handle(),
            url_input,
            text_input,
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

    /// Report the typed link when the URL is usable; a blank URL keeps the
    /// dialog open (the hint under the field says why).
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url_input.read(cx).value().to_string();
        let text = self.text_input.read(cx).value().to_string();
        let Some((url, text)) = parse_link_request(&url, &text) else {
            return;
        };
        (self.on_insert)(url, text, window, cx);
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

impl Focusable for LinkDialog {
    fn focus_handle(&self, _cx: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Render for LinkDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if !self.mounted {
            self.mounted = true;
            // The URL field takes focus directly, so typing starts at once.
            let input = self.url_input.focus_handle(cx);
            window.focus(&input, cx);
        }
        let url_ready = parse_link_request(&self.url_input.read(cx).value(), "").is_some();

        div()
            .id("link-dialog-overlay")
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
                                    .child("插入链接"),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("link-dialog-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(Lucide::X)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        // Body: the URL and display-text inputs with a hint.
                        v_flex()
                            .px(px(16.0))
                            .pb(px(12.0))
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child("链接地址"),
                            )
                            .child(
                                div().debug_selector(|| "link-url-input".into()).child(
                                    Input::new(&self.url_input)
                                        .h(px(28.0))
                                        .text_size(px(13.0))
                                        .aria_label("链接地址"),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child("链接文字"),
                            )
                            .child(
                                div().debug_selector(|| "link-text-input".into()).child(
                                    Input::new(&self.text_input)
                                        .h(px(28.0))
                                        .text_size(px(13.0))
                                        .aria_label("链接文字"),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .when(url_ready, |label| {
                                        label.text_color(theme.muted_foreground)
                                    })
                                    .when(!url_ready, |label| label.text_color(theme.warning))
                                    .child(if url_ready {
                                        "回车插入链接"
                                    } else {
                                        "填写链接地址后即可插入"
                                    }),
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
                                Button::new("link-dialog-cancel")
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("link-dialog-confirm")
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
    fn request_requires_a_non_empty_url() {
        assert_eq!(
            parse_link_request(" https://typst.app ", " 官网 "),
            Some(("https://typst.app".to_string(), "官网".to_string()))
        );
        // A blank URL rejects; the display text may be blank.
        assert_eq!(parse_link_request("", "x"), None);
        assert_eq!(parse_link_request("   ", "x"), None);
        assert_eq!(
            parse_link_request("https://a", ""),
            Some(("https://a".to_string(), String::new()))
        );
    }

    #[test]
    fn snippet_wraps_the_given_text() {
        assert_eq!(
            link_snippet("https://typst.app", "官网"),
            "#link(\"https://typst.app\")[官网]"
        );
        // The text passes through verbatim, including CJK.
        assert_eq!(link_snippet("u", "a b"), "#link(\"u\")[a b]");
    }

    #[test]
    fn empty_text_falls_back_to_the_url() {
        assert_eq!(
            link_snippet("https://typst.app", ""),
            "#link(\"https://typst.app\")[https://typst.app]"
        );
        assert_eq!(
            link_snippet("https://typst.app", "   "),
            "#link(\"https://typst.app\")[https://typst.app]",
            "whitespace-only text counts as empty"
        );
    }

    #[test]
    fn url_quotes_are_escaped_in_the_literal() {
        assert_eq!(link_snippet("a\"b\\c", "t"), "#link(\"a\\\"b\\\\c\")[t]");
    }

    #[test]
    fn markup_characters_in_the_label_are_escaped() {
        assert_eq!(link_snippet("u", "a]b"), "#link(\"u\")[a\\]b]");
        assert_eq!(link_snippet("u", "a[b\\c"), "#link(\"u\")[a\\[b\\\\c]");
        assert_eq!(link_snippet("u", "*x*"), "#link(\"u\")[\\*x\\*]");
        // A trailing backslash must not escape the closing bracket.
        assert_eq!(link_snippet("u", "abc\\"), "#link(\"u\")[abc\\\\]");
    }
}
