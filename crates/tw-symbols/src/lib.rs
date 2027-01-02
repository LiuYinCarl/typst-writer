//! Symbol catalog for typst-writer: the data layer behind the math symbol /
//! Greek letter panel.
//!
//! The single source of truth is the official [`codex`] crate (0.3.0), the
//! same data the typst compiler's `sym` module is generated from, so names,
//! characters and variants always agree with the pinned compiler version.
//!
//! The catalog walks `codex::SYM` (including nested modules such as `gender`
//! and `control`), flattens every symbol variant into a [`SymbolEntry`] keyed
//! by its full dotted typst path (`alpha`, `alpha.alt`, `arrow.r.long`), and
//! keeps entries sorted by [`Category`] and then by path so that ordering is
//! stable. Emoji data (`codex::EMOJI`) is intentionally not included.
//!
//! Typical use:
//!
//! ```
//! use tw_symbols::{name_form, unicode_form, SymbolCatalog};
//!
//! let catalog = SymbolCatalog::build();
//! let alpha = catalog.get("alpha").unwrap();
//! assert_eq!(alpha.char, 'α');
//! assert_eq!(unicode_form(alpha), "α");   // preferred insert form
//! assert_eq!(name_form(alpha), "alpha");  // typst math name form
//!
//! let results = catalog.search("arw", 10); // subsequence match
//! assert!(results.iter().all(|entry| entry.path.contains("arrow")));
//! ```
//!
//! The intentional public surface is [`SymbolCatalog`] with its
//! [`SymbolEntry`]/[`SymbolVariant`] rows and the [`name_form`]/[`unicode_form`]
//! insert helpers, [`Category`] for the panel groups, and [`UsageStore`] with
//! the [`SymbolError`]/[`LoadError`] types needed to report save and load
//! failures. The catalog, category and usage modules themselves stay private;
//! live codex data is exposed only through these types.
//!
//! [`codex`]: https://docs.rs/codex/0.3.0/codex/

mod catalog;
mod category;
mod usage;

pub use catalog::{SymbolCatalog, SymbolEntry, SymbolVariant, name_form, unicode_form};
pub use category::Category;
pub use usage::{LoadError, SymbolError, UsageStore};
