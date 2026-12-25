//! Browser-style cursor navigation: the per-document back/forward stacks
//! ([`CursorHistory`]) and the workspace commands and jump helpers that
//! drive them. Preview clicks, outline entries and the goto dialog all
//! land on these.

use super::*;

/// How many positions the cursor history keeps in each direction.
pub(crate) const CURSOR_HISTORY_LIMIT: usize = 50;

/// Browser-style cursor navigation history. `record` pushes the position a
/// jump departs from onto the back stack (consecutive duplicates collapse,
/// the stack caps at [`CURSOR_HISTORY_LIMIT`], and going somewhere new
/// clears the forward stack); `back` and `forward` trade entries between
/// the two stacks around the current position.
#[derive(Debug, Default)]
pub(crate) struct CursorHistory {
    pub(crate) back: Vec<lsp_types::Position>,
    pub(crate) forward: Vec<lsp_types::Position>,
}

/// Push onto a history stack, forgetting the oldest entry past the cap.
fn push_capped(stack: &mut Vec<lsp_types::Position>, pos: lsp_types::Position) {
    stack.push(pos);
    if stack.len() > CURSOR_HISTORY_LIMIT {
        stack.remove(0);
    }
}

impl CursorHistory {
    /// Remember `pos` as the place the next jump departs from.
    pub(crate) fn record(&mut self, pos: lsp_types::Position) {
        if self.back.last() == Some(&pos) {
            return;
        }
        push_capped(&mut self.back, pos);
        self.forward.clear();
    }

    /// The position to return to, keeping `current` one `forward` away.
    pub(crate) fn back(&mut self, current: lsp_types::Position) -> Option<lsp_types::Position> {
        let pos = self.back.pop()?;
        push_capped(&mut self.forward, current);
        Some(pos)
    }

    /// The position to return to, keeping `current` one `back` away.
    pub(crate) fn forward(&mut self, current: lsp_types::Position) -> Option<lsp_types::Position> {
        let pos = self.forward.pop()?;
        push_capped(&mut self.back, current);
        Some(pos)
    }
}

impl WorkspaceView {
    /// Jump the cursor to a byte offset, first recording where it departs
    /// from. Outline entries, diagnostics and preview clicks all come
    /// through here, so every jump leaves one back step behind. A byte
    /// outside the text is no jump at all: the cursor, the back stack and
    /// the forward stack all stay as they were.
    pub fn jump_to_byte(&mut self, byte: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor_text(cx);
        let Some(pos) = tw_text::byte_to_utf16_pos(&text, byte) else {
            return;
        };
        let current = self.focus_doc().editor.read(cx).cursor_position();
        self.focus_doc_mut().cursor_history.record(current);
        self.move_cursor_to(
            lsp_types::Position {
                line: pos.line,
                character: pos.character,
            },
            window,
            cx,
        );
    }

    /// Jump to a byte of the preview entry's source: the landing point of
    /// the click-to-source jump. While a pin points at a background tab,
    /// that tab comes forward first -- the byte belongs to its text space.
    /// A pinned file compiling from disk has no editor to receive the jump
    /// and does nothing.
    pub(crate) fn jump_to_entry_byte(
        &mut self,
        byte: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.pinned_doc_index() {
            Some(ix) if ix != self.active => self.switch_to_tab(ix, window, cx),
            Some(_) => {}
            // No pin: the entry is the active document. A pin without an
            // open tab: no editor to jump into.
            None if self.pinned_entry.is_some() => return,
            None => {}
        }
        self.jump_to_byte(byte, window, cx);
    }

    /// Move the cursor without touching the history stacks: the restore
    /// path of the back/forward commands.
    fn move_cursor_to(
        &mut self,
        pos: lsp_types::Position,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_doc().editor.update(cx, |ed, cx| {
            ed.set_cursor_position(pos, window, cx);
        });
        cx.notify();
    }

    /// The cursor-back command: return to the position the last jump left.
    pub(crate) fn handle_cursor_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let current = self.focus_doc().editor.read(cx).cursor_position();
        let Some(pos) = self.focus_doc_mut().cursor_history.back(current) else {
            return;
        };
        self.move_cursor_to(pos, window, cx);
    }

    /// The cursor-forward command: re-apply the most recent back step.
    pub(crate) fn handle_cursor_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        let current = self.focus_doc().editor.read(cx).cursor_position();
        let Some(pos) = self.focus_doc_mut().cursor_history.forward(current) else {
            return;
        };
        self.move_cursor_to(pos, window, cx);
    }
}
