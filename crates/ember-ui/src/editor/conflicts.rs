//! Merge conflicts in the editor: the current and incoming changes are
//! tinted, actions after each `<<<<<<<` line keep one side or both, and
//! commands do the same for the conflict at the cursor.

use super::Editor;
use ember_git::{Conflict, Resolution};
use gpui::{Context, Window, actions};
use std::rc::Rc;

actions!(editor, [AcceptCurrentChange, AcceptIncomingChange, AcceptBothChanges, NextConflict, PreviousConflict]);

impl Editor {
    /// The conflicts in the text, worked out once per edit. Diff views have none.
    pub(crate) fn conflicts(&mut self) -> Rc<Vec<Conflict>> {
        let version = self.state.buffer.version();
        if let Some((v, found)) = &self.conflicts
            && *v == version
        {
            return found.clone();
        }
        let rope = self.state.buffer.rope();
        let found = if self.diff.is_some() || !ember_git::may_have_conflicts(rope.chunks()) {
            Vec::new()
        } else {
            ember_git::find_conflicts(rope.lines().map(|l| l.chars().take(8).collect::<String>()))
        };
        let found = Rc::new(found);
        self.conflicts = Some((version, found.clone()));
        found
    }

    /// Keeps `resolution` of conflict `ix`, markers removed, as one undo step.
    pub(crate) fn resolve_conflict(&mut self, ix: usize, resolution: Resolution, cx: &mut Context<Self>) -> bool {
        let Some(conflict) = self.conflicts().get(ix).cloned() else { return false };
        let buffer = &self.state.buffer;
        let mut text = String::new();
        for range in conflict.kept(resolution) {
            for line in range {
                text.extend(buffer.line(line).chars());
                text.push('\n');
            }
        }
        let start = buffer.line_to_char(conflict.start);
        let end = if conflict.end + 1 < buffer.len_lines() {
            buffer.line_to_char(conflict.end + 1)
        } else {
            // The end marker is the last line, without a newline after it.
            text.pop();
            buffer.len_chars()
        };
        if self.replace_ranges(vec![(start..end, text)], cx) == 0 {
            return false;
        }
        self.reveal_range(start..start, cx);
        true
    }

    fn cursor_line(&self) -> usize {
        self.state.buffer.char_to_line(self.state.selections().primary().head)
    }

    /// The conflict the cursor is in, or else the next one below it.
    fn conflict_for_cursor(&mut self) -> Option<usize> {
        let line = self.cursor_line();
        let conflicts = self.conflicts();
        conflicts.iter().position(|c| c.contains(line)).or_else(|| conflicts.iter().position(|c| c.start > line))
    }

    fn accept(&mut self, resolution: Resolution, cx: &mut Context<Self>) {
        if let Some(ix) = self.conflict_for_cursor() {
            self.resolve_conflict(ix, resolution, cx);
        }
    }

    pub(super) fn accept_current(&mut self, _: &AcceptCurrentChange, _: &mut Window, cx: &mut Context<Self>) {
        self.accept(Resolution::Current, cx);
    }

    pub(super) fn accept_incoming(&mut self, _: &AcceptIncomingChange, _: &mut Window, cx: &mut Context<Self>) {
        self.accept(Resolution::Incoming, cx);
    }

    pub(super) fn accept_both(&mut self, _: &AcceptBothChanges, _: &mut Window, cx: &mut Context<Self>) {
        self.accept(Resolution::Both, cx);
    }

    /// Moves to the next conflict's first line (wrapping around).
    pub(super) fn next_conflict(&mut self, _: &NextConflict, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.cursor_line();
        let conflicts = self.conflicts();
        if let Some(c) = conflicts.iter().find(|c| c.start > line).or(conflicts.first()) {
            let pos = self.state.buffer.line_to_char(c.start);
            self.reveal_range(pos..pos, cx);
        }
    }

    /// Moves to the previous conflict's first line (wrapping around).
    pub(super) fn previous_conflict(&mut self, _: &PreviousConflict, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.cursor_line();
        let conflicts = self.conflicts();
        if let Some(c) = conflicts.iter().rfind(|c| c.start < line).or(conflicts.last()) {
            let pos = self.state.buffer.line_to_char(c.start);
            self.reveal_range(pos..pos, cx);
        }
    }
}
