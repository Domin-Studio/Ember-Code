//! Ember Code's text model: rope buffer, multi-cursor selections, invertible
//! transactions, undo/redo and editing commands. No UI dependencies.
//!
//! All positions are **char offsets** (Unicode scalar values) into the buffer,
//! which is what `ropey` indexes natively. Conversions to UTF-16 (LSP) and
//! grapheme columns (rendering) happen at the boundaries.

pub mod buffer;
pub mod editor;
pub mod history;
pub mod search;
pub mod selection;
pub mod transaction;
pub mod wrap;

pub use buffer::{Buffer, ByteEdit, LineEnding};
pub use editor::{EditorState, Movement};
pub use search::{Search, SearchQuery};
pub use selection::{Selection, SelectionSet};
pub use transaction::{Assoc, Edit, Transaction};
pub use wrap::WrapMap;
