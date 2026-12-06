//! Undo/redo with grouping of consecutive typing.

use crate::{buffer::Buffer, selection::SelectionSet, transaction::Transaction};

/// What kind of change was made; consecutive changes of the same kind
/// (except `Other`) are undone together until the group is broken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    Delete,
    Other,
}

#[derive(Clone, Debug)]
struct Revision {
    forward: Transaction,
    inverse: Transaction,
    before: SelectionSet,
    after: SelectionSet,
}

#[derive(Clone, Debug)]
pub struct History {
    undo: Vec<Vec<Revision>>,
    redo: Vec<Vec<Revision>>,
    open_group: Option<EditKind>,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), open_group: None, limit: 10_000 }
    }
}

impl History {
    pub fn record(
        &mut self,
        forward: Transaction,
        inverse: Transaction,
        before: SelectionSet,
        after: SelectionSet,
        kind: EditKind,
    ) {
        self.redo.clear();
        let rev = Revision { forward, inverse, before, after };
        match (self.open_group, self.undo.last_mut()) {
            (Some(open), Some(group)) if open == kind && kind != EditKind::Other => group.push(rev),
            _ => {
                self.undo.push(vec![rev]);
                if self.undo.len() > self.limit {
                    self.undo.remove(0);
                }
            }
        }
        self.open_group = Some(kind);
    }

    /// Ends the current typing group (called on cursor movement, save, etc.).
    pub fn break_group(&mut self) {
        self.open_group = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Reverts the last group; returns the selections to restore.
    pub fn undo(&mut self, buffer: &mut Buffer) -> Option<SelectionSet> {
        let group = self.undo.pop()?;
        for rev in group.iter().rev() {
            buffer.apply(&rev.inverse);
        }
        let sel = group.first().map(|r| r.before.clone());
        self.redo.push(group);
        self.open_group = None;
        sel
    }

    /// Re-applies the last undone group; returns the selections to restore.
    pub fn redo(&mut self, buffer: &mut Buffer) -> Option<SelectionSet> {
        let group = self.redo.pop()?;
        for rev in &group {
            buffer.apply(&rev.forward);
        }
        let sel = group.last().map(|r| r.after.clone());
        self.undo.push(group);
        self.open_group = None;
        sel
    }
}
