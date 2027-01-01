//! Typst markup transforms as pure text functions: formatting, insertion
//! and outline extraction.
//!
//! The modules share one contract: a transform takes the buffer text plus a
//! byte range and returns the replacement text together with the byte range
//! the editor should select afterwards, expressed as an [`EditPlan`] the
//! workspace applies as one undoable step; the outline parser is a pure
//! function over the document text. Nothing here touches GPUI or the rope,
//! so the whole crate is unit-testable and can be wired into menus, key
//! bindings and dialogs.
//!
//! Shared conventions (each module documents its specifics):
//!
//! - A range is valid when `start <= end <= text.len()` and both ends sit on
//!   char boundaries. Invalid ranges return the input unchanged instead of
//!   panicking, so callers can forward raw editor state unfiltered.
//! - Transforms are deterministic text-to-text functions over raw source,
//!   best-effort at the places where full Typst parsing would be required.

pub mod format;
pub mod insert;
pub mod markdown_outline;
pub mod outline;

pub use format::EditPlan;
