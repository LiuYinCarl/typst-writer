//! Moving documents between the two editor groups: the single migration
//! entry the drag gesture lands in, plus the gesture payload and in-flight
//! state shared with the tab strips.

use super::*;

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
