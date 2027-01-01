//! Font family picker overlay: a centered card listing every font family
//! the Typst engine can resolve (the embedded fonts plus the system and user
//! fonts installed on this computer), with a filter field. Picking a family
//! hands it to the workspace; cancelling closes without an edit.
//!
//! The palette mirrors the text color overlay: the caller constructs it with
//! [`FontPickerOverlay::new`], keeps it in an `Entity` and reacts to the
//! apply/cancel callbacks. The search field takes focus on mount, so typing
//! filters the list right away; arrow keys move the highlighted entry,
//! Enter applies it and Escape closes.

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, hsla,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme, Sizable as _, box_shadow, h_flex, v_flex};

use crate::assets::Lucide;
use crate::controls::SMALL_TEXT;

/// Width of the picker card, in logical pixels.
const PICKER_WIDTH: f32 = 480.0;
/// Height fraction of the window the card may occupy before its list scrolls.
const PICKER_MAX_HEIGHT: f32 = 0.8;

/// Filter `fonts` by a whitespace-separated query: every token must occur in
/// the family name, case-insensitively. The filtered list keeps the input
/// order, so the font book's alphabetical order survives.
pub fn filter_fonts<'a>(fonts: &'a [String], query: &str) -> Vec<&'a str> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if tokens.is_empty() {
        return fonts.iter().map(String::as_str).collect();
    }
    fonts
        .iter()
        .filter(|family| {
            let lowered = family.to_lowercase();
            tokens.iter().all(|token| lowered.contains(token))
        })
        .map(String::as_str)
        .collect()
}

/// Move the highlighted entry by `delta`, clamping at both ends.
fn move_selection(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (current as isize + delta).clamp(0, len as isize - 1) as usize
}

/// What the picker reports when a family is chosen.
type ApplyCallback = dyn Fn(String, &mut Window, &mut App);
/// What the picker reports when it should close without applying.
type CancelCallback = dyn Fn(&mut Window, &mut App);

/// A centered modal card for picking an installed font family.
pub struct FontPickerOverlay {
    focus: gpui::FocusHandle,
    fonts: Vec<String>,
    selected: usize,
    mounted: bool,
    search_input: Entity<InputState>,
    _subscription: Subscription,
    on_apply: Box<ApplyCallback>,
    on_cancel: Option<Box<CancelCallback>>,
}

impl FontPickerOverlay {
    /// Build the picker over `fonts`; `on_apply` receives the chosen family.
    pub fn new(
        cx: &mut Context<Self>,
        window: &mut Window,
        fonts: Vec<String>,
        on_apply: impl Fn(String, &mut Window, &mut App) + 'static,
    ) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索字体名称…"));
        let subscription = cx.subscribe(&search_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.selected = 0;
                cx.notify();
            }
        });
        Self {
            focus: cx.focus_handle(),
            fonts,
            selected: 0,
            mounted: false,
            search_input,
            _subscription: subscription,
            on_apply: Box::new(on_apply),
            on_cancel: None,
        }
    }

    /// Attach a callback fired when the picker should close without applying.
    pub fn with_on_cancel(mut self, on_cancel: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(on_cancel));
        self
    }

    /// Close without applying.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_cancel) = self.on_cancel.as_ref() {
            on_cancel(window, cx);
        }
    }

    /// Keyboard navigation: capture phase, so arrow keys and Enter drive the
    /// list even while the search field holds focus. Every other key stays
    /// with the input for typing the filter.
    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key: &str = &event.keystroke.key;
        let query = self.search_input.read(cx).value().trim().to_string();
        let filtered = filter_fonts(&self.fonts, &query);
        let len = filtered.len();
        if len == 0 && matches!(key, "down" | "up" | "enter") {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        match key {
            "escape" => {
                cx.stop_propagation();
                window.prevent_default();
                self.cancel(window, cx);
            }
            "down" => {
                cx.stop_propagation();
                window.prevent_default();
                self.selected = move_selection(self.selected, 1, len);
                cx.notify();
            }
            "up" => {
                cx.stop_propagation();
                window.prevent_default();
                self.selected = move_selection(self.selected, -1, len);
                cx.notify();
            }
            "enter" => {
                cx.stop_propagation();
                window.prevent_default();
                self.selected = self.selected.min(len - 1);
                if let Some(family) = filtered.get(self.selected) {
                    (self.on_apply)(family.to_string(), window, cx);
                }
            }
            _ => {}
        }
    }

    /// One font row: the family name plus a sample rendered in that family.
    fn render_row(&self, index: usize, family: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = index == self.selected;
        let family_for_click = family.to_string();
        let family_for_sample = family.to_string();
        div()
            .id(ElementId::Name(format!("font-option-{index}").into()))
            .debug_selector(move || format!("font-option-{index}"))
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.secondary))
            .hover(|style| style.bg(theme.secondary_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = index;
                (this.on_apply)(family_for_click.clone(), window, cx);
            }))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .text_color(theme.foreground)
                    .child(family.to_string()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(theme.muted_foreground)
                    .font_family(family_for_sample)
                    .child("Aa 你好"),
            )
            .into_any_element()
    }
}

impl Focusable for FontPickerOverlay {
    fn focus_handle(&self, _cx: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Render for FontPickerOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if !self.mounted {
            self.mounted = true;
            // The search field takes focus so typing filters immediately.
            self.search_input
                .update(cx, |input, cx| input.focus(window, cx));
        }

        let query = self.search_input.read(cx).value().trim().to_string();
        let filtered = filter_fonts(&self.fonts, &query);
        let len = filtered.len();
        self.selected = move_selection(self.selected, 0, len);
        let rows: Vec<AnyElement> = filtered
            .iter()
            .enumerate()
            .map(|(index, family)| self.render_row(index, family, cx))
            .collect();
        let count_label = if query.is_empty() {
            format!("共 {} 个字体", self.fonts.len())
        } else {
            format!("{} / {} 个字体", len, self.fonts.len())
        };

        div()
            .id("font-picker-dialog-overlay")
            .size_full()
            .bg(hsla(0.0, 0.0, 0.0, 0.32))
            .flex()
            .items_center()
            .justify_center()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::handle_key_down))
            .child(
                v_flex()
                    .w(px(PICKER_WIDTH))
                    .max_h(relative(PICKER_MAX_HEIGHT))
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
                        // Header: title, font count and close button.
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
                                    .child("字体"),
                            )
                            .child(
                                div()
                                    .text_size(px(SMALL_TEXT))
                                    .text_color(theme.muted_foreground)
                                    .child(count_label),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("font-picker-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(Lucide::X)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "font-picker-search".into())
                            .px(px(16.0))
                            .pb(px(8.0))
                            .child(
                                Input::new(&self.search_input)
                                    .w_full()
                                    .h(px(30.0))
                                    .text_size(px(12.0)),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("font-picker-list")
                            .debug_selector(|| "font-picker-list".into())
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(8.0))
                            .pb(px(8.0))
                            .gap(px(2.0))
                            .when(rows.is_empty(), |list| {
                                list.child(
                                    div()
                                        .debug_selector(|| "font-picker-empty".into())
                                        .w_full()
                                        .py(px(24.0))
                                        .text_center()
                                        .text_size(px(SMALL_TEXT))
                                        .text_color(theme.muted_foreground)
                                        .child("没有匹配的字体"),
                                )
                            })
                            .children(rows),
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
                                    .child("输入名称筛选，方向键选择，回车应用，Esc 关闭"),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fonts() -> Vec<String> {
        vec![
            "Arial".to_string(),
            "DejaVu Sans Mono".to_string(),
            "Microsoft YaHei".to_string(),
            "Noto Sans CJK SC".to_string(),
            "SimSun".to_string(),
        ]
    }

    #[test]
    fn filter_matches_case_insensitively_and_by_multiple_tokens() {
        let fonts = sample_fonts();
        assert_eq!(filter_fonts(&fonts, "").len(), fonts.len());
        assert_eq!(filter_fonts(&fonts, "   ").len(), fonts.len());
        assert_eq!(filter_fonts(&fonts, "noto"), vec!["Noto Sans CJK SC"]);
        assert_eq!(filter_fonts(&fonts, "SANS cjk"), vec!["Noto Sans CJK SC"]);
        assert_eq!(
            filter_fonts(&fonts, "sans"),
            vec!["DejaVu Sans Mono", "Noto Sans CJK SC"]
        );
        assert!(filter_fonts(&fonts, "no-such-font").is_empty());
    }

    #[test]
    fn selection_moves_and_clamps_at_both_ends() {
        assert_eq!(move_selection(0, -1, 5), 0);
        assert_eq!(move_selection(0, 1, 5), 1);
        assert_eq!(move_selection(4, 1, 5), 4);
        assert_eq!(move_selection(3, 0, 5), 3);
        assert_eq!(move_selection(3, 0, 0), 0);
        assert_eq!(move_selection(99, 0, 5), 4);
    }
}
