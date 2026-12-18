//! Preview pane: the rendered pages on a neutral backdrop, a footer with the
//! page count and zoom, and click-to-source jump.

use std::sync::Arc;

use gpui::{
    Bounds, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, canvas, div, hsla, px,
};
use gpui_component::{ActiveTheme, v_flex};

use crate::controls::{SMALL_TEXT, pane_footer, with_zoom_gestures, zoom_stepper};
use crate::workspace::{CompileStatus, WorkspaceView, ZoomTarget};

/// Space around and between pages, in logical pixels.
const PAGE_PADDING: f32 = 24.0;
const PAGE_GAP: f32 = 20.0;
/// Width assumed before the pane has been measured.
const FALLBACK_PANE_WIDTH: f32 = 560.0;

impl WorkspaceView {
    pub(crate) fn render_preview_pane(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme().clone();
        let footer_text = preview_footer_text(&self.compile_status, self.pages.len());
        let failed = matches!(self.compile_status, CompileStatus::Failed(_));
        let pages = self.pages.clone();
        let bounds_store = Arc::clone(&self.page_bounds);

        v_flex()
            .size_full()
            .debug_selector(|| "preview-pane".into())
            .bg(theme.muted)
            .child(
                // Plain scrollable list. Page display sizes are computed
                // explicitly from the measured pane width; do not rely on
                // the img element's auto-height behaviour. The zoom gestures
                // (Command-scroll, pinch) scale the pages in place.
                with_zoom_gestures(
                    div()
                        .id("preview-scroll")
                        .relative()
                        .flex_1()
                        .min_h_0()
                        // Zoomed pages can exceed the pane width; both axes must
                        // remain reachable instead of clipping the right side.
                        .overflow_scroll(),
                    ZoomTarget::Preview,
                    cx,
                )
                .child(
                    canvas(
                        {
                            let width_store = Arc::clone(&self.preview_width);
                            move |bounds, _, _| {
                                let mut slot = width_store.lock().unwrap();
                                let changed = slot.filter(|w| *w == bounds.size.width).is_none();
                                *slot = Some(bounds.size.width);
                                changed
                            }
                        },
                        {
                            let view = cx.entity().downgrade();
                            move |_, changed, _, cx| {
                                if changed {
                                    view.update(cx, |_, cx| cx.notify()).ok();
                                }
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    v_flex()
                        .p(px(PAGE_PADDING))
                        .gap(px(PAGE_GAP))
                        .children(self.render_pages(&pages, &bounds_store, cx)),
                ),
            )
            .child(
                pane_footer(cx)
                    .debug_selector(|| "preview-footer".into())
                    .child(
                        div()
                            .text_size(px(SMALL_TEXT))
                            .text_color(if failed {
                                theme.danger
                            } else {
                                theme.muted_foreground
                            })
                            .child(footer_text),
                    )
                    .child(div().flex_1())
                    .child(zoom_stepper(
                        "preview",
                        "渲染区",
                        self.settings.zoom,
                        ZoomTarget::Preview,
                        cx,
                    )),
            )
    }

    fn render_pages(
        &self,
        pages: &[Arc<gpui::RenderImage>],
        bounds_store: &Arc<std::sync::Mutex<Vec<Option<gpui::Bounds<Pixels>>>>>,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();
        // Display width: measured pane width minus padding, clamped; a
        // sensible default applies before the first measurement lands.
        let pane_w = self
            .preview_width
            .lock()
            .unwrap()
            .map(|w| w - px(2.0 * PAGE_PADDING))
            .filter(|w| w.to_f64() > 0.0)
            .unwrap_or(px(FALLBACK_PANE_WIDTH));
        let zoom = f64::from(self.settings.zoom);

        let mut items = Vec::new();
        for (i, image) in pages.iter().enumerate() {
            let (w_pt, h_pt) = self.page_sizes.get(i).copied().unwrap_or((595.0, 842.0));
            let (display_w, display_h) =
                crate::bridge::display_page_size(pane_w, zoom as f32, w_pt, h_pt);
            let page_bounds = Arc::clone(bounds_store);
            let view = view.clone();
            items.push(
                div()
                    .id(gpui::ElementId::Name(format!("page-{i}").into()))
                    .debug_selector(move || format!("page-{i}"))
                    // Auto margins center a page narrower than the pane and
                    // give way when it is wider, so no edge goes unreachable.
                    .mx_auto()
                    .flex_none()
                    .w(display_w)
                    .h(display_h)
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(theme.foreground.opacity(0.08))
                    .shadow(page_shadow())
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                if let Some(slot) = page_bounds.lock().unwrap().get_mut(i) {
                                    *slot = Some(bounds);
                                }
                                bounds
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        gpui::img(gpui::ImageSource::Render(Arc::clone(image)))
                            .w(display_w)
                            .h(display_h)
                            .object_fit(gpui::ObjectFit::Fill)
                            .rounded(px(3.0)),
                    )
                    .on_mouse_down(MouseButton::Left, {
                        let index = i;
                        let page_bounds = Arc::clone(bounds_store);
                        let view = view.clone();
                        move |event: &gpui::MouseDownEvent, window, cx| {
                            let bounds = page_bounds.lock().unwrap().get(index).copied().flatten();
                            let position = event.position;
                            view.update(cx, |this, cx| {
                                handle_page_click(this, index, bounds, position, window, cx);
                            })
                            .ok();
                        }
                    })
                    .into_any_element(),
            );
        }
        if items.is_empty() {
            items.push(
                div()
                    .w_full()
                    .py(px(48.0))
                    .text_center()
                    .text_size(px(SMALL_TEXT))
                    .text_color(theme.muted_foreground)
                    .child("暂无预览内容")
                    .into_any_element(),
            );
        }
        items
    }
}

/// Caption of the preview footer.
pub fn preview_footer_text(status: &CompileStatus, pages: usize) -> String {
    match status {
        CompileStatus::Compiling => "正在编译…".to_string(),
        CompileStatus::Ok(_) if pages == 0 => "暂无预览内容".to_string(),
        CompileStatus::Ok(_) => format!("{pages} 页"),
        CompileStatus::Failed(_) => "编译失败".to_string(),
    }
}

/// A sheet of paper resting on the backdrop: a hairline and two soft layers.
fn page_shadow() -> Vec<gpui::BoxShadow> {
    vec![
        gpui_component::box_shadow(
            px(0.0),
            px(1.0),
            px(1.5),
            px(0.0),
            hsla(0.0, 0.0, 0.0, 0.10),
        ),
        gpui_component::box_shadow(
            px(0.0),
            px(6.0),
            px(8.0),
            px(-2.0),
            hsla(0.0, 0.0, 0.0, 0.10),
        ),
        gpui_component::box_shadow(
            px(0.0),
            px(18.0),
            px(22.0),
            px(-8.0),
            hsla(0.0, 0.0, 0.0, 0.08),
        ),
    ]
}

/// Map a click on a page image back to a source range and move the cursor.
fn handle_page_click(
    this: &mut WorkspaceView,
    page: usize,
    bounds: Option<Bounds<Pixels>>,
    click: gpui::Point<Pixels>,
    window: &mut Window,
    cx: &mut gpui::Context<WorkspaceView>,
) {
    let Some(bounds) = bounds else { return };
    let Some(output) = this.last_output.clone() else {
        return;
    };
    let Some(page_image) = output.pages.get(page) else {
        return;
    };
    let local_x = (click.x - bounds.origin.x).to_f64().max(0.0);
    let local_y = (click.y - bounds.origin.y).to_f64().max(0.0);
    let Some((x, y)) = crate::bridge::display_point_to_page_pixel(
        local_x,
        local_y,
        bounds.size.width.to_f64(),
        bounds.size.height.to_f64(),
        page_image.width_px,
        page_image.height_px,
    ) else {
        return;
    };
    if let Some(range) = output.jump_from_click(page, x, y) {
        let start = range.start;
        this.jump_to_byte(start, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footer_names_the_page_count_or_the_problem() {
        assert_eq!(
            preview_footer_text(&CompileStatus::Compiling, 3),
            "正在编译…"
        );
        assert_eq!(preview_footer_text(&CompileStatus::Ok(12), 3), "3 页");
        assert_eq!(preview_footer_text(&CompileStatus::Ok(12), 1), "1 页");
        assert_eq!(
            preview_footer_text(&CompileStatus::Ok(12), 0),
            "暂无预览内容"
        );
        assert_eq!(
            preview_footer_text(&CompileStatus::Failed("2 个错误".to_string()), 3),
            "编译失败"
        );
    }
}
