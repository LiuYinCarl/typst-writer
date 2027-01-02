//! Preview pane: the rendered pages on a neutral backdrop, a footer with the
//! page count and zoom, and click-to-source jump.

use std::sync::Arc;

use gpui::AppContext as _;
use gpui::{
    Bounds, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    ScrollEvent, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, canvas,
    div, hsla, point, prelude::FluentBuilder as _, px,
};
use gpui_component::text::{TextView, TextViewState};
use gpui_component::{ActiveTheme, v_flex};

use crate::controls::{
    SMALL_TEXT, is_zoom_scroll, pane_footer, pane_hide_button, with_zoom_gestures, zoom_stepper,
};
use crate::workspace::{CompileStatus, WorkspaceView, ZoomTarget, draggable_preview_footer};

/// Space around and between pages, in logical pixels.
const PAGE_PADDING: f32 = 24.0;
const PAGE_GAP: f32 = 20.0;
/// Width assumed before the pane has been measured.
const FALLBACK_PANE_WIDTH: f32 = 560.0;
/// Pointer displacement above which a press turns into a pan instead of a
/// click. Larger than the framework's own drag threshold (2 px) so a shaky
/// click still lands as a click-to-source jump.
const PAN_LIFT_THRESHOLD_PX: f64 = 4.0;

/// In-flight preview pan: where the press anchored in window coordinates
/// and the scroll offset at that moment. `lifted` flips once the pointer
/// passes [`PAN_LIFT_THRESHOLD_PX`], which turns the gesture from a
/// candidate click into a pan.
pub(crate) struct PreviewPanDrag {
    anchor_position: gpui::Point<Pixels>,
    anchor_offset: gpui::Point<Pixels>,
    lifted: bool,
}

impl WorkspaceView {
    pub(crate) fn render_preview_pane(
        &mut self,
        _window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme().clone();
        // The pane renders the preview entry: the pinned document while a
        // pin is set, the active document otherwise. A Markdown entry never
        // touches the page pipeline; its pane renders the document
        // directly.
        if self.entry_kind() == crate::workspace::DocumentKind::Markdown {
            return self.render_markdown_preview(cx);
        }
        let status = self.entry_status().clone();
        let footer_text = preview_footer_text(&status, self.entry_pages().len());
        let failed = matches!(status, CompileStatus::Failed(_));
        let pages = self.entry_pages().to_vec();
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
                // follow (`scroll_to_page`), wheel scrolling and the reverse
                // follow all share one source of truth.
                with_zoom_gestures(
                    div()
                        .id("preview-scroll")
                        .debug_selector(|| "preview-scroll".into())
                        .relative()
                        .flex_1()
                        .min_h_0()
                        // Zoomed pages can exceed the pane width; both axes must
                        // remain reachable instead of clipping the right side.
                        .overflow_scroll()
                        .track_scroll(&self.preview_scroll)
                        // User wheel scrolling feeds the reverse follow: once
                        // the preview settles, the editor scrolls to the
                        // source that rendered at the viewport center. The
                        // Command-scroll zoom gesture is excluded here --
                        // zooming must never read as scrolling, and the zoom
                        // handler below stops it from scrolling the pane.
                        .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                            if is_zoom_scroll(event) {
                                return;
                            }
                            this.note_preview_user_scroll(cx);
                        }))
                        // Press-drag pans the viewport on both axes -- the one
                        // input path a desktop mouse has to reach zoomed
                        // overflow. The release is judged in `end_preview_pan`:
                        // past the lift threshold it was a pan, below it the
                        // gesture stays a click-to-source jump. A release that
                        // lands outside the pane's bounds clears the gesture
                        // through the out listener.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                                this.begin_preview_pan(event.position);
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                            this.drag_preview_pan(event, cx);
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                                this.end_preview_pan(event.position, window, cx);
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.cancel_preview_pan();
                            }),
                        ),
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
                    // The scrollable content box is as wide as its widest
                    // page: a stretched box only overflows visually, the
                    // paint clamp would zero every horizontal pan, and no
                    // input (wheel or drag) could ever reach the sides.
                    // flex_none keeps the explicit width -- the default
                    // shrink would squeeze the box back to the viewport.
                    v_flex()
                        .debug_selector(|| "preview-content".into())
                        .flex_none()
                        .w(self.preview_content_width())
                        .p(px(PAGE_PADDING))
                        .gap(px(PAGE_GAP))
                        .children(self.render_pages(&pages, &bounds_store, cx)),
                ),
            )
            .child(
                // The footer strip doubles as the flip handle: dragging it
                // to the other half of the window moves the preview there
                // (see `workspace::pane_flip`). The handle is the strip
                // itself, so the zoom gestures on the scroll area above
                // never compete for the same press; while the drag is in
                // flight the handle dims, marking the source it was
                // lifted from.
                draggable_preview_footer(
                    pane_footer(cx)
                        .debug_selector(|| "preview-footer".into())
                        .when(self.pane_flip.is_some(), |footer| footer.opacity(0.45))
                        // The pane's own collapse entry, leftmost like the
                        // editor footer's.
                        .child(pane_hide_button(
                            ZoomTarget::Preview,
                            self.settings.preview_side,
                            cx,
                        ))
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
                    cx,
                ),
            )
    }

    /// The [`Self::render_preview_pane`] branch for a Markdown entry: the
    /// document rendered directly, no pages, zoom or cursor follow. The
    /// footer keeps the flip handle and the collapse entry so the pane
    /// behaves like its Typst sibling; the zoom stepper is left out since
    /// there are no page images to scale.
    fn render_markdown_preview(&mut self, cx: &mut gpui::Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let state = self.sync_markdown_view(cx);

        v_flex()
            .size_full()
            .debug_selector(|| "preview-pane".into())
            .bg(theme.muted)
            .child(
                div()
                    .id("markdown-preview-scroll")
                    .debug_selector(|| "markdown-preview".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&self.preview_scroll)
                    .child(
                        v_flex()
                            .px(px(PAGE_PADDING))
                            .py(px(PAGE_PADDING))
                            .child(TextView::new(&state)),
                    ),
            )
            .child(draggable_preview_footer(
                pane_footer(cx)
                    .debug_selector(|| "preview-footer".into())
                    .when(self.pane_flip.is_some(), |footer| footer.opacity(0.45))
                    .child(pane_hide_button(
                        ZoomTarget::Preview,
                        self.settings.preview_side,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(SMALL_TEXT))
                            .text_color(theme.muted_foreground)
                            .child("Markdown 预览"),
                    )
                    .child(div().flex_1()),
                cx,
            ))
    }

    /// The TextViewState the preview entry renders, kept in step with the
    /// entry's content. The workspace caches the source against the entry
    /// path and an edit-version/disk-snapshot stamp, so an unchanged entry
    /// returns no text at all: this path neither copies the full buffer nor
    /// touches the view. A changed source is pushed through `set_text`,
    /// which the view parses incrementally and with the selection kept. A
    /// new entry (tab switch, pin) builds the state against its path.
    fn sync_markdown_view(&mut self, cx: &mut gpui::Context<Self>) -> Entity<TextViewState> {
        let (source, text) = self.markdown_preview_source_and_text(cx);
        if self.markdown_view_source == source
            && let Some(state) = self.markdown_view.as_ref()
        {
            let state = state.clone();
            if let Some(text) = text {
                state.update(cx, |state, cx| state.set_text(&text, cx));
            }
            return state;
        }
        let state = cx.new(|cx| TextViewState::markdown(text.as_deref().unwrap_or_default(), cx));
        self.markdown_view = Some(state.clone());
        self.markdown_view_source = source;
        state
    }

    fn render_pages(
        &self,
        pages: &[Arc<gpui::RenderImage>],
        bounds_store: &Arc<std::sync::Mutex<Vec<Option<gpui::Bounds<Pixels>>>>>,
        cx: &mut gpui::Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = cx.theme().clone();
        // Display width: measured pane width minus padding, clamped; a
        // sensible default applies before the first measurement lands.
        let pane_w = self.preview_pane_content_width();
        let zoom = f64::from(self.settings.zoom);
        let page_sizes = self.entry_page_sizes().to_vec();

        let mut items = Vec::new();
        for (i, image) in pages.iter().enumerate() {
            let (w_pt, h_pt) = page_sizes.get(i).copied().unwrap_or((595.0, 842.0));
            let (display_w, display_h) =
                crate::bridge::display_page_size(pane_w, zoom as f32, w_pt, h_pt);
            let page_bounds = Arc::clone(bounds_store);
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
                    // Press handling lives on the scroll area above: it owns
                    // the pan gesture and the below-threshold click-to-source
                    // jump, which it resolves through the page bounds the
                    // canvas here records.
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

    /// Width of the preview's scrollable content box: the widest page's
    /// display width, at least the pane content width, plus the side
    /// padding. Pages narrower than the pane center against the pane width
    /// through their auto margins, exactly as before; a zoomed page wider
    /// than the pane widens the box, which is what puts its overflow into
    /// the scroll extent in the first place.
    fn preview_content_width(&self) -> Pixels {
        let pane_w = self.preview_pane_content_width();
        let zoom = f64::from(self.settings.zoom);
        let widest = self
            .entry_page_sizes()
            .iter()
            .map(|(w_pt, h_pt)| {
                let (w, _) = crate::bridge::display_page_size(pane_w, zoom as f32, *w_pt, *h_pt);
                w
            })
            .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            .unwrap_or(pane_w);
        if widest > pane_w {
            widest + px(2.0 * PAGE_PADDING)
        } else {
            pane_w + px(2.0 * PAGE_PADDING)
        }
    }

    /// Anchor a press on the scroll area as a pan candidate. The release
    /// still decides: below the lift threshold it is a click-to-source
    /// jump, past it the gesture has been panning since the pointer crossed.
    fn begin_preview_pan(&mut self, position: gpui::Point<Pixels>) {
        self.preview_pan = Some(PreviewPanDrag {
            anchor_position: position,
            anchor_offset: self.preview_scroll.offset(),
            lifted: false,
        });
    }

    /// Fold one pointer move into the in-flight pan. Below the lift
    /// threshold nothing moves yet, so a shaky click never reads as a drag;
    /// past it the scroll offset tracks the press anchor, which makes the
    /// content follow the pointer on both axes -- the only input path a
    /// desktop mouse has to reach zoomed overflow. Each applied move arms
    /// the same settle timer as a wheel burst, with the baseline recorded
    /// before the offset moves, so a finished pan feeds the reverse editor
    /// follow exactly like scrolling does.
    fn drag_preview_pan(&mut self, event: &gpui::MouseMoveEvent, cx: &mut gpui::Context<Self>) {
        // Take the gesture out of the field while it is being judged, so
        // the sync and scroll calls below can borrow the view; every path
        // puts it back unless the gesture ended.
        let Some(mut pan) = self.preview_pan.take() else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            // The button came up while the pointer was outside the pane's
            // listeners; wherever it happened, the gesture is over.
            return;
        }
        let delta = event.position - pan.anchor_position;
        if !pan.lifted {
            if delta.magnitude() <= PAN_LIFT_THRESHOLD_PX {
                self.preview_pan = Some(pan);
                return;
            }
            pan.lifted = true;
        }
        self.note_preview_user_scroll(cx);
        self.preview_scroll.set_offset(pan.anchor_offset + delta);
        self.preview_pan = Some(pan);
        cx.notify();
    }

    /// Close the pan on a release inside the pane. A lifted gesture was a
    /// pan and ends there. A release that never lifted is a click, which
    /// jumps to the source under the pointer through the page bounds the
    /// paint pass records -- the same jump the pages used to handle on
    /// press themselves.
    fn end_preview_pan(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(pan) = self.preview_pan.take() else {
            return;
        };
        if pan.lifted {
            return;
        }
        let hit = self
            .page_bounds
            .lock()
            .unwrap()
            .iter()
            .enumerate()
            .find_map(|(index, slot)| {
                let bounds = (*slot)?;
                bounds.contains(&position).then_some((index, bounds))
            });
        let Some((index, bounds)) = hit else {
            return;
        };
        handle_page_click(self, index, Some(bounds), position, window, cx);
    }

    /// Drop the pan gesture without judging it: the release landed outside
    /// the pane's bounds, or a recompile made the anchored offset stale.
    fn cancel_preview_pan(&mut self) {
        self.preview_pan = None;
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
        self.entry_page_sizes()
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
        let byte = self.focus_doc().editor.read(cx).cursor();
        if !self.settings.scroll_sync {
            return;
        }
        // A forward follow is a programmatic scroll: whatever reverse
        // sequence was pending describes the viewport the user had scrolled
        // before this follow took over, so it must not fire afterwards.
        self.reverse_scroll_baseline_y = f64::NAN;
        // While the entry is pinned to another file, caret bytes and the
        // compiled output belong to different texts: the follow would map
        // offsets across documents, so it stays off.
        if !self.entry_on_active_tab() {
            return;
        }
        let Some(output) = self.entry_output() else {
            return;
        };
        // The jump data describes the source that was submitted; an older
        // output resolves byte offsets against a text that no longer exists.
        if !output_is_current(output.submission, self.latest_submission) {
            return;
        }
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
    ///
    /// The reverse follow acknowledges the caret byte into
    /// `synced_cursor_byte` before it scrolls the editor viewport, so a
    /// reverse-driven viewport move is not mistaken for a caret move here
    /// and cannot bounce the preview back to the caret's page.
    pub(crate) fn schedule_cursor_sync(&mut self, cx: &mut gpui::Context<Self>) {
        if !self.settings.scroll_sync {
            return;
        }
        // Same scope rule as the follow itself: a pinned entry on another
        // tab shares no byte space with the caret.
        if !self.entry_on_active_tab() {
            return;
        }
        let byte = self.focus_doc().editor.read(cx).cursor();
        // A notification that leaves the caret in place (a semantic-token
        // refresh re-applying highlights) lands here with the byte the
        // pending follow is already waiting for; re-arming would push the
        // user's follow another debounce into the future. The same predicate
        // skips a caret the last preview follow already acknowledged.
        if !should_schedule_cursor_follow(self.synced_cursor_byte, self.scheduled_cursor_byte, byte)
        {
            return;
        }
        self.scheduled_cursor_byte = Some(byte);
        let version = self.scroll_sync_version.bump();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CURSOR_SYNC_DEBOUNCE).await;
            this.update(cx, |this, cx| {
                if this.scroll_sync_version.is_current(version) {
                    this.sync_preview_to_cursor(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A wheel scroll over the preview schedules one reverse follow once the
    /// preview settles; a newer scroll supersedes the pending timer. The
    /// offset at event time is remembered and re-checked when the timer
    /// fires, so a burst that never moved the viewport (wheeling at a scroll
    /// edge, a horizontal swipe) never moves the editor. No-ops while scroll
    /// sync is off, mirroring the forward direction.
    pub(crate) fn note_preview_user_scroll(&mut self, cx: &mut gpui::Context<Self>) {
        if !self.settings.scroll_sync {
            return;
        }
        // The user took the viewport over: kill any pending forward follow
        // and treat the caret as already acknowledged. A later genuine caret
        // move changes the byte and resumes the forward direction.
        self.scroll_sync_version.bump();
        let cursor = self.focus_doc().editor.read(cx).cursor();
        acknowledge_cursor_after_user_scroll(
            &mut self.synced_cursor_byte,
            &mut self.scheduled_cursor_byte,
            cursor,
        );
        // The baseline is the first offset of this scroll gesture/sequence,
        // not the offset before the newest event. A burst that reaches a
        // scroll edge must still compare against where the gesture started:
        // rewriting the baseline at the edge would hide the earlier travel
        // and skip the reverse follow.
        self.reverse_scroll_baseline_y = begin_reverse_scroll(
            self.reverse_scroll_baseline_y,
            self.preview_scroll.offset().y.to_f64(),
        );
        let version = self.reverse_scroll_version.bump();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(PREVIEW_SETTLE_DEBOUNCE)
                .await;
            this.update(cx, |this, cx| {
                if this.reverse_scroll_version.is_current(version) {
                    this.sync_editor_to_preview(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reverse follow: scroll the editor viewport so the source that
    /// rendered at the preview viewport's center becomes visible, centered
    /// on its buffer line. The viewport moves only -- the cursor and the
    /// selection are never touched, unlike the click-to-source jump.
    ///
    /// Anti-ping-pong guard: the forward follow observes editor
    /// notifications and compares the live caret byte against
    /// `synced_cursor_byte`. This method acknowledges the caret byte BEFORE
    /// scrolling the editor, so the reverse-driven scroll reads as "already
    /// in sync" on both forward triggers (`schedule_cursor_sync` and the
    /// compile-landing follow) and no follow is scheduled back onto the page
    /// the user just scrolled away from. A genuine caret move changes the
    /// byte and resumes the forward follow. In the other direction, a
    /// programmatic preview move (`scroll_to_page`) emits no wheel event, so
    /// the forward follow cannot re-trigger this reverse path either.
    pub(crate) fn sync_editor_to_preview(&mut self, cx: &mut gpui::Context<Self>) {
        if !self.settings.scroll_sync {
            return;
        }
        // A NaN baseline means no reverse sequence is pending: the previous
        // timer already consumed it, a forward follow superseded it, or the
        // scroll was at a boundary and settled without moving. Consume the
        // sequence before the scope check so a pinned entry cannot leave a
        // stale baseline behind for a later gesture.
        let baseline = self.reverse_scroll_baseline_y;
        if baseline.is_nan() {
            return;
        }
        // This timer consumes the sequence, whether or not it scrolls.
        self.reverse_scroll_baseline_y = f64::NAN;
        // The pinned-entry scope rule of the forward follow applies here
        // too: without one text space there is no honest byte to scroll to.
        if !self.entry_on_active_tab() {
            return;
        }
        // The viewport must actually have moved since the gesture started
        // (see `note_preview_user_scroll`).
        if !reverse_scroll_moved(baseline, self.preview_scroll.offset().y.to_f64()) {
            return;
        }
        let Some(output) = self.entry_output() else {
            return;
        };
        // The jump data must describe the newest submitted source: an older
        // output would resolve to byte offsets of a text that no longer
        // exists.
        if !output_is_current(output.submission, self.latest_submission) {
            return;
        }
        let viewport = self.preview_scroll.bounds().size.height.to_f64();
        if !viewport.is_finite() || viewport <= 0.0 {
            return;
        }
        let heights = self.preview_display_heights();
        // gpui scroll offsets run negative going down; the content-space y
        // of the viewport's center is the flipped offset plus half the
        // viewport height.
        let center_y = -self.preview_scroll.offset().y.to_f64() + viewport / 2.0;
        let (page, fraction) = page_at_content_y(&heights, center_y);
        let Some(byte) = reverse_jump_target(&output, page, fraction) else {
            return;
        };
        // Acknowledge the caret before the editor scroll notifies its
        // observers (see the guard above).
        let cursor = self.focus_doc().editor.read(cx).cursor();
        self.synced_cursor_byte = Some(cursor);
        self.scroll_editor_to_byte(byte, cx);
    }

    /// Scroll the editor viewport so the buffer line holding `byte` sits at
    /// the viewport's center, without touching the cursor or selection. The
    /// byte-to-line step goes through the tw-text coordinate tools; the
    /// line-to-row step asks the editor's display map so soft wraps and
    /// folds are respected.
    fn scroll_editor_to_byte(&mut self, byte: usize, cx: &mut gpui::Context<Self>) {
        let text = self.editor_text(cx);
        let Some(line) = tw_text::byte_to_line_col(&text, byte).map(|pos| pos.line as usize) else {
            return;
        };
        self.focus_doc().editor.update(cx, |editor, cx| {
            let Some(line_height) = editor.line_height() else {
                return;
            };
            let viewport = editor.input_bounds().size.height.to_f64();
            if !viewport.is_finite() || viewport <= 0.0 {
                return;
            }
            let row = editor.display_map().buffer_line_to_display_row(line);
            let row_center = row as f64 * f64::from(line_height) + f64::from(line_height) / 2.0;
            // Center the line. The floor keeps the content top reachable;
            // the offset is clamped into the valid range on the next layout.
            let target = -(row_center - viewport / 2.0).max(0.0);
            // Setting the same offset would still wake the editor for a
            // relayout, so skip a no-op scroll.
            if (editor.scroll_y_f64() - target).abs() < 0.5 {
                return;
            }
            editor.set_scroll_y_f64(target, cx);
        });
    }
}

/// How long the caret must stay still before the preview follows it onto
/// its page. Longer than the compile debounce (`workspace::COMPILE_DEBOUNCE`)
/// so the follow usually sees the output of the keystroke that moved it.
const CURSOR_SYNC_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(200);

/// How long the preview must sit still after a wheel scroll before the
/// editor follows it. Matches the cursor-side debounce so both directions
/// react on the same human timescale.
const PREVIEW_SETTLE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(200);

/// Whether compiled output still describes the newest submitted source.
///
/// Both follow directions resolve byte offsets against the output's jump
/// data, so an output from an older submission must not position either
/// viewport: its offsets name a text that no longer exists.
fn output_is_current(output_submission: u64, latest_submission: u64) -> bool {
    output_submission == latest_submission
}

/// Arm the forward-follow debounce only when the caret is neither the byte
/// the last preview follow acknowledged nor the byte a pending timer already
/// waits for. Re-arming for either would either bounce the preview to a page
/// the user scrolled away from or extend the wait after a real caret move.
fn should_schedule_cursor_follow(
    synced_cursor_byte: Option<usize>,
    scheduled_cursor_byte: Option<usize>,
    cursor_byte: usize,
) -> bool {
    synced_cursor_byte != Some(cursor_byte) && scheduled_cursor_byte != Some(cursor_byte)
}

/// After a user scroll the caret counts as acknowledged: the pending forward
/// follow is cancelled (`scheduled_cursor_byte` cleared, its generation
/// bumped by the caller) and the preview stays where the user put it until a
/// later caret move changes the byte.
fn acknowledge_cursor_after_user_scroll(
    synced_cursor_byte: &mut Option<usize>,
    scheduled_cursor_byte: &mut Option<usize>,
    cursor_byte: usize,
) {
    *synced_cursor_byte = Some(cursor_byte);
    *scheduled_cursor_byte = None;
}

/// The baseline of a reverse-scroll sequence is its first viewport offset.
/// `NaN` marks “no sequence pending”; later events in the same sequence keep
/// the recorded start even when the offset is clamped at a scroll edge.
fn begin_reverse_scroll(baseline_y: f64, current_y: f64) -> f64 {
    if baseline_y.is_nan() {
        current_y
    } else {
        baseline_y
    }
}

/// Whether the viewport travelled away from the start of its gesture.
fn reverse_scroll_moved(baseline_y: f64, current_y: f64) -> bool {
    !baseline_y.is_nan() && current_y != baseline_y
}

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

/// Content-space page lookup for the reverse follow: which page holds the
/// content-space point `center_y`, and how far down that page the point
/// sits, as a fraction of the page's display height. The inverse of the
/// layout that [`preview_page_tops`] describes.
///
/// `page_heights` are the on-screen display heights in logical pixels, as
/// laid out by `render_pages`. A point inside the inter-page gap resolves
/// to the nearest page edge, ties going to the later page; a point above
/// the first page or below the last one clamps to that edge page at
/// fraction 0 or 1. Empty input yields page 0 at fraction 0; an infinitely
/// negative or unparseable point reads as the very top, an infinitely
/// positive one as the last page's bottom edge.
pub fn page_at_content_y(page_heights: &[f64], center_y: f64) -> (usize, f64) {
    let tops = preview_page_tops(page_heights);
    if tops.is_empty() {
        return (0, 0.0);
    }
    if !center_y.is_finite() {
        return if center_y > 0.0 {
            (tops.len() - 1, 1.0)
        } else {
            (0, 0.0)
        };
    }
    let mut best = (0usize, 0.0f64);
    let mut best_distance = f64::INFINITY;
    for (i, &height) in page_heights.iter().enumerate() {
        let top = tops[i];
        let height = if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        };
        let bottom = top + height;
        let (distance, fraction) = if center_y < top {
            (top - center_y, 0.0)
        } else if center_y > bottom {
            (center_y - bottom, 1.0)
        } else if height > 0.0 {
            (0.0, (center_y - top) / height)
        } else {
            (0.0, 0.0)
        };
        if distance <= best_distance {
            best_distance = distance;
            best = (i, fraction);
        }
    }
    best
}

/// Resolve the source byte that produced the point `fraction` down `page`
/// of the compiled output, reusing the click-to-source jump data. The
/// vertical fraction is what matters (it comes from the viewport center);
/// the horizontal probe walks a few positions across the page because short
/// lines end before the page center, and a point past the line end resolves
/// to nothing. Returns `None` when nothing source-backed sits at the point.
fn reverse_jump_target(
    output: &tw_typst_engine::CompileOutput,
    page: usize,
    fraction: f64,
) -> Option<usize> {
    let image = output.pages.get(page)?;
    if image.width_px == 0 || image.height_px == 0 {
        return None;
    }
    // The display scale cancels: a fraction of the display height is the
    // same fraction of the bitmap height.
    let fraction = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        return None;
    };
    let y_px = fraction * f64::from(image.height_px);
    for x_fraction in [0.5, 0.3, 0.7, 0.15, 0.85] {
        let x_px = x_fraction * f64::from(image.width_px);
        if let Some(range) = output.jump_from_click(page, x_px, y_px) {
            return Some(range.start);
        }
    }
    None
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
    let Some(output) = this.entry_output() else {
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
        // The byte belongs to the preview entry's source; with a pin on a
        // background tab, that tab comes forward first.
        this.jump_to_entry_byte(start, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The follow logic assumes the caret debounce outlasts the compile
    /// debounce, so a keystroke's compile usually lands before the follow
    /// timer fires. The ordering was previously only stated in a comment;
    /// this pins it so a constant change cannot silently break it.
    #[test]
    fn debounce_ordering_holds() {
        assert!(
            CURSOR_SYNC_DEBOUNCE > crate::workspace::COMPILE_DEBOUNCE,
            "CURSOR_SYNC_DEBOUNCE ({CURSOR_SYNC_DEBOUNCE:?}) must exceed \
             workspace::COMPILE_DEBOUNCE ({:?})",
            crate::workspace::COMPILE_DEBOUNCE
        );
    }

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

    #[test]
    fn reverse_lookup_finds_the_page_under_the_content_point() {
        let heights = three_page_heights();
        // Same three-page layout as three_page_tops: tops 24 / 886 / 1748,
        // page extent 842 plus a 20 gap. The fraction runs over the page
        // extent, not over the top-to-top stride.
        let (page, fraction) = page_at_content_y(&heights, 886.0 + 421.0);
        assert_eq!(page, 1);
        assert!((fraction - 0.5).abs() < 1e-9);
        // The page's top edge belongs to that page at fraction zero.
        assert_eq!(page_at_content_y(&heights, 1748.0), (2, 0.0));
        // So does its bottom edge, at fraction one.
        assert_eq!(page_at_content_y(&heights, 1748.0 + 842.0), (2, 1.0));
    }

    #[test]
    fn reverse_lookup_resolves_gaps_and_out_of_range_points() {
        let heights = three_page_heights();
        // Page 1 bottom is 866 and page 2 top is 886; a point in the gap
        // resolves to the nearer edge, ties going to the later page.
        assert_eq!(page_at_content_y(&heights, 870.0), (0, 1.0));
        assert_eq!(page_at_content_y(&heights, 882.0), (1, 0.0));
        assert_eq!(page_at_content_y(&heights, 876.0), (1, 0.0));
        // Above the first page clamps to its top.
        assert_eq!(page_at_content_y(&heights, -50.0), (0, 0.0));
        // Below the last page clamps to its bottom.
        assert_eq!(page_at_content_y(&heights, 100_000.0), (2, 1.0));
        // Empty input stays safe.
        assert_eq!(page_at_content_y(&[], 50.0), (0, 0.0));
        // A point below a zero-height page reads as its bottom edge; the
        // fraction is moot there since the caller maps any fraction of a
        // zero-extent page to its top pixel.
        assert_eq!(page_at_content_y(&[0.0], 50.0), (0, 1.0));
        // Non-finite points read as the very top, or the last page's
        // bottom edge when they sit infinitely far down.
        assert_eq!(page_at_content_y(&heights, f64::NAN), (0, 0.0));
        assert_eq!(page_at_content_y(&heights, f64::INFINITY), (2, 1.0));
        assert_eq!(page_at_content_y(&heights, f64::NEG_INFINITY), (0, 0.0));
    }

    /// Three pages of display height 842, matching `three_page_tops`.
    fn three_page_heights() -> Vec<f64> {
        vec![842.0, 842.0, 842.0]
    }

    /// Compile a real three-page document through the engine and check that
    /// the reverse jump resolves the page fraction back to the source line
    /// that rendered there, decoded through the tw-text coordinate tools.
    #[test]
    fn reverse_jump_resolves_the_source_line_at_a_page_fraction() {
        let mut text = String::from("#set page(width: 200pt, height: 120pt, margin: 8pt)\n");
        for i in 1..=3 {
            if i > 1 {
                text.push_str("#pagebreak()\n\n");
            }
            text.push_str(&format!("第 {i} 页的正文行\n\n"));
        }
        let engine = tw_typst_engine::Engine::new(Default::default()).expect("engine init");
        engine.submit(text.clone());
        let output = engine
            .compile_blocking(std::time::Duration::from_secs(60))
            .expect("compile succeeds");
        assert_eq!(output.pages.len(), 3);

        fn line_of(text: &str, byte: usize) -> usize {
            tw_text::byte_to_line_col(text, byte)
                .unwrap_or_else(|| panic!("byte {byte} must decode to a line"))
                .line as usize
        }

        // Near the top of page 2 (zero-based 1) sits that page's body line.
        let byte = reverse_jump_target(&output, 1, 0.1).expect("jump at the top of page 2");
        let expected = text.find("第 2 页的正文行").expect("marker line");
        assert_eq!(line_of(&text, byte), line_of(&text, expected));

        // The same conversion at a different fraction finds the other page.
        let byte = reverse_jump_target(&output, 2, 0.1).expect("jump at the top of page 3");
        let expected = text.find("第 3 页的正文行").expect("marker line");
        assert_eq!(line_of(&text, byte), line_of(&text, expected));

        // Nothing source-backed sits past the last text of the last page:
        // the very bottom edge resolves to nothing and the caller skips.
        assert!(
            reverse_jump_target(&output, 0, 0.999).is_none(),
            "the page bottom margin has no source-backed content"
        );

        // Out-of-range pages and degenerate fractions stay safe.
        assert_eq!(reverse_jump_target(&output, 99, 0.5), None);
        assert_eq!(reverse_jump_target(&output, 0, f64::NAN), None);
        assert_eq!(reverse_jump_target(&output, 0, f64::INFINITY), None);
    }

    /// Both follow directions may only consume output whose submission is
    /// still the newest one. An older output's byte offsets belong to a
    /// source that has since changed.
    #[test]
    fn follow_requires_the_newest_compiled_submission() {
        assert!(output_is_current(7, 7));
        assert!(!output_is_current(6, 7));
        assert!(!output_is_current(7, 8));
    }

    /// A user scroll cancels the pending forward timer by bumping its
    /// generation, and acknowledges the live caret so neither the debounce
    /// nor a compile landing yanks the preview back to the caret's page until
    /// the caret actually moves.
    #[test]
    fn user_scroll_cancels_pending_forward_follow_until_the_caret_moves() {
        use crate::workspace::Generation;

        let mut forward_generation = Generation::default();
        let captured = forward_generation.bump();
        let mut synced = None;
        let mut scheduled = Some(42);
        assert!(!should_schedule_cursor_follow(synced, scheduled, 42));

        // `note_preview_user_scroll`: invalidate the captured timer version,
        // clear the scheduled byte and acknowledge the caret.
        forward_generation.bump();
        acknowledge_cursor_after_user_scroll(&mut synced, &mut scheduled, 42);
        assert!(
            !forward_generation.is_current(captured),
            "the timer armed before the scroll must not fire"
        );
        assert_eq!(synced, Some(42));
        assert_eq!(scheduled, None);
        assert!(
            !should_schedule_cursor_follow(synced, scheduled, 42),
            "an unchanged caret stays acknowledged after the user scroll"
        );

        // A compile landing uses the same acknowledged byte; it must not
        // schedule the forward follow either.
        assert_eq!(synced, Some(42));

        // A genuine caret move changes the byte and schedules again.
        assert!(should_schedule_cursor_follow(synced, scheduled, 43));
        let next = forward_generation.bump();
        assert!(forward_generation.is_current(next));
        assert!(!forward_generation.is_current(captured));
    }

    /// The reverse baseline follows the whole gesture: successive events
    /// keep the first offset, including events clamped at a scroll edge, and
    /// a new gesture starts only after the previous timer consumed the
    /// sequence (the marker resets to `NaN`).
    #[test]
    fn reverse_scroll_baseline_keeps_the_gesture_start() {
        let mut baseline = f64::NAN;
        // Gesture starts at the top, moves down, then hits the bottom edge
        // (an event that does not change the offset).
        baseline = begin_reverse_scroll(baseline, 0.0);
        baseline = begin_reverse_scroll(baseline, -300.0);
        baseline = begin_reverse_scroll(baseline, -700.0);
        assert_eq!(baseline, 0.0, "the baseline stays at the gesture start");
        assert!(
            reverse_scroll_moved(baseline, -700.0),
            "travel before the edge is not forgotten"
        );

        // The timer consumes the sequence and measures against the start.
        assert!(reverse_scroll_moved(baseline, -700.0));
        baseline = f64::NAN;
        assert!(!reverse_scroll_moved(baseline, -700.0));

        // A new gesture re-arms at its own first offset.
        baseline = begin_reverse_scroll(baseline, -700.0);
        assert_eq!(baseline, -700.0);
        // A boundary-only wheel burst never moved and is skipped.
        assert!(!reverse_scroll_moved(baseline, -700.0));
    }
}
