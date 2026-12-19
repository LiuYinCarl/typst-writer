//! Preview pane: the rendered pages on a neutral backdrop, a footer with the
//! page count and zoom, and click-to-source jump.

use std::sync::Arc;

use gpui::{
    Bounds, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, canvas, div, hsla,
    point, px,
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
        let doc = self.active_doc();
        let footer_text = preview_footer_text(&doc.compile_status, doc.pages.len());
        let failed = matches!(doc.compile_status, CompileStatus::Failed(_));
        let pages = doc.pages.clone();
        let bounds_store = Arc::clone(&self.page_bounds);

        v_flex()
            .size_full()
            .debug_selector(|| "preview-pane".into())
            .bg(theme.muted)
            .child(
                // Plain scrollable list. Page display sizes are computed
                // explicitly from the measured pane width; do not rely on
                // the img element's auto-height behaviour. The zoom gestures
                // (Command-scroll, pinch) scale the pages in place. The
                // tracked handle owns the scroll offset, so the cursor
                // follow (`scroll_to_page`) and wheel scrolling share one
                // source of truth.
                with_zoom_gestures(
                    div()
                        .id("preview-scroll")
                        .relative()
                        .flex_1()
                        .min_h_0()
                        // Zoomed pages can exceed the pane width; both axes must
                        // remain reachable instead of clipping the right side.
                        .overflow_scroll()
                        .track_scroll(&self.preview_scroll),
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
        let pane_w = self.preview_pane_content_width();
        let zoom = f64::from(self.settings.zoom);
        let page_sizes = self.active_doc().page_sizes.clone();

        let mut items = Vec::new();
        for (i, image) in pages.iter().enumerate() {
            let (w_pt, h_pt) = page_sizes.get(i).copied().unwrap_or((595.0, 842.0));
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

    /// Width available to a page: the measured pane width minus the side
    /// padding, falling back to a sensible default before the first
    /// measurement lands. Shared by page layout and scroll-target math so
    /// both see the same page sizes.
    pub(crate) fn preview_pane_content_width(&self) -> Pixels {
        self.preview_width
            .lock()
            .unwrap()
            .map(|w| w - px(2.0 * PAGE_PADDING))
            .filter(|w| w.to_f64() > 0.0)
            .unwrap_or(px(FALLBACK_PANE_WIDTH))
    }

    /// Display height of every page as currently laid out in the preview:
    /// the same computation `render_pages` applies, so scroll targets match
    /// what is actually on screen.
    pub(crate) fn preview_display_heights(&self) -> Vec<f64> {
        let pane_w = self.preview_pane_content_width();
        let zoom = f64::from(self.settings.zoom);
        self.active_doc()
            .page_sizes
            .iter()
            .map(|(w_pt, h_pt)| {
                crate::bridge::display_page_size(pane_w, zoom as f32, *w_pt, *h_pt)
                    .1
                    .to_f64()
            })
            .collect()
    }

    /// Scroll the preview to the page holding the cursor, consuming only the
    /// newest compile output: this never submits a compile. The cursor byte is
    /// recorded only after a successful scroll, so a compile that lands later
    /// can retry the pending follow.
    pub(crate) fn sync_preview_to_cursor(&mut self, cx: &mut gpui::Context<Self>) {
        let byte = self.active_doc().editor.read(cx).cursor();
        if !self.settings.scroll_sync {
            return;
        }
        let Some(output) = self.active_doc().last_output.clone() else {
            return;
        };
        let Some(point) = output.jump_from_cursor(byte) else {
            return;
        };
        let Some(page) = output.pages.get(point.page) else {
            return;
        };
        if page.height_px == 0 {
            return;
        }
        // The in-page position as a fraction of the page height; the display
        // scale cancels out, so bitmap pixels are the right unit here.
        let y_fraction = (point.y_px / f64::from(page.height_px)).clamp(0.0, 1.0);
        let heights = self.preview_display_heights();
        scroll_to_page(&self.preview_scroll, &heights, point.page, y_fraction);
        self.synced_cursor_byte = Some(byte);
        cx.notify();
    }

    /// A cursor move (typing, selection, jumps) schedules one preview follow
    /// once the caret settles; a newer move supersedes the pending timer.
    /// No-ops while scroll sync is off, so nothing is scheduled and the
    /// viewport stays wherever the user left it.
    pub(crate) fn schedule_cursor_sync(&mut self, cx: &mut gpui::Context<Self>) {
        if !self.settings.scroll_sync {
            return;
        }
        let byte = self.active_doc().editor.read(cx).cursor();
        if self.synced_cursor_byte == Some(byte) {
            return;
        }
        self.scroll_sync_version += 1;
        let version = self.scroll_sync_version;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CURSOR_SYNC_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this.scroll_sync_version == version {
                    this.sync_preview_to_cursor(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

/// How long the caret must stay still before the preview follows it onto
/// its page. Longer than the compile debounce (`workspace::COMPILE_DEBOUNCE`)
/// so the follow usually sees the output of the keystroke that moved it.
const CURSOR_SYNC_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(200);

/// Top edge of each page in the scroll content's coordinates: the top
/// padding plus the stacked display heights separated by the inter-page gap.
pub(crate) fn preview_page_tops(page_heights: &[f64]) -> Vec<f64> {
    let mut tops = Vec::with_capacity(page_heights.len());
    let mut cursor = f64::from(PAGE_PADDING);
    for height in page_heights {
        tops.push(cursor);
        cursor += height.max(0.0) + f64::from(PAGE_GAP);
    }
    tops
}

/// Content-space scroll target that follows the cursor onto a page.
///
/// `page_tops` lists each page's top edge in content coordinates (what
/// [`preview_page_tops`] builds); out-of-range indexes clamp to the last
/// entry and an empty list yields zero. A page's visible extent is
/// taken as the top-to-top stride to its successor, which folds in the
/// inter-page gap; the last page reuses the previous stride, or the
/// viewport height when it is the only one.
///
/// Positioning policy: the in-page point (`y_fraction` down the page
/// extent) lands at the upper third of the viewport, so the followed
/// position reads near the top of the screen without hugging the edge and
/// keeps some context visible below. The result never goes negative -- the
/// content top is the floor; clamping against the maximum scroll is the
/// caller's job, since only the live handle knows that limit.
pub fn target_scroll_offset(
    page_tops: &[f64],
    viewport_height: f64,
    page_index: usize,
    y_fraction: f64,
) -> f64 {
    if page_tops.is_empty() {
        return 0.0;
    }
    let index = page_index.min(page_tops.len() - 1);
    let top = page_tops[index].max(0.0);
    let viewport = if viewport_height.is_finite() {
        viewport_height.max(0.0)
    } else {
        0.0
    };
    let fraction = if y_fraction.is_finite() {
        y_fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let stride = match page_tops.get(index + 1) {
        Some(&next) => (next - top).max(0.0),
        // Last page: reuse the previous stride, or span the viewport when
        // the document is a single entry.
        None => index
            .checked_sub(1)
            .map(|prev| (top - page_tops[prev]).max(0.0))
            .filter(|stride| *stride > 0.0)
            .unwrap_or(viewport),
    };
    let anchor = top + fraction * stride;
    (anchor - viewport / 3.0).max(0.0)
}

/// Scroll the preview viewport so the followed position on `page_index`
/// lands at the upper third of the viewport (see
/// [`target_scroll_offset`]). `page_heights` are the on-screen display
/// heights in logical pixels, as laid out by `render_pages`. The offset is
/// clamped by the next paint pass, and the horizontal offset is left untouched
/// so a zoomed page overflowing sideways stays put. The handle's current
/// `max_offset` may still describe the previous document, so clamping against
/// it here would make a freshly compiled long document stop short.
pub fn scroll_to_page(
    handle: &gpui::ScrollHandle,
    page_heights: &[f64],
    page_index: usize,
    y_fraction: f64,
) {
    let tops = preview_page_tops(page_heights);
    let viewport = handle.bounds().size.height.to_f64();
    let target = target_scroll_offset(&tops, viewport, page_index, y_fraction);
    // gpui scroll offsets run negative going down; the paint pass clamps the
    // stored value to the content extent after layout.
    let current = handle.offset();
    handle.set_offset(point(current.x, px(-target as f32)));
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
    let Some(output) = this.active_doc().last_output.clone() else {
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

    /// Three pages of display height 842 with the production padding and
    /// gap: tops at 24, then a stride of 862 per page.
    fn three_page_tops() -> Vec<f64> {
        preview_page_tops(&[842.0, 842.0, 842.0])
    }

    #[test]
    fn page_tops_stack_padding_heights_and_gaps() {
        let tops = three_page_tops();
        assert_eq!(tops, vec![24.0, 886.0, 1748.0]);
        assert!(preview_page_tops(&[]).is_empty());
        // Degenerate heights cannot push tops backwards.
        assert_eq!(preview_page_tops(&[0.0, -5.0]), vec![24.0, 44.0]);
    }

    #[test]
    fn scroll_target_sits_a_third_viewport_below_the_anchor() {
        let tops = three_page_tops();
        let viewport = 600.0;
        // Page 2 top minus one third of the viewport.
        assert_eq!(target_scroll_offset(&tops, viewport, 1, 0.0), 686.0);
        // Halfway down page 2: top + 0.5 * 862 - 200.
        assert_eq!(target_scroll_offset(&tops, viewport, 1, 0.5), 1117.0);
        // Bottom of page 2: top + 862 - 200.
        assert_eq!(target_scroll_offset(&tops, viewport, 1, 1.0), 1548.0);
    }

    #[test]
    fn scroll_target_never_leaves_the_content_top() {
        let tops = three_page_tops();
        // Page 1 at its top would place the anchor above the content start;
        // the floor clamps that to zero.
        assert_eq!(target_scroll_offset(&tops, 600.0, 0, 0.0), 0.0);
        assert_eq!(target_scroll_offset(&tops, 600.0, 0, 0.2), 0.0);
        // 24 + 0.5 * 862 - 200 = 255.
        assert_eq!(target_scroll_offset(&tops, 600.0, 0, 0.5), 255.0);
    }

    #[test]
    fn scroll_target_handles_the_last_page_and_single_page() {
        let tops = three_page_tops();
        // The last page reuses the previous stride: 1748 + 862 - 200.
        assert_eq!(target_scroll_offset(&tops, 600.0, 2, 1.0), 2410.0);
        // A single page spans the viewport as its extent: 24 + 450 - 150.
        assert_eq!(target_scroll_offset(&[24.0], 450.0, 0, 1.0), 324.0);
    }

    #[test]
    fn scroll_target_tolerates_out_of_range_and_dirty_inputs() {
        let tops = three_page_tops();
        // Out-of-range indexes clamp to the nearest valid page (the last).
        assert_eq!(
            target_scroll_offset(&tops, 600.0, 99, 0.0),
            target_scroll_offset(&tops, 600.0, 2, 0.0)
        );
        // Empty and non-finite inputs yield a safe zero.
        assert_eq!(target_scroll_offset(&[], 600.0, 0, 0.5), 0.0);
        assert!(target_scroll_offset(&tops, f64::NAN, 1, 0.5).is_finite());
        assert_eq!(
            target_scroll_offset(&tops, 600.0, 1, f64::NAN),
            target_scroll_offset(&tops, 600.0, 1, 0.0)
        );
        // Fractions outside [0, 1] clamp.
        assert_eq!(
            target_scroll_offset(&tops, 600.0, 1, 2.0),
            target_scroll_offset(&tops, 600.0, 1, 1.0)
        );
        assert_eq!(
            target_scroll_offset(&tops, 600.0, 1, -1.0),
            target_scroll_offset(&tops, 600.0, 1, 0.0)
        );
    }
}
