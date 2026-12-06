//! Selections and multi-cursor sets. A single cursor is a set of one.

use std::ops::Range;

/// `anchor` stays put while extending; `head` is where the caret is drawn.
/// Offsets are char indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// Desired column for vertical movement, kept across short lines.
    pub goal_column: Option<usize>,
}

impl Selection {
    pub fn cursor(pos: usize) -> Self {
        Self { anchor: pos, head: pos, goal_column: None }
    }
    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head, goal_column: None }
    }
    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }
    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }
    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }
    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }
}

/// A non-empty, sorted, non-overlapping set of selections with one primary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionSet {
    selections: Vec<Selection>,
    primary: usize,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::single(Selection::cursor(0))
    }
}

impl SelectionSet {
    pub fn single(sel: Selection) -> Self {
        Self { selections: vec![sel], primary: 0 }
    }

    /// Builds a normalized set; `primary` indexes into `selections` as given.
    ///
    /// # Panics
    /// If `selections` is empty.
    pub fn new(selections: Vec<Selection>, primary: usize) -> Self {
        assert!(!selections.is_empty(), "a selection set can't be empty");
        let primary_sel = selections[primary.min(selections.len() - 1)];
        let mut set = Self { selections, primary: 0 };
        set.normalize(primary_sel);
        set
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Selection> {
        self.selections.iter()
    }
    pub fn as_slice(&self) -> &[Selection] {
        &self.selections
    }
    pub fn len(&self) -> usize {
        self.selections.len()
    }
    pub fn is_empty(&self) -> bool {
        false
    }
    pub fn primary(&self) -> Selection {
        self.selections[self.primary]
    }
    pub fn primary_index(&self) -> usize {
        self.primary
    }

    /// Maps every selection with `f`, then re-normalizes.
    pub fn transform(&self, mut f: impl FnMut(Selection) -> Selection) -> Self {
        let primary_sel = f(self.primary());
        let selections = self.selections.iter().map(|s| f(*s)).collect();
        let mut set = Self { selections, primary: 0 };
        set.normalize(primary_sel);
        set
    }

    /// Adds a selection and makes it primary.
    pub fn push(&self, sel: Selection) -> Self {
        let mut selections = self.selections.clone();
        selections.push(sel);
        let mut set = Self { selections, primary: 0 };
        set.normalize(sel);
        set
    }

    /// Keeps only the primary selection.
    pub fn into_primary(self) -> Self {
        Self::single(self.primary())
    }

    fn normalize(&mut self, primary_sel: Selection) {
        self.selections.sort_by_key(|s| (s.start(), s.end()));
        let mut merged: Vec<Selection> = Vec::with_capacity(self.selections.len());
        let mut primary = 0;
        for sel in self.selections.drain(..) {
            let is_primary = sel == primary_sel;
            if let Some(last) = merged.last_mut() {
                // Overlapping ranges, duplicate cursors, and a cursor sitting at the
                // start of a range all collapse into one selection. Ranges that merely
                // touch (`0..2`, `2..4`) stay separate.
                let overlaps = sel.start() < last.end() || sel.start() == last.start();
                if overlaps {
                    let start = last.start().min(sel.start());
                    let end = last.end().max(sel.end());
                    let reversed = last.is_reversed();
                    *last = if reversed { Selection::new(end, start) } else { Selection::new(start, end) };
                    if is_primary {
                        primary = merged.len() - 1;
                    }
                    continue;
                }
            }
            if is_primary {
                primary = merged.len();
            }
            merged.push(sel);
        }
        self.selections = merged;
        self.primary = primary;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_overlapping_and_duplicate_cursors() {
        let set = SelectionSet::new(
            vec![Selection::cursor(5), Selection::new(0, 3), Selection::new(2, 4), Selection::cursor(5)],
            0,
        );
        assert_eq!(set.as_slice(), &[Selection::new(0, 4), Selection::cursor(5)]);
        assert_eq!(set.primary(), Selection::cursor(5));
    }

    #[test]
    fn adjacent_ranges_stay_separate() {
        let set = SelectionSet::new(vec![Selection::new(0, 2), Selection::new(2, 4)], 1);
        assert_eq!(set.len(), 2);
        assert_eq!(set.primary(), Selection::new(2, 4));
    }

    #[test]
    fn push_makes_new_primary() {
        let set = SelectionSet::single(Selection::cursor(10)).push(Selection::cursor(3));
        assert_eq!(set.as_slice(), &[Selection::cursor(3), Selection::cursor(10)]);
        assert_eq!(set.primary_index(), 0);
    }
}
