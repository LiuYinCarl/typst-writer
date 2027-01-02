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
/// Rows built for one frame. The system font list can hold hundreds of
/// families; rendering every row each frame makes the picker's paint cost
/// scale with the machine's font count. The window follows the keyboard
/// selection, so arrow keys can still reach every entry.
const MAX_RENDERED_ROWS: usize = 80;

/// Filter `fonts` by a whitespace-separated query: every token must occur in
/// the family name, case-insensitively. The filtered list keeps the input
/// order, so the font book's alphabetical order survives.
pub fn filter_fonts<'a>(fonts: &'a [String], query: &str) -> Vec<&'a str> {
    matching_font_indices(fonts, query)
        .into_iter()
        .map(|index| fonts[index].as_str())
        .collect()
}

/// Indices into `fonts` that match `query`, in input order. This is the one
/// copy of the matching rule; [`filter_fonts`] maps it to borrows, while the
/// picker caches the indices so a repaint does not filter again.
fn matching_font_indices(fonts: &[String], query: &str) -> Vec<usize> {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if tokens.is_empty() {
        return (0..fonts.len()).collect();
    }
    fonts
        .iter()
        .enumerate()
        .filter(|(_, family)| {
            let lowered = family.to_lowercase();
            tokens.iter().all(|token| lowered.contains(token))
        })
        .map(|(index, _)| index)
        .collect()
}

/// Move the highlighted entry by `delta`, clamping at both ends.
fn move_selection(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (current as isize + delta).clamp(0, len as isize - 1) as usize
}

/// The slice of rows painted for this frame: all of them while the list fits
/// the budget, otherwise a window of the cap centered on `selected`. The
/// window always contains `selected` and the last window ends at `total`.
fn visible_row_window(total: usize, selected: usize) -> std::ops::Range<usize> {
    if total <= MAX_RENDERED_ROWS {
        return 0..total;
    }
    let half = MAX_RENDERED_ROWS / 2;
    let start = selected
        .saturating_sub(half)
        .min(total.saturating_sub(MAX_RENDERED_ROWS));
    start..start + MAX_RENDERED_ROWS
}

/// The selected row's index inside the window rendered for it. Keyboard
/// scrolling targets this local index because the list only contains the
/// window's rows.
fn local_row_index(total: usize, selected: usize) -> usize {
    let window = visible_row_window(total, selected);
    selected.saturating_sub(window.start)
}

/// What the picker reports when a family is chosen.
type ApplyCallback = dyn Fn(String, &mut Window, &mut App);
/// What the picker reports when it should close without applying.
type CancelCallback = dyn Fn(&mut Window, &mut App);

/// A centered modal card for picking an installed font family.
pub struct FontPickerOverlay {
    focus: gpui::FocusHandle,
    fonts: Vec<String>,
    scroll_handle: gpui::ScrollHandle,
    /// Indices into `fonts` matching `filtered_query`, cached until the
    /// search text changes.
    filtered: Vec<usize>,
    filtered_query: String,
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
                this.refilter(cx);
                this.selected = 0;
                this.scroll_handle.scroll_to_item(0);
                cx.notify();
            }
        });
        Self {
            focus: cx.focus_handle(),
            filtered: (0..fonts.len()).collect(),
            filtered_query: String::new(),
            fonts,
            scroll_handle: gpui::ScrollHandle::new(),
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

    /// Recompute the cached filter from the search field, but only when its
    /// trimmed text actually changed. The input subscription is the single
    /// trigger; renders and key handling read the cached indices.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().trim().to_string();
        if self.filtered_query == query {
            return;
        }
        self.filtered = matching_font_indices(&self.fonts, &query);
        self.filtered_query = query;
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
        let len = self.filtered.len();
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
                self.scroll_handle
                    .scroll_to_item(local_row_index(len, self.selected));
                cx.notify();
            }
            "up" => {
                cx.stop_propagation();
                window.prevent_default();
                self.selected = move_selection(self.selected, -1, len);
                self.scroll_handle
                    .scroll_to_item(local_row_index(len, self.selected));
                cx.notify();
            }
            "enter" => {
                cx.stop_propagation();
                window.prevent_default();
                self.selected = self.selected.min(len - 1);
                if let Some(family) = self
                    .filtered
                    .get(self.selected)
                    .and_then(|&index| self.fonts.get(index))
                {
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

        let len = self.filtered.len();
        self.selected = move_selection(self.selected, 0, len);
        let window = visible_row_window(len, self.selected);
        let rows: Vec<AnyElement> = self.filtered[window.clone()]
            .iter()
            .enumerate()
            .map(|(offset, &font_index)| {
                self.render_row(window.start + offset, &self.fonts[font_index], cx)
            })
            .collect();
        let count_label = if self.filtered_query.is_empty() {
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
                            .track_scroll(&self.scroll_handle)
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

    #[test]
    fn cached_filter_indices_match_the_public_filter() {
        let fonts = sample_fonts();
        for query in ["", "   ", "sans", "SANS cjk", "noto", "no-such-font"] {
            let expected: Vec<&str> = filter_fonts(&fonts, query);
            let indices = matching_font_indices(&fonts, query);
            let actual: Vec<&str> = indices.iter().map(|&index| fonts[index].as_str()).collect();
            assert_eq!(actual, expected, "query {query:?}");
            assert!(
                indices.windows(2).all(|pair| pair[0] < pair[1]),
                "indices keep the input order without duplicates"
            );
        }
    }

    #[test]
    fn rendered_rows_are_bounded_and_always_include_the_selection() {
        assert_eq!(visible_row_window(0, 0), 0..0);
        assert_eq!(visible_row_window(5, 3), 0..5);
        assert_eq!(
            visible_row_window(MAX_RENDERED_ROWS, MAX_RENDERED_ROWS - 1),
            0..MAX_RENDERED_ROWS
        );

        let total = MAX_RENDERED_ROWS * 3;
        for selected in [0, 1, MAX_RENDERED_ROWS / 2, total / 2, total - 1] {
            let window = visible_row_window(total, selected);
            assert!(window.start <= selected && selected < window.end);
            assert_eq!(window.end - window.start, MAX_RENDERED_ROWS);
            assert!(window.end <= total);
            let local = local_row_index(total, selected);
            assert!(local < MAX_RENDERED_ROWS);
            assert_eq!(window.start + local, selected);
        }
        // The window clamps at the end instead of running past the list.
        let last = visible_row_window(total, total - 1);
        assert_eq!(last, total - MAX_RENDERED_ROWS..total);
    }
}
