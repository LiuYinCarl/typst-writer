//! Moving documents between the two editor groups: the single migration
//! entry the drag gesture lands in, plus the gesture payload and in-flight
//! state shared with the tab strips.
//!
//! The gesture rides the framework's drag system: a press on a tab that
//! moves past the framework's drag threshold lifts the tab (the click
//! handler stays untouched for a press-release without movement), the
//! pointer carries the payload and a ghost with the tab's label, and the
//! group panes track the hovered group while the drag moves. The release
//! is caught on the pane itself in the capture phase, so editor-internal
//! mouse handling cannot swallow the drop.

use super::*;

/// Payload carried by a tab drag from its originating tab to the group
/// pane the release lands in. `doc_id` names the document (stable across
/// list mutations), `from` records the strip the gesture started in.
pub(crate) struct TabDragPayload {
    pub(crate) doc_id: u64,
    pub(crate) from: PaneFocus,
}

/// Live state of one in-flight tab drag: the document under the pointer,
/// the strip it was lifted from, and the group currently hovered (drives
/// the target group's edge highlight). Cleared on release, whatever the
/// outcome.
pub(crate) struct TabDragMove {
    pub(crate) doc_id: u64,
    pub(crate) from: PaneFocus,
    pub(crate) hovered: Option<PaneFocus>,
}

/// The small pill the pointer carries while a tab is dragged: the tab's
/// label on the secondary background.
pub(crate) struct DraggedTabGhost {
    label: SharedString,
}

impl Render for DraggedTabGhost {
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
            .child(self.label.clone())
    }
}

/// Make a tab liftable: past the framework's drag threshold the pointer
/// carries the document's payload and a ghost with the tab's label, and
/// the workspace remembers the drag has started. A plain click (press and
/// release without movement) still routes to the tab's own click handler.
pub(crate) fn draggable_tab(
    tab: Tab,
    doc_id: u64,
    label: SharedString,
    from: PaneFocus,
    cx: &Context<WorkspaceView>,
) -> Tab {
    let workspace = cx.entity().downgrade();
    tab.on_drag(TabDragPayload { doc_id, from }, move |payload, _, _, cx| {
        if let Some(workspace) = workspace.upgrade() {
            workspace.update(cx, |this, cx| {
                this.begin_tab_drag(payload.doc_id, payload.from, cx)
            });
        }
        cx.new(|_| DraggedTabGhost {
            label: label.clone(),
        })
    })
}

/// Make a group pane a drop target for tab drags: while the pointer moves
/// over the window with a tab lifted, the pane claims and releases its own
/// hover claim, and a release caught here hands the document to this
/// group. The release is caught in the capture phase on purpose, so the
/// editor's own mouse handling can never swallow the drop.
pub(crate) fn drop_target_pane(
    pane: Stateful<Div>,
    group: PaneFocus,
    cx: &Context<WorkspaceView>,
) -> Stateful<Div> {
    pane.on_drag_move::<TabDragPayload>(cx.listener(
        move |this, event: &DragMoveEvent<TabDragPayload>, _, cx| {
            let inside = event.bounds.contains(&event.event.position);
            this.tab_drag_hover(group, inside, cx);
        },
    ))
    .capture_any_mouse_up(cx.listener(move |this, _, window, cx| {
        if !cx.has_active_drag() {
            // A stale gesture state from a release no pane ever saw:
            // drop it here, never mistake the next click for the drop.
            this.cancel_tab_drag(cx);
            return;
        }
        this.drop_tab_drag(group, window, cx);
    }))
}

/// The edge highlight drawn over a group pane while it would receive the
/// dragged tab: an accent border laid over the pane's edge as an overlay,
/// so the pane's own layout never shifts with the highlight.
pub(crate) fn tab_drag_highlight(color: Hsla, selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_string())
        .absolute()
        .inset_0()
        .border_2()
        .border_color(color)
}

impl WorkspaceView {
    /// Begin a tab drag: remember which document left which strip. The
    /// hover set starts empty until the pointer moves over a group. The
    /// lift callback runs exactly once per gesture, so a stale state from
    /// a release the panes never saw cannot survive a fresh drag either.
    pub(crate) fn begin_tab_drag(&mut self, doc_id: u64, from: PaneFocus, cx: &mut Context<Self>) {
        self.tab_drag = Some(TabDragMove {
            doc_id,
            from,
            hovered: None,
        });
        cx.notify();
    }

    /// Track the hovered group while the drag moves. The two group panes
    /// both observe every drag move: each claims the hover when the
    /// pointer is inside its bounds and only ever releases its own claim,
    /// so both orders of the two handlers agree on the answer, and a move
    /// over the window's remaining surface (preview, tree, title bar)
    /// clears the highlight entirely.
    pub(crate) fn tab_drag_hover(
        &mut self,
        group: PaneFocus,
        inside: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.tab_drag.as_mut() else {
            return;
        };
        let hovered = drag.hovered;
        let next = if inside {
            Some(group)
        } else if hovered == Some(group) {
            None
        } else {
            hovered
        };
        if next != hovered {
            drag.hovered = next;
            cx.notify();
        }
    }

    /// Release of a tab drag over `group`'s area: hand the document over.
    /// A release over the group the document already lives in ends in the
    /// migration's cancellation path; nothing moves.
    pub(crate) fn drop_tab_drag(
        &mut self,
        group: PaneFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.tab_drag.take() else {
            return;
        };
        cx.notify();
        self.move_document_between_groups(drag.doc_id, group, window, cx);
    }

    /// End a tab drag without moving anything.
    pub(crate) fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        if self.tab_drag.take().is_some() {
            cx.notify();
        }
    }

    /// The drag that is in flight, if any, as `(doc_id, from_secondary,
    /// hovered_secondary)` for UI verification.
    #[doc(hidden)]
    pub fn tab_drag_for_testing(&self) -> Option<(u64, bool, Option<bool>)> {
        self.tab_drag.as_ref().map(|drag| {
            (
                drag.doc_id,
                drag.from == PaneFocus::Secondary,
                drag.hovered.map(|hovered| hovered == PaneFocus::Secondary),
            )
        })
    }

    /// Whether `doc_id` is the tab lifted from the `from_secondary` strip;
    /// that strip renders it dimmed while the drag is in flight.
    pub(crate) fn is_tab_drag_source(&self, doc_id: u64, from: PaneFocus) -> bool {
        self.tab_drag
            .as_ref()
            .is_some_and(|drag| drag.doc_id == doc_id && drag.from == from)
    }

    /// Whether the `target_secondary` group would receive the document if
    /// the drag released right now: the group is hovered and the document
    /// lives in the other group. Drives the target group's edge highlight.
    pub(crate) fn tab_drag_receptive(&self, target: PaneFocus) -> bool {
        let Some(drag) = self.tab_drag.as_ref() else {
            return false;
        };
        drag.hovered == Some(target)
            && self
                .document_index(drag.doc_id)
                .is_some_and(|ix| self.document_group(ix) != target)
    }

    /// [`Self::is_tab_drag_source`] for UI verification.
    #[doc(hidden)]
    pub fn tab_drag_source_for_testing(&self, doc_id: u64, from_secondary: bool) -> bool {
        let from = if from_secondary {
            PaneFocus::Secondary
        } else {
            PaneFocus::Primary
        };
        self.is_tab_drag_source(doc_id, from)
    }

    /// [`Self::tab_drag_receptive`] for UI verification.
    #[doc(hidden)]
    pub fn tab_drag_receptive_for_testing(&self, target_secondary: bool) -> bool {
        let target = if target_secondary {
            PaneFocus::Secondary
        } else {
            PaneFocus::Primary
        };
        self.tab_drag_receptive(target)
    }
}

impl WorkspaceView {
    /// Hand a document to the other editor group. `target` ends up showing
    /// the document; when the document is the source group's own, the
    /// source inherits the target's previous one -- the same pointer swap
    /// a tab click on the other group's document performs. Focus follows
    /// the target group, so the entry-following surfaces (the compile
    /// entry behind the preview, the status bar, squiggles) land on the
    /// migrated document unless a pin outranks them.
    ///
    /// A group can never show nothing: with a single open document the
    /// migration is refused with a notice instead of conjuring a fresh
    /// untitled tab out of a drag, which would be harder to predict than
    /// the visible refusal.
    ///
    /// The source group is derived from the group pointers, not from the
    /// strip the gesture started in: the document pool is shared and both
    /// strips list every document, so wherever the document currently
    /// lives is the only truth that matters.
    pub(crate) fn move_document_between_groups(
        &mut self,
        doc_id: u64,
        target: PaneFocus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.split_open {
            return;
        }
        let Some(ix) = self.document_index(doc_id) else {
            return;
        };
        let source = self.document_group(ix);
        if source == target {
            return;
        }
        if self.documents.len() < 2 {
            self.show_command_notice(
                "分屏两侧各需一个文档，最后一个标签无法迁移",
                NoticeKind::Error,
                cx,
            );
            return;
        }
        match target {
            PaneFocus::Primary => {
                // switch_to_tab performs the pointer swap when the document
                // is the secondary group's, hands the focus back to the
                // left group and runs the whole activation chain behind it.
                self.switch_to_tab(ix, window, cx);
            }
            PaneFocus::Secondary => {
                if self.secondary_active != Some(ix) {
                    if self.active == ix {
                        // The left group's document migrates: the two
                        // pointers swap and each group catches up through
                        // its own activation chain (view switches, cursor
                        // labels, the entry). The focus lands on the
                        // secondary group, the target.
                        let Some(previous) = self.secondary_active else {
                            return;
                        };
                        self.secondary_active = Some(ix);
                        self.active = previous;
                        self.document_generation = self.document_generation.wrapping_add(1);
                        self.activate_document(window, cx);
                    } else {
                        // A background tab migrates: only the right
                        // group's pointer moves.
                        self.secondary_active = Some(ix);
                    }
                }
                self.activate_secondary_document(window, cx);
            }
        }
    }

    /// The group whose pointer names the document at `ix`. A background
    /// tab (shown by neither group) answers the primary group: the left
    /// group's pointer is always set, so the drop only has to decide
    /// between "already home" and "the right group takes it".
    pub(crate) fn document_group(&self, ix: usize) -> PaneFocus {
        if self.secondary_active == Some(ix) {
            PaneFocus::Secondary
        } else {
            PaneFocus::Primary
        }
    }
}
