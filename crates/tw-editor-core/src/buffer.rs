//! The document buffer: editing, transactions and undo/redo.
//!
//! [`DocumentBuffer`] wraps [`tw_text::TextBuffer`] and layers a grouped
//! history model on top:
//!
//! - Every successful edit is recorded together with the text it replaced,
//!   so undo can restore exact previous content and hand the affected
//!   ranges back to the UI for selection restoration.
//! - Edits applied between [`DocumentBuffer::begin_transaction`] and
//!   [`DocumentBuffer::commit_transaction`] form a single undo group.
//!   Edits outside a transaction are each their own group.
//! - The undo stack keeps at most [`DocumentBuffer::max_history`] groups
//!   (default 100); the oldest group is dropped when the cap is exceeded.

use std::ops::Range;

use ropey::Rope;
use tw_text::TextBuffer;

/// Default undo-history depth (number of retained undo groups).
pub const DEFAULT_MAX_HISTORY: usize = 100;

/// Error type for buffer operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BufferError {
    /// The underlying text buffer rejected the edit (bad range or offset).
    #[error(transparent)]
    Text(#[from] tw_text::TextError),
}

/// A single text replacement: swap `range` for `new_text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// Byte range being replaced; both ends must be char boundaries.
    pub range: Range<usize>,
    /// Text inserted in place of the range.
    pub new_text: String,
}

/// One recorded edit: what was replaced, and what replaced it.
///
/// `range` is expressed in the buffer state immediately before this edit
/// was applied. Within an undo group, edits are recorded in application
/// order and undone in reverse order, which makes each recorded range valid
/// again at the moment it is undone.
#[derive(Debug, Clone)]
struct RecordedEdit {
    range: Range<usize>,
    old_text: String,
    new_text: String,
}

/// A document buffer with transaction grouping, undo/redo and dirty
/// tracking. Pure logic; the UI layer decides when to render.
pub struct DocumentBuffer {
    buffer: TextBuffer,
    undo_stack: Vec<Vec<RecordedEdit>>,
    redo_stack: Vec<Vec<RecordedEdit>>,
    open_group: Option<Vec<RecordedEdit>>,
    max_history: usize,
    dirty: bool,
}

impl DocumentBuffer {
    /// Creates an empty buffer with the default history depth (100).
    pub fn new() -> Self {
        Self::with_max_history(DEFAULT_MAX_HISTORY)
    }

    /// Creates an empty buffer keeping at most `max_history` undo groups.
    /// A depth of 0 disables history (edits still apply, nothing is undone).
    pub fn with_max_history(max_history: usize) -> Self {
        Self {
            buffer: TextBuffer::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            open_group: None,
            max_history,
            dirty: false,
        }
    }

    /// Creates a buffer initialized with `text`.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &str) -> Self {
        Self {
            buffer: TextBuffer::from_str(text),
            ..Self::with_max_history(DEFAULT_MAX_HISTORY)
        }
    }

    /// Applies an edit.
    ///
    /// Inside an open transaction the edit joins that group; outside one it
    /// becomes its own undo group (and invalidates the redo stack). The
    /// full history depth applies per group, not per edit.
    pub fn apply(&mut self, edit: Edit) -> Result<(), BufferError> {
        let old_text = self.buffer.delete(edit.range.clone())?;
        self.buffer.insert(edit.range.start, &edit.new_text)?;
        let recorded = RecordedEdit {
            range: edit.range,
            old_text,
            new_text: edit.new_text,
        };
        match &mut self.open_group {
            Some(group) => group.push(recorded),
            None => {
                let mut group = vec![recorded];
                self.seal_group(&mut group);
            }
        }
        self.dirty = true;
        Ok(())
    }

    /// Starts collecting subsequent edits into a single undo group.
    ///
    /// Already inside a transaction this is a no-op (transactions do not
    /// nest). An uncommitted transaction keeps collecting; commit it with
    /// [`commit_transaction`](DocumentBuffer::commit_transaction) to seal
    /// the group.
    pub fn begin_transaction(&mut self) {
        if self.open_group.is_none() {
            self.open_group = Some(Vec::new());
        }
    }

    /// Seals the open transaction as one undo group.
    ///
    /// A transaction without any applied edit seals nothing. Outside a
    /// transaction this is a no-op.
    pub fn commit_transaction(&mut self) {
        if let Some(mut group) = self.open_group.take() {
            self.seal_group(&mut group);
        }
    }

    /// Whether an explicit transaction is currently open.
    pub(crate) fn in_transaction(&self) -> bool {
        self.open_group.is_some()
    }

    /// Undoes the most recent undo group.
    ///
    /// If a transaction is currently open, it is committed first (its
    /// pending edits become a group), so undo always operates on sealed
    /// history only.
    ///
    /// Returns the inverse edits that were applied, in application order:
    /// each [`Edit`] describes a range in the restored text holding the
    /// original content, so the UI can restore selections. Returns `None`
    /// when there is nothing to undo.
    pub fn undo(&mut self) -> Option<Vec<Edit>> {
        if self.open_group.is_some() {
            self.commit_transaction();
        }
        let group = self.undo_stack.pop()?;
        let mut out = Vec::with_capacity(group.len());
        // Undo in reverse application order: after reverting the later
        // edits, the recorded range of an earlier edit refers to exactly
        // the coordinates of its own post-edit state, so the inverse range
        // (where its inserted text now sits) is always valid.
        for edit in group.iter().rev() {
            let inverse_range = edit.range.start..edit.range.start + edit.new_text.len();
            if self
                .buffer
                .replace(inverse_range.clone(), &edit.old_text)
                .is_err()
            {
                return None;
            }
            out.push(Edit {
                range: inverse_range,
                new_text: edit.old_text.clone(),
            });
        }
        out.reverse();
        self.redo_stack.push(group);
        self.dirty = true;
        Some(out)
    }

    /// Redoes the most recently undone group.
    ///
    /// Like [`undo`](DocumentBuffer::undo), an open transaction is
    /// committed first.
    ///
    /// Returns the edits that were re-applied, in application order, with
    /// ranges valid in the state each edit replaced. Returns `None` when
    /// there is nothing to redo.
    pub fn redo(&mut self) -> Option<Vec<Edit>> {
        if self.open_group.is_some() {
            self.commit_transaction();
        }
        let group = self.redo_stack.pop()?;
        let mut out = Vec::with_capacity(group.len());
        for edit in group.iter() {
            let edit = Edit {
                range: edit.range.clone(),
                new_text: edit.new_text.clone(),
            };
            if self.apply_edit_only(&edit).is_err() {
                return None;
            }
            out.push(edit);
        }
        self.undo_stack.push(group);
        self.dirty = true;
        Some(out)
    }

    /// Whether an undo step is available.
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Whether a redo step is available.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Whether the buffer changed since the last [`mark_saved`]
    /// (DocumentBuffer::mark_saved).
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Marks the current content as saved, clearing the dirty flag.
    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }

    /// Snapshot of the full text content.
    pub fn text(&self) -> String {
        self.buffer.to_string()
    }

    /// Read-only access to the underlying rope.
    pub fn rope(&self) -> &Rope {
        self.buffer.rope()
    }

    /// Length in bytes.
    pub fn len_bytes(&self) -> usize {
        self.buffer.len_bytes()
    }

    /// Length in `char`s (Unicode scalar values).
    pub fn len_chars(&self) -> usize {
        self.buffer.len_chars()
    }

    /// Number of lines (LSP convention: a trailing newline starts a final
    /// empty line).
    pub fn line_count(&self) -> usize {
        self.buffer.line_count()
    }

    /// The configured undo-history depth.
    pub fn max_history(&self) -> usize {
        self.max_history
    }

    /// Applies an edit to the text without touching history.
    fn apply_edit_only(&mut self, edit: &Edit) -> Result<(), BufferError> {
        self.buffer.delete(edit.range.clone())?;
        self.buffer.insert(edit.range.start, &edit.new_text)?;
        Ok(())
    }

    /// Pushes a finished group onto the undo stack, evicting the oldest
    /// group beyond `max_history`. An empty group applies nothing and is
    /// dropped without touching history; a non-empty new group always
    /// invalidates the redo stack.
    fn seal_group(&mut self, group: &mut Vec<RecordedEdit>) {
        if group.is_empty() {
            return;
        }
        self.redo_stack.clear();
        if self.max_history == 0 {
            group.clear();
            return;
        }
        while self.undo_stack.len() >= self.max_history {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(std::mem::take(group));
    }
}

impl Default for DocumentBuffer {
    fn default() -> Self {
        Self::new()
    }
}
