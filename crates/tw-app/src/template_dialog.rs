//! Template picker dialog: a centered card listing the built-in templates
//! from [`crate::templates`], usable with the keyboard (up/down/enter/escape)
//! or the mouse.
//!
//! The workspace mounts it through the "File > New from Template" menu entry
//! (Shift+Cmd+N), feeds pre-rendered page thumbnails via
//! [`TemplatePicker::with_thumbnails`], and closes it from the pick/cancel
//! callbacks by loading the picked source into the editor.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, ElementId, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, hsla,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Sizable as _, h_flex, v_flex};

use crate::assets::Lucide;
use crate::controls::SMALL_TEXT;
use crate::templates::{self, TemplateMeta};

/// Width of the dialog card, in logical pixels.
const DIALOG_WIDTH: f32 = 560.0;
/// Height fraction of the window the card may occupy before its list scrolls.
const DIALOG_MAX_HEIGHT: f32 = 0.8;
/// Thumbnail box size; an A4 page at 56 px wide is 79 px tall.
const THUMBNAIL_W: f32 = 56.0;
const THUMBNAIL_H: f32 = 79.0;

/// A keyboard key the dialog reacts to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogKey {
    Up,
    Down,
    Confirm,
    Cancel,
    Other,
}

/// Map a GPUI keystroke name to the dialog action it triggers.
fn classify_key(key: &str) -> DialogKey {
    match key {
        "up" => DialogKey::Up,
        "down" => DialogKey::Down,
        "enter" => DialogKey::Confirm,
        "escape" => DialogKey::Cancel,
        _ => DialogKey::Other,
    }
}

/// Move the selected row by `delta`, clamping at both ends of the list.
fn move_selection(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let target = current as isize + delta;
    target.clamp(0, len as isize - 1) as usize
}

/// The template id behind a row index, or `None` when out of bounds.
fn template_id_at(index: usize) -> Option<&'static str> {
    templates::all().get(index).map(|meta| meta.id)
}

/// The footer hint describing the keyboard interaction.
fn interaction_hint() -> &'static str {
    "上下键选择，回车确认，Esc 关闭"
}

/// What the dialog tells the outside world when a template is picked.
type PickCallback = dyn Fn(&'static str, &mut Window, &mut App);
/// What the dialog tells the outside world when it should close.
type CancelCallback = dyn Fn(&mut Window, &mut App);

/// A centered modal card listing the built-in templates.
///
/// The caller constructs it with [`TemplatePicker::new`], keeps it in an
/// `Entity`, focuses it (the first render also self-focuses) and reacts to the
/// pick/cancel callbacks. Rendering it full-screen over the workspace gives
/// the dimmed backdrop for free.
pub struct TemplatePicker {
    focus: gpui::FocusHandle,
    scroll_handle: gpui::ScrollHandle,
    selected: usize,
    mounted: bool,
    /// Pre-rendered first-page previews keyed by template id. Rows without an
    /// entry show a neutral placeholder box; the workspace fills this map on
    /// a background task right after mounting the dialog.
    thumbnails: HashMap<&'static str, Arc<gpui::RenderImage>>,
    on_pick: Box<PickCallback>,
    on_cancel: Option<Box<CancelCallback>>,
}

impl TemplatePicker {
    /// Build the picker; `on_pick` receives the picked template's stable id.
    pub fn new(
        cx: &mut Context<Self>,
        on_pick: impl Fn(&'static str, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll_handle: gpui::ScrollHandle::new(),
            selected: 0,
            mounted: false,
            thumbnails: HashMap::new(),
            on_pick: Box::new(on_pick),
            on_cancel: None,
        }
    }

    /// Attach pre-rendered page previews; rows show them when present.
    pub fn with_thumbnails(
        mut self,
        thumbnails: HashMap<&'static str, Arc<gpui::RenderImage>>,
    ) -> Self {
        self.thumbnails = thumbnails;
        self
    }

    /// Replace the thumbnail map in place, preserving keyboard selection,
    /// scroll offset and focus while the background render finishes.
    pub fn set_thumbnails(&mut self, thumbnails: HashMap<&'static str, Arc<gpui::RenderImage>>) {
        self.thumbnails = thumbnails;
    }

    /// Attach a callback fired when the dialog should close without picking.
    pub fn with_on_cancel(mut self, on_cancel: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(on_cancel));
        self
    }

    /// Confirm the selected row: report its id and let the caller close.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = template_id_at(self.selected) else {
            return;
        };
        (self.on_pick)(id, window, cx);
    }

    /// Close without picking.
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
        match classify_key(&event.keystroke.key) {
            DialogKey::Down => {
                self.selected = move_selection(self.selected, 1, templates::all().len());
                self.scroll_handle.scroll_to_item(self.selected);
                cx.notify();
            }
            DialogKey::Up => {
                self.selected = move_selection(self.selected, -1, templates::all().len());
                self.scroll_handle.scroll_to_item(self.selected);
                cx.notify();
            }
            DialogKey::Confirm => {
                window.prevent_default();
                self.confirm(window, cx);
            }
            DialogKey::Cancel => {
                window.prevent_default();
                self.cancel(window, cx);
            }
            DialogKey::Other => {}
        }
    }

    /// One row of the grid: thumbnail slot, name and description.
    fn render_row(
        &self,
        index: usize,
        meta: &'static TemplateMeta,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = index == self.selected;
        let slot = match self.thumbnails.get(meta.id) {
            Some(image) => gpui::img(gpui::ImageSource::Render(Arc::clone(image)))
                .flex_none()
                .w(px(THUMBNAIL_W))
                .h(px(THUMBNAIL_H))
                .object_fit(gpui::ObjectFit::Contain)
                .rounded(px(4.0))
                .border_1()
                .border_color(theme.border)
                .into_any_element(),
            None => {
                // No thumbnail yet: a neutral placeholder keeps the rows
                // aligned until the background rendering is wired up.
                div()
                    .flex_none()
                    .w(px(THUMBNAIL_W))
                    .h(px(THUMBNAIL_H))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted)
                    .into_any_element()
            }
        };

        div()
            .id(ElementId::Name(format!("template-row-{}", meta.id).into()))
            .debug_selector(move || format!("template-row-{}", meta.id))
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.0))
            .px(px(12.0))
            .py(px(8.0))
            .mb(px(4.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .when(selected, |row| row.bg(theme.secondary))
            .hover(|style| style.bg(theme.secondary_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.selected = index;
                    this.confirm(window, cx);
                }),
            )
            .child(slot)
            .child(
                v_flex()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(meta.name),
                    )
                    .child(
                        div()
                            .text_size(px(SMALL_TEXT))
                            .text_color(theme.muted_foreground)
                            .child(meta.description),
                    ),
            )
            .into_any_element()
    }
}

impl Focusable for TemplatePicker {
    fn focus_handle(&self, _cx: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Render for TemplatePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if !self.mounted {
            self.mounted = true;
            // Take focus so the keyboard works without a prior click.
            window.focus(&self.focus, cx);
        }
        let rows: Vec<AnyElement> = templates::all()
            .iter()
            .enumerate()
            .map(|(index, meta)| self.render_row(index, meta, cx))
            .collect();

        div()
            .id("template-dialog-overlay")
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
                    .max_h(relative(DIALOG_MAX_HEIGHT))
                    .overflow_hidden()
                    .bg(theme.background)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(px(10.0))
                    .shadow(vec![gpui_component::box_shadow(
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
                                    .child("新建自模板"),
                            )
                            .child(div().flex_1())
                            .child(
                                Button::new("template-dialog-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(Lucide::X)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        // The scrollable grid of templates.
                        div()
                            .id("template-dialog-list")
                            .debug_selector(|| "template-dialog-list".into())
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .px(px(10.0))
                            .pb(px(4.0))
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
                                    .child(interaction_hint()),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_rows_match_the_catalog() {
        // The grid renders one row per catalog entry, in catalog order.
        assert_eq!(templates::all().len(), 7);
        for (index, meta) in templates::all().iter().enumerate() {
            assert_eq!(template_id_at(index), Some(meta.id));
        }
        assert_eq!(template_id_at(templates::all().len()), None);
    }

    #[test]
    fn selection_starts_on_the_first_template() {
        assert_eq!(template_id_at(0), Some("blank"));
    }

    #[test]
    fn selection_movement_clamps_at_both_ends() {
        assert_eq!(move_selection(0, -1, 7), 0);
        assert_eq!(move_selection(0, 1, 7), 1);
        assert_eq!(move_selection(3, 2, 7), 5);
        assert_eq!(move_selection(6, 1, 7), 6);
        assert_eq!(move_selection(6, -2, 7), 4);
        assert_eq!(move_selection(0, 1, 0), 0, "empty list stays at zero");
        assert_eq!(move_selection(0, 5, 1), 0, "single row stays put");
    }

    #[test]
    fn keyboard_keys_map_to_dialog_actions() {
        assert_eq!(classify_key("up"), DialogKey::Up);
        assert_eq!(classify_key("down"), DialogKey::Down);
        assert_eq!(classify_key("enter"), DialogKey::Confirm);
        assert_eq!(classify_key("escape"), DialogKey::Cancel);
        assert_eq!(classify_key("a"), DialogKey::Other);
    }

    #[test]
    fn hint_names_all_three_interactions() {
        let hint = interaction_hint();
        assert!(hint.contains("上下"), "{hint}");
        assert!(hint.contains("回车"), "{hint}");
        assert!(hint.contains("Esc"), "{hint}");
    }
}
