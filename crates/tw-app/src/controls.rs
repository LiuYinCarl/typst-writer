//! Small shared controls and metrics for the window chrome: the pane zoom
//! stepper, the zoom gestures, pane footers, status dots and section
//! headings.

use gpui::{
    Action, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    PinchEvent, Pixels, ScrollEvent, Stateful, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Disableable, Sizable, h_flex};

use crate::assets::Lucide;
use crate::settings::{MAX_ZOOM, MIN_ZOOM, PreviewSide, ZOOM_STEP};
use crate::workspace::{WorkspaceView, ZoomTarget};
use crate::{ZoomIn, ZoomOut};

/// Height of the strip under the editor and preview panes.
pub const FOOTER_HEIGHT: f32 = 26.0;
/// Height of the window status bar.
pub const STATUS_BAR_HEIGHT: f32 = 24.0;
/// Height of the heading strip of a panel.
pub const PANEL_HEADER_HEIGHT: f32 = 40.0;
/// Size of the secondary text used across the chrome.
pub const SMALL_TEXT: f32 = 11.0;
/// How long a freshly inserted symbol keeps its confirmation mark.
pub const INSERTED_FLASH: std::time::Duration = std::time::Duration::from_millis(700);
/// How much one pixel of Command-scroll changes the zoom, as a factor.
const SCROLL_ZOOM_SENSITIVITY: f32 = 0.0025;
/// Largest zoom change a single scroll event may apply.
const SCROLL_ZOOM_LIMIT: f32 = 0.25;

/// Zoom stepper shown in a pane footer: minus, the percentage, plus.
///
/// `prefix` seeds the element ids (`{prefix}-zoom-out`, `{prefix}-zoom-label`,
/// `{prefix}-zoom-in`), which the UI tests use as selectors.
pub(crate) fn zoom_stepper(
    prefix: &'static str,
    aria_prefix: &'static str,
    zoom: f32,
    target: ZoomTarget,
    cx: &mut Context<WorkspaceView>,
) -> impl IntoElement {
    let selector = format!("{prefix}-zoom-label");
    let label = Button::new(gpui::ElementId::Name(selector.clone().into()))
        .ghost()
        .xsmall()
        .debug_selector(move || selector.clone())
        // The percentage changes width between values; a fixed box keeps the
        // stepper from jittering under the pointer.
        .w(px(42.0))
        .px_0()
        .text_size(px(SMALL_TEXT))
        .label(format!("{:.0}%", zoom * 100.0))
        .accessibility_label(format!("{aria_prefix}缩放 {:.0}%", zoom * 100.0))
        .tooltip("复位缩放")
        .on_click(cx.listener(move |this, _, _, cx| this.adjust_zoom(target, 0.0, cx)));

    h_flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .child(step_button(
            prefix,
            "zoom-out",
            Lucide::Minus,
            format!("缩小{aria_prefix}"),
            &ZoomOut,
            zoom > MIN_ZOOM,
            target,
            -ZOOM_STEP,
            cx,
        ))
        .child(label)
        .child(step_button(
            prefix,
            "zoom-in",
            Lucide::Plus,
            format!("放大{aria_prefix}"),
            &ZoomIn,
            zoom < MAX_ZOOM,
            target,
            ZOOM_STEP,
            cx,
        ))
}

#[allow(clippy::too_many_arguments)]
fn step_button(
    prefix: &'static str,
    suffix: &'static str,
    icon: Lucide,
    tooltip: String,
    action: &'static dyn Action,
    enabled: bool,
    target: ZoomTarget,
    delta: f32,
    cx: &mut Context<WorkspaceView>,
) -> Button {
    let selector = format!("{prefix}-{suffix}");
    Button::new(gpui::ElementId::Name(selector.clone().into()))
        .ghost()
        .xsmall()
        .debug_selector(move || selector.clone())
        .icon(icon)
        .disabled(!enabled)
        .tooltip_with_action(tooltip, action, None)
        .on_click(cx.listener(move |this, _, _, cx| this.adjust_zoom(target, delta, cx)))
}

/// The collapse quick button of a pane footer, placed leftmost: clicking it
/// hides the pane it lives in. The icon is the panel-close mark of the side
/// that pane currently occupies (the editor sits opposite the preview), so
/// the arrow reads as folding that side away. This button only ever hides;
/// a hidden pane brings its footer down with it, and showing the pane
/// again is the toolbar buttons' and the view menu's job.
pub(crate) fn pane_hide_button(
    target: ZoomTarget,
    side: PreviewSide,
    cx: &mut Context<WorkspaceView>,
) -> Button {
    let (icon, tooltip, selector) = match (target, side) {
        (ZoomTarget::Preview, PreviewSide::Right) => {
            (Lucide::PanelRightClose, "隐藏预览", "preview-hide")
        }
        (ZoomTarget::Preview, PreviewSide::Left) => {
            (Lucide::PanelLeftClose, "隐藏预览", "preview-hide")
        }
        (ZoomTarget::Editor, PreviewSide::Right) => {
            (Lucide::PanelLeftClose, "隐藏编辑器", "editor-hide")
        }
        (ZoomTarget::Editor, PreviewSide::Left) => {
            (Lucide::PanelRightClose, "隐藏编辑器", "editor-hide")
        }
    };
    Button::new(gpui::ElementId::Name(selector.into()))
        .ghost()
        .xsmall()
        .debug_selector(move || selector.to_string())
        .icon(icon)
        .tooltip(tooltip)
        .on_click(cx.listener(move |this, _, window, cx| match target {
            ZoomTarget::Editor => this.set_editor_visible(false, window, cx),
            ZoomTarget::Preview => this.set_preview_visible(false, window, cx),
        }))
}

/// Give a pane the system's zoom gestures: Command-scroll and pinch both
/// scale the pane under the pointer.
pub(crate) fn with_zoom_gestures(
    pane: Stateful<Div>,
    target: ZoomTarget,
    cx: &mut Context<WorkspaceView>,
) -> Stateful<Div> {
    pane.on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
        if !is_zoom_scroll(event) {
            return;
        }
        this.zoom_by_factor(target, scroll_zoom_factor(event), cx);
        // A zoom gesture must not also scroll the pane.
        cx.stop_propagation();
    }))
    .on_pinch(cx.listener(move |this, event: &PinchEvent, _, cx| {
        this.zoom_by_factor(target, event.delta, cx);
    }))
}

/// Whether a scroll event is the Command-scroll zoom gesture.
pub fn is_zoom_scroll(event: &ScrollEvent) -> bool {
    zoom_modifier_active(event.modifiers, cfg!(target_os = "macos"))
}

fn zoom_modifier_active(modifiers: gpui::Modifiers, macos: bool) -> bool {
    if macos {
        modifiers.platform
    } else {
        modifiers.control
    }
}

/// Zoom factor implied by a Command-scroll delta: scrolling toward the top
/// of the document zooms in.
pub fn scroll_zoom_factor(event: &ScrollEvent) -> f32 {
    let dy = f32::from(event.delta.pixel_delta(px(20.0)).y);
    (dy * SCROLL_ZOOM_SENSITIVITY).clamp(-SCROLL_ZOOM_LIMIT, SCROLL_ZOOM_LIMIT)
}

/// The strip along the bottom of a pane: quiet text and controls on the
/// window background, separated from the content by a hairline.
pub fn pane_footer(cx: &gpui::App) -> Div {
    h_flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(FOOTER_HEIGHT))
        .px(px(12.0))
        .bg(cx.theme().background)
        .border_t_1()
        .border_color(cx.theme().border)
        .text_size(px(SMALL_TEXT))
        .text_color(cx.theme().muted_foreground)
}

/// A small filled circle that reports a state (compiling, ok, offline).
pub fn status_dot(color: gpui::Hsla, size: f32) -> gpui::AnyElement {
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

/// Heading of a section inside a panel, in the quiet 11pt semibold the
/// system uses for collection section headers.
pub fn section_header(text: impl Into<gpui::SharedString>, cx: &gpui::App) -> Div {
    div()
        .text_size(px(SMALL_TEXT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Inset that keeps a panel's contents off its edges.
pub const fn panel_inset() -> Pixels {
    px(12.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, Point, ScrollDelta, ScrollSource, TouchPhase};

    fn scroll(delta_y: f32, modifiers: Modifiers) -> ScrollEvent {
        ScrollEvent {
            position: Point::default(),
            delta: ScrollDelta::Pixels(Point::new(px(0.0), px(delta_y))),
            modifiers,
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::default(),
        }
    }

    #[test]
    fn only_command_scroll_is_a_zoom_gesture() {
        let plain = scroll(10.0, Modifiers::default());
        assert!(!is_zoom_scroll(&plain));
        let (zoom, other) = if cfg!(target_os = "macos") {
            (
                Modifiers {
                    platform: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    control: true,
                    ..Modifiers::default()
                },
            )
        } else {
            (
                Modifiers {
                    control: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    platform: true,
                    ..Modifiers::default()
                },
            )
        };
        assert!(is_zoom_scroll(&scroll(10.0, zoom)));
        assert!(!is_zoom_scroll(&scroll(10.0, other)));
    }

    #[test]
    fn zoom_modifier_follows_platform_convention() {
        let command = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        let control = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        assert!(zoom_modifier_active(command, true));
        assert!(!zoom_modifier_active(control, true));
        assert!(zoom_modifier_active(control, false));
        assert!(!zoom_modifier_active(command, false));
    }

    #[test]
    fn scrolling_up_zooms_in_and_the_step_is_bounded() {
        let in_event = scroll(
            40.0,
            Modifiers {
                platform: true,
                ..Modifiers::default()
            },
        );
        assert!((scroll_zoom_factor(&in_event) - 0.1).abs() < 1e-5);
        let modifiers = in_event.modifiers;
        let out_event = scroll(-40.0, modifiers);
        assert!((scroll_zoom_factor(&out_event) + 0.1).abs() < 1e-5);
        let huge = scroll(1_000_000.0, modifiers);
        assert_eq!(scroll_zoom_factor(&huge), SCROLL_ZOOM_LIMIT);
    }
}
