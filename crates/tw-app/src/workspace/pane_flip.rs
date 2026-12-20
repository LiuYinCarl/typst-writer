//! Flipping the preview's side by dragging its footer: the migration
//! decision, the gesture payload and the in-flight state shared with the
//! two main-area slots.
//!
//! The gesture rides the same framework drag system as the tab drag (see
//! [`super::tab_drag`]): a press on the preview footer that moves past the
//! framework's drag threshold lifts the handle (a press-release without
//! movement keeps the footer's buttons working), the pointer carries the
//! payload and a small ghost, and the editor and preview slots track the
//! hovered slot while the drag moves. The release is caught in the capture
//! phase on the slots, so pane-internal mouse handling cannot swallow the
//! drop.
//!
//! The payload is a distinct type from the tab drag's on purpose: the
//! framework routes every drag move by payload type, so the two gestures
//! stay mutually exclusive even though both drag systems are live on the
//! same window -- neither can fire the other's move or release handlers.
//! The zoom gestures are scroll and pinch based and take no part in the
//! drag system at all, so a footer drag cannot trigger them either.
//!
//! The flip itself is a settings change, not a slot rearrangement:
//! [`WorkspaceView::drop_pane_flip`] writes `settings.preview_side` and the
//! split layout follows on the next render.

use super::*;

/// Payload carried by a drag of the preview footer. Its type is what
/// keeps this gesture separate from the tab drag.
pub(crate) struct PaneDragPayload;

/// One of the two main-area slots a pane flip drag can be over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneSlot {
    /// The editor groups row: the side opposite the preview.
    Editor,
    /// The preview pane itself: the side the preview already occupies.
    Preview,
}

/// Live state of one in-flight pane flip drag: the slot currently hovered
/// (drives the slot's half-area highlight). Cleared on release, whatever
/// the outcome.
pub(crate) struct PaneFlipDrag {
    pub(crate) hovered: Option<PaneSlot>,
}

/// The pill the pointer carries while the preview footer is dragged.
pub(crate) struct PaneFlipGhost;

impl Render for PaneFlipGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        h_flex()
            .px_2()
            .py(px(2.0))
            .rounded_sm()
            .bg(theme.secondary)
            .text_size(px(SMALL_TEXT))
            .text_color(theme.secondary_foreground)
            .whitespace_nowrap()
            .child("预览")
    }
}

/// The flip decision: the side a release over `hovered` lands the preview
/// on, given the side it currently occupies. Hovering the editor slot
/// means the pointer sits on the side opposite the preview, so the preview
/// flips there; hovering the preview slot (the same side) or no slot at
/// all -- a move over the tree, the title bar or outside the window --
/// changes nothing and the release cancels.
pub(crate) fn flip_decision(
    hovered: Option<PaneSlot>,
    current: PreviewSide,
) -> Option<PreviewSide> {
    match hovered {
        Some(PaneSlot::Editor) => Some(match current {
            PreviewSide::Left => PreviewSide::Right,
            PreviewSide::Right => PreviewSide::Left,
        }),
        Some(PaneSlot::Preview) | None => None,
    }
}

/// Fold one observed drag move into the hover claim. The two slots both
/// observe every move of the drag: each claims the hover when the pointer
/// is inside its bounds and only ever releases its own claim, so both
/// orders of the two handlers agree on the answer, and a move over the
/// window's remaining surface (tree, title bar, status bar) clears the
/// highlight entirely.
pub(crate) fn hover_fold(
    current: Option<PaneSlot>,
    slot: PaneSlot,
    inside: bool,
) -> Option<PaneSlot> {
    if inside {
        Some(slot)
    } else if current == Some(slot) {
        None
    } else {
        current
    }
}

/// Make the preview footer the drag handle: past the framework's drag
/// threshold the pointer carries the pane flip payload and a ghost, and
/// the workspace remembers the gesture has started. The handle is the
/// footer strip itself -- the zoom gestures live on the preview's scroll
/// area, not here, so the two never compete for one press.
pub(crate) fn draggable_preview_footer(footer: Div, cx: &Context<WorkspaceView>) -> Stateful<Div> {
    let workspace = cx.entity().downgrade();
    footer
        .id("preview-flip-handle")
        .on_drag(PaneDragPayload, move |_, _, _, cx| {
            if let Some(workspace) = workspace.upgrade() {
                workspace.update(cx, |this, cx| this.begin_pane_flip(cx));
            }
            cx.new(|_| PaneFlipGhost)
        })
}

/// Make a main-area slot a drop target for pane flip drags: while the
/// pointer moves over the window with the footer lifted, the slot claims
/// and releases its own hover claim, and a release caught here resolves
/// the gesture. The release is caught in the capture phase on purpose, so
/// the pane's own mouse handling can never swallow the drop. The wrapper
/// is layout-neutral: it fills the resizable slot and its child fills the
/// wrapper.
pub(crate) fn pane_flip_drop_target(
    pane: impl IntoElement,
    slot: PaneSlot,
    cx: &Context<WorkspaceView>,
) -> Div {
    div()
        .relative()
        .size_full()
        .child(pane)
        .on_drag_move::<PaneDragPayload>(cx.listener(
            move |this, event: &DragMoveEvent<PaneDragPayload>, _, cx| {
                let inside = event.bounds.contains(&event.event.position);
                this.pane_flip_hover(slot, inside, cx);
            },
        ))
        .capture_any_mouse_up(cx.listener(move |this, _, _, cx| {
            if !cx.has_active_drag() {
                // A stale gesture state from a release no slot ever saw:
                // drop it here, never mistake the next click for the drop.
                this.cancel_pane_flip(cx);
                return;
            }
            this.drop_pane_flip(cx);
        }))
}

/// The half-area highlight drawn over a slot while a pane flip drag
/// hovers it: a translucent accent fill plus an accent border laid over
/// the slot as an overlay, so the slot's own layout never shifts with the
/// highlight.
pub(crate) fn pane_flip_highlight(color: Hsla, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_string())
        .absolute()
        .inset_0()
        .border_2()
        .border_color(color)
        .bg(color.opacity(0.15))
}

impl WorkspaceView {
    /// Begin a pane flip drag: remember the gesture is in flight with no
    /// slot hovered yet. The lift callback runs exactly once per gesture,
    /// so a stale state from a release the slots never saw cannot survive
    /// a fresh drag either.
    pub(crate) fn begin_pane_flip(&mut self, cx: &mut Context<Self>) {
        self.pane_flip = Some(PaneFlipDrag { hovered: None });
        cx.notify();
    }

    /// Track the hovered slot while the drag moves (see [`hover_fold`]
    /// for the claim rules).
    pub(crate) fn pane_flip_hover(&mut self, slot: PaneSlot, inside: bool, cx: &mut Context<Self>) {
        let Some(drag) = self.pane_flip.as_mut() else {
            return;
        };
        let next = hover_fold(drag.hovered, slot, inside);
        if next != drag.hovered {
            drag.hovered = next;
            cx.notify();
        }
    }

    /// Release of a pane flip drag: resolve the flip decision against the
    /// current side, persist it, and let the split layout follow on the
    /// next render. A release over the preview slot or over no slot at
    /// all ends in the cancellation path; nothing moves.
    pub(crate) fn drop_pane_flip(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.pane_flip.take() else {
            return;
        };
        if let Some(target) = flip_decision(drag.hovered, self.settings.preview_side) {
            self.settings.preview_side = target;
            self.save_settings();
        }
        cx.notify();
    }

    /// End a pane flip drag without moving anything.
    pub(crate) fn cancel_pane_flip(&mut self, cx: &mut Context<Self>) {
        if self.pane_flip.take().is_some() {
            cx.notify();
        }
    }

    /// Whether `slot` is hovered by an in-flight pane flip drag; drives
    /// the slot's half-area highlight.
    pub(crate) fn pane_flip_hovering(&self, slot: PaneSlot) -> bool {
        self.pane_flip
            .as_ref()
            .is_some_and(|drag| drag.hovered == Some(slot))
    }

    /// The pane flip drag in flight, if any, as the hovered slot for UI
    /// verification (`true` = the preview slot).
    #[doc(hidden)]
    pub fn pane_flip_for_testing(&self) -> Option<Option<bool>> {
        self.pane_flip
            .as_ref()
            .map(|drag| drag.hovered.map(|slot| slot == PaneSlot::Preview))
    }

    /// [`Self::pane_flip_hovering`] for UI verification.
    #[doc(hidden)]
    pub fn pane_flip_hovering_for_testing(&self, preview_slot: bool) -> bool {
        let slot = if preview_slot {
            PaneSlot::Preview
        } else {
            PaneSlot::Editor
        };
        self.pane_flip_hovering(slot)
    }

    /// The side the preview occupies, exposed for UI verification.
    #[doc(hidden)]
    pub fn preview_side_for_testing(&self) -> PreviewSide {
        self.settings.preview_side
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flip_decision_targets_the_opposite_side_from_the_editor_slot_only() {
        // Hovering the editor slot lands the preview on that side: the
        // opposite of where it currently is.
        assert_eq!(
            flip_decision(Some(PaneSlot::Editor), PreviewSide::Right),
            Some(PreviewSide::Left)
        );
        assert_eq!(
            flip_decision(Some(PaneSlot::Editor), PreviewSide::Left),
            Some(PreviewSide::Right)
        );
        // Hovering the preview slot is the side the preview already
        // occupies: the release cancels.
        assert_eq!(
            flip_decision(Some(PaneSlot::Preview), PreviewSide::Right),
            None
        );
        assert_eq!(
            flip_decision(Some(PaneSlot::Preview), PreviewSide::Left),
            None
        );
        // A release over no slot at all cancels too.
        assert_eq!(flip_decision(None, PreviewSide::Right), None);
        assert_eq!(flip_decision(None, PreviewSide::Left), None);
    }

    #[test]
    fn hover_fold_claims_inside_and_releases_only_its_own_claim() {
        // A slot claims the hover whenever the pointer is inside it.
        assert_eq!(
            hover_fold(None, PaneSlot::Editor, true),
            Some(PaneSlot::Editor)
        );
        assert_eq!(
            hover_fold(None, PaneSlot::Preview, true),
            Some(PaneSlot::Preview)
        );
        // Outside, a slot only releases its own claim: the other slot's
        // claim survives untouched.
        assert_eq!(
            hover_fold(Some(PaneSlot::Editor), PaneSlot::Editor, false),
            None
        );
        assert_eq!(
            hover_fold(Some(PaneSlot::Preview), PaneSlot::Editor, false),
            Some(PaneSlot::Preview)
        );
        assert_eq!(
            hover_fold(Some(PaneSlot::Editor), PaneSlot::Preview, false),
            Some(PaneSlot::Editor)
        );
        assert_eq!(hover_fold(None, PaneSlot::Preview, false), None);
    }

    /// The claim hand-off between the two slots must not depend on the
    /// order their move handlers ran in one frame: applying the preview
    /// slot's claim and the editor slot's release in either order lands
    /// on the same answer.
    #[test]
    fn both_handler_orders_agree_on_the_hand_off() {
        let via_preview_first = hover_fold(
            hover_fold(Some(PaneSlot::Editor), PaneSlot::Preview, true),
            PaneSlot::Editor,
            false,
        );
        let via_editor_first = hover_fold(
            hover_fold(Some(PaneSlot::Editor), PaneSlot::Editor, false),
            PaneSlot::Preview,
            true,
        );
        assert_eq!(via_preview_first, Some(PaneSlot::Preview));
        assert_eq!(via_editor_first, Some(PaneSlot::Preview));
    }
}
