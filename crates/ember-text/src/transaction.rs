//! Atomic, invertible sets of edits.

use ropey::Rope;
use std::ops::Range;

/// Replace `range` (char offsets in the document *before* the transaction) with `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self { range: at..at, text: text.into() }
    }
    pub fn delete(range: Range<usize>) -> Self {
        Self { range, text: String::new() }
    }
    pub fn replace(range: Range<usize>, text: impl Into<String>) -> Self {
        Self { range, text: text.into() }
    }
    fn inserted_len(&self) -> usize {
        self.text.chars().count()
    }
}

/// Which side a position sticks to when text is inserted exactly at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assoc {
    Before,
    After,
}

#[derive(Debug, PartialEq, Eq)]
pub struct OverlappingEdits;

/// A sorted list of non-overlapping edits, all expressed in the coordinates of
/// the document they apply to. Applying is atomic; [`Transaction::apply`]
/// returns the exact inverse.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transaction {
    edits: Vec<Edit>,
}

impl Transaction {
    /// Builds a transaction; edits may be given in any order but must not overlap.
    /// Two pure insertions at the same offset are allowed and keep their given order.
    pub fn new(mut edits: Vec<Edit>) -> Result<Self, OverlappingEdits> {
        edits.retain(|e| !(e.range.is_empty() && e.text.is_empty()));
        edits.sort_by_key(|e| (e.range.start, e.range.end));
        for pair in edits.windows(2) {
            if pair[1].range.start < pair[0].range.end {
                return Err(OverlappingEdits);
            }
        }
        Ok(Self { edits })
    }

    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Applies the transaction to `rope` and returns its inverse.
    ///
    /// # Panics
    /// If an edit range is outside the document.
    pub fn apply(&self, rope: &mut Rope) -> Transaction {
        let mut inverse = Vec::with_capacity(self.edits.len());
        let mut delta: isize = 0;
        for edit in &self.edits {
            let removed: String = rope.slice(edit.range.clone()).to_string();
            let start = (edit.range.start as isize + delta) as usize;
            inverse.push(Edit::replace(start..start + edit.inserted_len(), removed));
            delta += edit.inserted_len() as isize - edit.range.len() as isize;
        }
        // Apply back-to-front so earlier offsets stay valid.
        for edit in self.edits.iter().rev() {
            rope.remove(edit.range.clone());
            rope.insert(edit.range.start, &edit.text);
        }
        Transaction { edits: inverse }
    }

    /// Maps a position in the old document to the new one.
    pub fn map_pos(&self, pos: usize, assoc: Assoc) -> usize {
        let mut delta: isize = 0;
        for edit in &self.edits {
            let (s, e) = (edit.range.start, edit.range.end);
            if pos < s || (pos == s && s == e && assoc == Assoc::Before) {
                break;
            }
            if pos < e || (pos == e && pos == s) {
                // Inside a replaced range (or at an insertion point with After).
                let base = (s as isize + delta) as usize;
                return match assoc {
                    Assoc::Before if pos == s => base,
                    _ => base + edit.inserted_len(),
                };
            }
            delta += edit.inserted_len() as isize - edit.range.len() as isize;
        }
        (pos as isize + delta) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_and_invert_roundtrip() {
        let mut rope = Rope::from_str("hello world");
        let tx = Transaction::new(vec![
            Edit::replace(0..5, "goodbye"),
            Edit::insert(11, "!"),
            Edit::delete(5..6),
        ])
        .unwrap();
        let inv = tx.apply(&mut rope);
        assert_eq!(rope.to_string(), "goodbyeworld!");
        inv.apply(&mut rope);
        assert_eq!(rope.to_string(), "hello world");
    }

    #[test]
    fn overlapping_edits_rejected() {
        assert_eq!(
            Transaction::new(vec![Edit::delete(0..3), Edit::delete(2..4)]),
            Err(OverlappingEdits)
        );
    }

    #[test]
    fn unicode_offsets_are_chars() {
        let mut rope = Rope::from_str("héllo 🔥");
        let tx = Transaction::new(vec![Edit::replace(6..7, "ember")]).unwrap();
        let inv = tx.apply(&mut rope);
        assert_eq!(rope.to_string(), "héllo ember");
        inv.apply(&mut rope);
        assert_eq!(rope.to_string(), "héllo 🔥");
    }

    #[test]
    fn map_pos_respects_assoc() {
        let tx = Transaction::new(vec![Edit::insert(2, "xx"), Edit::delete(5..7)]).unwrap();
        assert_eq!(tx.map_pos(1, Assoc::After), 1);
        assert_eq!(tx.map_pos(2, Assoc::Before), 2);
        assert_eq!(tx.map_pos(2, Assoc::After), 4);
        assert_eq!(tx.map_pos(4, Assoc::After), 6);
        assert_eq!(tx.map_pos(6, Assoc::After), 7); // inside deleted range -> its end
        assert_eq!(tx.map_pos(9, Assoc::After), 9);
    }
}
