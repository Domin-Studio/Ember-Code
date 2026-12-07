//! UI-independent editing model: a buffer plus selections plus history, and
//! every editing command expressed as a transaction. The UI only maps input
//! events to these methods and renders the result.

use crate::wrap::WrapMap;
use crate::{
    buffer::Buffer,
    history::{EditKind, History},
    selection::{Selection, SelectionSet},
    transaction::{Assoc, Edit, Transaction},
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    PageUp(usize),
    PageDown(usize),
}

#[derive(Clone, Debug)]
pub struct EditorState {
    pub buffer: Buffer,
    selections: SelectionSet,
    /// Undo history, shared by every view of the same document.
    history: Rc<RefCell<History>>,
    pub tab_size: usize,
    pub insert_spaces: bool,
    /// Refuses every change to the text (diff views and other generated documents).
    pub read_only: bool,
    /// Version of the buffer when last saved, for dirty tracking.
    saved_version: u64,
    /// Soft wrap width in columns (None: no wrapping) and the row map for it,
    /// rebuilt lazily when the text, width or tab size changes.
    wrap_cols: Option<usize>,
    wrap: Option<WrapMap>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new(Buffer::new())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Newline,
    Word,
    Punct,
}

fn class(c: char) -> CharClass {
    if c == '\n' {
        CharClass::Newline
    } else if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn closing_pair(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

impl EditorState {
    pub fn new(buffer: Buffer) -> Self {
        let saved_version = buffer.version();
        Self {
            buffer,
            selections: SelectionSet::default(),
            history: Rc::new(RefCell::new(History::default())),
            tab_size: 4,
            insert_spaces: true,
            read_only: false,
            saved_version,
            wrap_cols: None,
            wrap: None,
        }
    }

    /// Edits that tidy the text before saving: trailing blanks removed from
    /// every line and/or a final line break added.
    pub fn save_fixups(&self, trim_trailing: bool, final_newline: bool) -> Vec<(Range<usize>, String)> {
        let mut edits = Vec::new();
        if trim_trailing {
            for line in 0..self.buffer.len_lines() {
                let text: Vec<char> = self.buffer.line(line).chars().collect();
                let keep = text.iter().rposition(|c| *c != ' ' && *c != '\t').map_or(0, |i| i + 1);
                if keep < text.len() {
                    let start = self.buffer.line_to_char(line);
                    edits.push((start + keep..start + text.len(), String::new()));
                }
            }
        }
        let len = self.buffer.len_chars();
        if final_newline && len > 0 && self.buffer.char_at(len - 1) != Some('\n') {
            edits.push((len..len, "\n".into()));
        }
        edits
    }

    // ------------------------------------------------------------ soft wrap

    /// Turns soft wrapping on at `cols` columns, or off with None.
    pub fn set_wrap_width(&mut self, cols: Option<usize>) {
        let cols = cols.map(|c| c.max(8));
        if self.wrap_cols != cols {
            self.wrap_cols = cols;
            self.wrap = None;
        }
    }

    pub fn wrap_width(&self) -> Option<usize> {
        self.wrap_cols
    }

    /// Brings the row map up to date with the text (call before using the
    /// row functions below after an edit).
    pub fn sync_wrap(&mut self) {
        // Always consumed, so the next update only covers later edits.
        let changes = self.buffer.take_line_changes();
        let Some(cols) = self.wrap_cols else {
            self.wrap = None;
            return;
        };
        match &mut self.wrap {
            Some(w) if w.cols == cols && w.tab == self.tab_size => match changes {
                Some((head, tail)) => w.update(&self.buffer, head, tail),
                None => w.version = self.buffer.version(),
            },
            _ => self.wrap = Some(WrapMap::new(&self.buffer, cols, self.tab_size)),
        }
    }

    /// Number of visual rows (lines, when not wrapping).
    pub fn visual_rows(&self) -> usize {
        self.wrap.as_ref().map_or(self.buffer.len_lines(), |w| w.rows())
    }

    pub fn first_row_of_line(&self, line: usize) -> usize {
        self.wrap.as_ref().map_or(line, |w| w.first_row(line))
    }

    /// Line, and row within that line, of a visual row.
    pub fn row_to_line(&self, row: usize) -> (usize, usize) {
        match &self.wrap {
            Some(w) => w.row_to_line(row),
            None => (row.min(self.buffer.len_lines().saturating_sub(1)), 0),
        }
    }

    /// Char columns where the rows of `line` after the first start.
    pub fn row_breaks(&self, line: usize) -> &[usize] {
        self.wrap.as_ref().map_or(&[], |w| w.breaks(line))
    }

    /// Visual row of a char position.
    pub fn visual_row_of(&self, pos: usize) -> usize {
        let (line, col) = self.buffer.line_col(pos);
        match &self.wrap {
            Some(w) => w.first_row(line) + w.segment_of(line, col),
            None => line,
        }
    }

    /// Display column (tabs expanded) at each char column of a line.
    fn display_cols(&self, line: usize) -> Vec<usize> {
        let tab = self.tab_size.max(1);
        let mut out = Vec::with_capacity(self.buffer.line_len(line) + 1);
        let mut d = 0;
        out.push(0);
        for ch in self.buffer.line(line).chars().take(self.buffer.line_len(line)) {
            d += if ch == '\t' { tab - d % tab } else { 1 };
            out.push(d);
        }
        out
    }

    /// Up/Down by visual rows: the goal is the display column within the row.
    fn vertical_wrapped(&self, w: &WrapMap, sel: &Selection, rows: isize) -> (usize, Option<usize>) {
        let (line, col) = self.buffer.line_col(sel.head);
        let seg = w.segment_of(line, col);
        let start = if seg == 0 { 0 } else { w.breaks(line)[seg - 1] };
        let cols = self.display_cols(line);
        // Continuation rows are drawn indented; the goal is a screen column.
        let indent = |l: usize, seg: usize| {
            if seg == 0 { 0 } else { crate::wrap::continuation_indent(self.buffer.line(l).chars(), w.cols, w.tab) }
        };
        let goal = sel.goal_column.unwrap_or(indent(line, seg) + cols[col] - cols[start]);
        let target = (w.first_row(line) + seg) as isize + rows;
        if target < 0 {
            return (0, Some(goal));
        }
        if target as usize >= w.rows() {
            return (self.buffer.len_chars(), Some(goal));
        }
        let (tl, tseg) = w.row_to_line(target as usize);
        let breaks = w.breaks(tl);
        let s = if tseg == 0 { 0 } else { breaks[tseg - 1] };
        // On a row that continues below, stop before its last char so the
        // cursor stays on this row (a column at the break belongs below).
        let e = match breaks.get(tseg) {
            Some(&b) => b.saturating_sub(1).max(s),
            None => self.buffer.line_len(tl),
        };
        let cols = self.display_cols(tl);
        let base = indent(tl, tseg);
        let mut c = s;
        while c < e && base + cols[c + 1] - cols[s] <= goal {
            c += 1;
        }
        (self.buffer.pos_at(tl, c), Some(goal))
    }

    pub fn from_text(text: &str) -> Self {
        Self::new(Buffer::from_text(text))
    }

    pub fn selections(&self) -> &SelectionSet {
        &self.selections
    }

    pub fn set_selections(&mut self, selections: SelectionSet) {
        let len = self.buffer.len_chars();
        self.selections = selections.transform(|s| Selection::new(s.anchor.min(len), s.head.min(len)));
        self.history.borrow_mut().break_group();
    }

    /// If the primary cursor is next to a bracket, the positions of that
    /// bracket and its partner (the char before the cursor wins, as in other
    /// editors). Scans at most 50 000 chars; brackets in strings or comments
    /// are not special-cased.
    pub fn matching_bracket(&self) -> Option<(usize, usize)> {
        const LIMIT: usize = 50_000;
        let pos = self.selections.primary().head;
        let pair = |c: char| -> Option<(char, char, bool)> {
            match c {
                '(' => Some(('(', ')', true)),
                '[' => Some(('[', ']', true)),
                '{' => Some(('{', '}', true)),
                ')' => Some(('(', ')', false)),
                ']' => Some(('[', ']', false)),
                '}' => Some(('{', '}', false)),
                _ => None,
            }
        };
        let candidates = [pos.checked_sub(1), Some(pos)];
        for at in candidates.into_iter().flatten() {
            let Some(c) = self.buffer.char_at(at) else { continue };
            let Some((open, close, forward)) = pair(c) else { continue };
            let mut depth = 0usize;
            if forward {
                let end = (at + LIMIT).min(self.buffer.len_chars());
                for (i, ch) in self.buffer.slice(at..end).chars().enumerate() {
                    if ch == open {
                        depth += 1;
                    } else if ch == close {
                        depth -= 1;
                        if depth == 0 {
                            return Some((at, at + i));
                        }
                    }
                }
            } else {
                let start = at.saturating_sub(LIMIT);
                let chars: Vec<char> = self.buffer.slice(start..at + 1).chars().collect();
                for (i, ch) in chars.iter().enumerate().rev() {
                    if *ch == close {
                        depth += 1;
                    } else if *ch == open {
                        depth -= 1;
                        if depth == 0 {
                            return Some((start + i, at));
                        }
                    }
                }
            }
            return None;
        }
        None
    }

    /// Selects `range` as the only selection (e.g. a search match).
    pub fn select_range(&mut self, range: Range<usize>) {
        self.set_selections(SelectionSet::single(Selection::new(range.start, range.end)));
    }

    /// Replaces each range with its text as **one** undo step (Replace All).
    /// Selections are mapped through the change. Returns how many ranges were replaced.
    pub fn replace_ranges(&mut self, replacements: Vec<(Range<usize>, String)>) -> usize {
        if self.read_only {
            return 0;
        }
        let count = replacements.len();
        let edits = replacements.into_iter().map(|(r, t)| Edit::replace(r, t)).collect();
        let Ok(tx) = Transaction::new(edits) else { return 0 };
        if tx.is_empty() {
            return 0;
        }
        self.history.borrow_mut().break_group();
        let before = self.selections.clone();
        let inverse = self.buffer.apply(&tx);
        self.selections =
            before.transform(|s| Selection::new(tx.map_pos(s.anchor, Assoc::After), tx.map_pos(s.head, Assoc::After)));
        self.history.borrow_mut().record(tx, inverse, before, self.selections.clone(), EditKind::Other);
        self.history.borrow_mut().break_group();
        count
    }

    /// Another view of the same document (a split editor): the same text
    /// and undo history, its own selections. Edits made in one view reach
    /// the others through [`Buffer::take_changes`] and [`EditorState::apply_remote`].
    pub fn new_view(&mut self) -> Self {
        self.buffer.set_track_changes(true);
        let mut view = self.clone();
        view.buffer.take_changes();
        view
    }

    /// Whether `other` is a view of the same document as this one.
    pub fn shares_document(&self, other: &EditorState) -> bool {
        Rc::ptr_eq(&self.history, &other.history)
    }

    /// Replays edits another view of this document made (`changes`), so the
    /// text becomes `source`; this view's selections follow the edits. If the
    /// replay does not end at the same text, the text is replaced by `source`.
    pub fn apply_remote(&mut self, changes: &[Transaction], source: &ropey::Rope) {
        let mut selections = self.selections.clone();
        let mut ok = true;
        for tx in changes {
            let len = self.buffer.len_chars();
            if tx.edits().iter().any(|e| e.range.end > len) {
                ok = false;
                break;
            }
            self.buffer.apply_remote(tx);
            selections = selections
                .transform(|s| Selection::new(tx.map_pos(s.anchor, Assoc::Before), tx.map_pos(s.head, Assoc::Before)));
        }
        // Comparing whole texts costs a pass over the document: lengths in
        // release builds, everything in debug builds (and tests).
        let differs =
            self.buffer.len_chars() != source.len_chars() || (cfg!(debug_assertions) && self.buffer.rope() != source);
        if !ok || differs {
            let len = self.buffer.len_chars();
            if let Ok(tx) = Transaction::new(vec![Edit::replace(0..len, source.to_string())]) {
                self.buffer.apply_remote(&tx);
            }
            let end = self.buffer.len_chars();
            selections = selections.transform(|s| Selection::new(s.anchor.min(end), s.head.min(end)));
        }
        self.selections = selections;
        self.sync_wrap();
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.version() != self.saved_version
    }

    pub fn mark_saved(&mut self) {
        self.saved_version = self.buffer.version();
        self.history.borrow_mut().break_group();
    }

    pub fn can_undo(&self) -> bool {
        self.history.borrow().can_undo()
    }
    pub fn can_redo(&self) -> bool {
        self.history.borrow().can_redo()
    }

    fn indent_unit(&self) -> String {
        if self.insert_spaces { " ".repeat(self.tab_size) } else { "\t".to_string() }
    }

    // ---------------------------------------------------------------- core

    /// Applies one edit per selection. `f` returns the edit and the caret
    /// offset (in chars) inside the inserted text where the cursor should land.
    fn edit_each(
        &mut self,
        kind: EditKind,
        mut f: impl FnMut(&Self, &Selection) -> Option<(Range<usize>, String, usize)>,
    ) {
        if self.read_only {
            return;
        }
        let mut edits = Vec::new();
        let mut carets = Vec::new();
        for sel in self.selections.iter() {
            match f(self, sel) {
                Some((range, text, caret)) => {
                    carets.push(Some((range.start, caret)));
                    edits.push(Edit::replace(range, text));
                }
                None => carets.push(None),
            }
        }
        let Ok(tx) = Transaction::new(edits) else { return };
        if tx.is_empty() {
            return;
        }
        let before = self.selections.clone();
        let inverse = self.buffer.apply(&tx);
        let mut new_sels = Vec::with_capacity(carets.len());
        for (sel, caret) in before.iter().zip(&carets) {
            let pos = match caret {
                Some((start, offset)) => tx.map_pos(*start, Assoc::Before) + offset,
                None => tx.map_pos(sel.head, Assoc::After),
            };
            new_sels.push(Selection::cursor(pos));
        }
        self.selections = SelectionSet::new(new_sels, before.primary_index());
        self.history.borrow_mut().record(tx, inverse, before, self.selections.clone(), kind);
    }

    // ---------------------------------------------------------------- typing

    /// Inserts `text` at every selection, replacing selected text.
    pub fn insert_text(&mut self, text: &str) {
        let n = text.chars().count();
        let kind = if text.contains('\n') { EditKind::Other } else { EditKind::Insert };
        if kind == EditKind::Other {
            self.history.borrow_mut().break_group();
        }
        self.edit_each(kind, |_, sel| Some((sel.range(), text.to_string(), n)));
    }

    /// Inserts a newline, keeping the current indentation and indenting
    /// after an opening bracket.
    pub fn newline(&mut self) {
        self.history.borrow_mut().break_group();
        let unit = self.indent_unit();
        self.edit_each(EditKind::Other, |ed, sel| {
            let b = &ed.buffer;
            let (line, col) = b.line_col(sel.start());
            let indent: String = b.indentation(line).chars().take(col).collect();
            let prev = sel.start().checked_sub(1).and_then(|p| b.char_at(p));
            let next = b.char_at(sel.end());
            let opens = prev.and_then(closing_pair);
            let mut text = format!("\n{indent}");
            if let Some(close) = opens {
                text.push_str(&unit);
                let caret = text.chars().count();
                if next == Some(close) {
                    text.push('\n');
                    text.push_str(&indent);
                }
                return Some((sel.range(), text, caret));
            }
            let caret = text.chars().count();
            Some((sel.range(), text, caret))
        });
        self.history.borrow_mut().break_group();
    }

    /// Tab: indent selected lines, or insert indentation at cursors.
    pub fn indent(&mut self) {
        if self.selections.iter().any(|s| !s.is_empty()) {
            return self.indent_lines(true);
        }
        let tab = self.tab_size.max(1);
        let spaces = self.insert_spaces;
        self.edit_each(EditKind::Insert, |ed, sel| {
            let text = if spaces {
                let (_, col) = ed.buffer.line_col(sel.head);
                " ".repeat(tab - col % tab)
            } else {
                "\t".to_string()
            };
            let n = text.chars().count();
            Some((sel.range(), text, n))
        });
    }

    /// Shift+Tab.
    pub fn outdent(&mut self) {
        self.indent_lines(false);
    }

    fn selected_lines(&self) -> Vec<usize> {
        let mut lines: Vec<usize> = Vec::new();
        for sel in self.selections.iter() {
            let first = self.buffer.char_to_line(sel.start());
            let mut last = self.buffer.char_to_line(sel.end());
            // A selection ending at column 0 doesn't include that line.
            if last > first && self.buffer.line_col(sel.end()).1 == 0 {
                last -= 1;
            }
            for l in first..=last {
                if lines.last() != Some(&l) && !lines.contains(&l) {
                    lines.push(l);
                }
            }
        }
        lines.sort_unstable();
        lines
    }

    fn indent_lines(&mut self, indent: bool) {
        self.history.borrow_mut().break_group();
        let unit = self.indent_unit();
        let tab = self.tab_size.max(1);
        let mut edits = Vec::new();
        for line in self.selected_lines() {
            let start = self.buffer.line_to_char(line);
            if indent {
                if self.buffer.line_len(line) > 0 {
                    edits.push(Edit::insert(start, unit.clone()));
                }
            } else {
                let ws = self.buffer.indentation(line);
                let remove =
                    if ws.starts_with('\t') { 1 } else { ws.chars().take_while(|c| *c == ' ').count().min(tab) };
                if remove > 0 {
                    edits.push(Edit::delete(start..start + remove));
                }
            }
        }
        self.apply_keeping_selections(edits);
    }

    /// Applies edits and maps existing selections through them (instead of
    /// collapsing to cursors). Used by line-wise operations.
    fn apply_keeping_selections(&mut self, edits: Vec<Edit>) {
        if self.read_only {
            return;
        }
        let Ok(tx) = Transaction::new(edits) else { return };
        if tx.is_empty() {
            return;
        }
        let before = self.selections.clone();
        let inverse = self.buffer.apply(&tx);
        self.selections = before.transform(|s| {
            let (a_assoc, h_assoc) =
                if s.is_reversed() { (Assoc::After, Assoc::Before) } else { (Assoc::Before, Assoc::After) };
            let (a_assoc, h_assoc) = if s.is_empty() { (Assoc::After, Assoc::After) } else { (a_assoc, h_assoc) };
            Selection::new(tx.map_pos(s.anchor, a_assoc), tx.map_pos(s.head, h_assoc))
        });
        self.history.borrow_mut().record(tx, inverse, before, self.selections.clone(), EditKind::Other);
    }

    /// Toggles a line comment (`//`, `#`, `--`) on all selected lines.
    pub fn toggle_line_comment(&mut self, prefix: &str) {
        self.history.borrow_mut().break_group();
        let lines = self.selected_lines();
        let non_blank: Vec<usize> =
            lines.into_iter().filter(|l| !self.buffer.line(*l).to_string().trim().is_empty()).collect();
        if non_blank.is_empty() {
            return;
        }
        let all_commented = non_blank.iter().all(|l| self.buffer.line(*l).to_string().trim_start().starts_with(prefix));
        let min_indent = non_blank.iter().map(|l| self.buffer.indentation(*l).chars().count()).min().unwrap_or(0);
        let mut edits = Vec::new();
        for line in non_blank {
            let start = self.buffer.line_to_char(line);
            let text = self.buffer.line(line).to_string();
            if all_commented {
                let ws = text.chars().take_while(|c| c.is_whitespace()).count();
                let after = &text[text.char_indices().nth(ws).map(|(i, _)| i).unwrap_or(text.len())..];
                let mut len = prefix.chars().count();
                if after[prefix.len()..].starts_with(' ') {
                    len += 1;
                }
                edits.push(Edit::delete(start + ws..start + ws + len));
            } else {
                edits.push(Edit::insert(start + min_indent, format!("{prefix} ")));
            }
        }
        self.apply_keeping_selections(edits);
    }

    // ---------------------------------------------------------------- deleting

    pub fn backspace(&mut self) {
        let tab = self.tab_size.max(1);
        let spaces = self.insert_spaces;
        self.edit_each(EditKind::Delete, |ed, sel| {
            if !sel.is_empty() {
                return Some((sel.range(), String::new(), 0));
            }
            let pos = sel.head;
            if pos == 0 {
                return None;
            }
            let (line, col) = ed.buffer.line_col(pos);
            let before: String = ed.buffer.line(line).chars().take(col).collect();
            if spaces && col > 0 && before.chars().all(|c| c == ' ') {
                let n = ((col - 1) % tab) + 1;
                return Some((pos - n..pos, String::new(), 0));
            }
            // Delete an auto-closed pair together: `(|)` -> `|`.
            let prev = ed.buffer.char_at(pos - 1);
            let next = ed.buffer.char_at(pos);
            if let (Some(p), Some(n)) = (prev, next)
                && (closing_pair(p) == Some(n) || (p == n && (p == '"' || p == '\'')))
            {
                return Some((pos - 1..pos + 1, String::new(), 0));
            }
            Some((pos - 1..pos, String::new(), 0))
        });
    }

    pub fn delete_forward(&mut self) {
        let len = self.buffer.len_chars();
        self.edit_each(EditKind::Delete, |_, sel| {
            if !sel.is_empty() {
                Some((sel.range(), String::new(), 0))
            } else if sel.head < len {
                Some((sel.head..sel.head + 1, String::new(), 0))
            } else {
                None
            }
        });
    }

    pub fn delete_word_left(&mut self) {
        self.history.borrow_mut().break_group();
        self.edit_each(EditKind::Other, |ed, sel| {
            if !sel.is_empty() {
                return Some((sel.range(), String::new(), 0));
            }
            let to = ed.word_left(sel.head);
            (to < sel.head).then(|| (to..sel.head, String::new(), 0))
        });
    }

    pub fn delete_word_right(&mut self) {
        self.history.borrow_mut().break_group();
        self.edit_each(EditKind::Other, |ed, sel| {
            if !sel.is_empty() {
                return Some((sel.range(), String::new(), 0));
            }
            let to = ed.word_right(sel.head);
            (to > sel.head).then(|| (sel.head..to, String::new(), 0))
        });
    }

    // ---------------------------------------------------------------- clipboard

    /// Selected text, one entry per selection; an empty selection copies its whole line.
    pub fn copy(&self) -> Vec<String> {
        self.selections
            .iter()
            .map(|s| {
                if s.is_empty() {
                    let line = self.buffer.char_to_line(s.head);
                    format!("{}\n", self.buffer.line(line))
                } else {
                    self.buffer.slice(s.range()).to_string()
                }
            })
            .collect()
    }

    pub fn cut(&mut self) -> Vec<String> {
        let copied = self.copy();
        self.history.borrow_mut().break_group();
        let len = self.buffer.len_chars();
        self.edit_each(EditKind::Other, |ed, sel| {
            if sel.is_empty() {
                let line = ed.buffer.char_to_line(sel.head);
                let start = ed.buffer.line_to_char(line);
                let end = (start + ed.buffer.rope().line(line).len_chars()).min(len);
                Some((start..end, String::new(), 0))
            } else {
                Some((sel.range(), String::new(), 0))
            }
        });
        copied
    }

    /// Pastes; if the clipboard has one line per cursor, distributes them.
    pub fn paste(&mut self, text: &str) {
        self.history.borrow_mut().break_group();
        let parts: Vec<&str> = text.split('\n').collect();
        let distribute = self.selections.len() > 1 && parts.len() == self.selections.len();
        let mut i = 0;
        self.edit_each(EditKind::Other, |_, sel| {
            let t = if distribute { parts[i].to_string() } else { text.to_string() };
            i += 1;
            let n = t.chars().count();
            Some((sel.range(), t, n))
        });
        self.history.borrow_mut().break_group();
    }

    // ---------------------------------------------------------------- history

    pub fn undo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        match self.history.borrow_mut().undo(&mut self.buffer) {
            Some(sel) => {
                self.selections = sel;
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        match self.history.borrow_mut().redo(&mut self.buffer) {
            Some(sel) => {
                self.selections = sel;
                true
            }
            None => false,
        }
    }

    // ---------------------------------------------------------------- movement

    fn word_left(&self, mut pos: usize) -> usize {
        let b = &self.buffer;
        while pos > 0 && class(b.char_at(pos - 1).unwrap_or(' ')) == CharClass::Space {
            pos -= 1;
        }
        if pos == 0 {
            return 0;
        }
        let c = class(b.char_at(pos - 1).unwrap_or(' '));
        if c == CharClass::Newline {
            return pos - 1;
        }
        while pos > 0 && class(b.char_at(pos - 1).unwrap_or(' ')) == c {
            pos -= 1;
        }
        pos
    }

    fn word_right(&self, mut pos: usize) -> usize {
        let b = &self.buffer;
        let len = b.len_chars();
        while pos < len && class(b.char_at(pos).unwrap_or(' ')) == CharClass::Space {
            pos += 1;
        }
        if pos >= len {
            return len;
        }
        let c = class(b.char_at(pos).unwrap_or(' '));
        if c == CharClass::Newline {
            return pos + 1;
        }
        while pos < len && class(b.char_at(pos).unwrap_or(' ')) == c {
            pos += 1;
        }
        pos
    }

    fn vertical(&self, sel: &Selection, lines: isize) -> (usize, Option<usize>) {
        if let Some(w) = &self.wrap {
            return self.vertical_wrapped(w, sel, lines);
        }
        let (line, col) = self.buffer.line_col(sel.head);
        let goal = sel.goal_column.unwrap_or(col);
        let target = line as isize + lines;
        if target < 0 {
            return (0, Some(goal));
        }
        let last = self.buffer.len_lines().saturating_sub(1);
        if target as usize > last {
            return (self.buffer.len_chars(), Some(goal));
        }
        (self.buffer.pos_at(target as usize, goal), Some(goal))
    }

    fn line_start_smart(&self, pos: usize) -> usize {
        let (line, col) = self.buffer.line_col(pos);
        let indent = self.buffer.indentation(line).chars().count();
        let start = self.buffer.line_to_char(line);
        if col == indent { start } else { start + indent }
    }

    /// Moves (or extends, with `extend`) every selection.
    pub fn move_cursors(&mut self, movement: Movement, extend: bool) {
        self.history.borrow_mut().break_group();
        self.sync_wrap();
        let len = self.buffer.len_chars();
        let new = self.selections.transform(|sel| {
            // Collapsing a selection with Left/Right goes to its edge.
            if !extend && !sel.is_empty() {
                match movement {
                    Movement::Left => return Selection::cursor(sel.start()),
                    Movement::Right => return Selection::cursor(sel.end()),
                    _ => {}
                }
            }
            let (head, goal) = match movement {
                Movement::Left => (sel.head.saturating_sub(1), None),
                Movement::Right => ((sel.head + 1).min(len), None),
                Movement::Up => self.vertical(&sel, -1),
                Movement::Down => self.vertical(&sel, 1),
                Movement::PageUp(n) => self.vertical(&sel, -(n as isize)),
                Movement::PageDown(n) => self.vertical(&sel, n as isize),
                Movement::WordLeft => (self.word_left(sel.head), None),
                Movement::WordRight => (self.word_right(sel.head), None),
                Movement::LineStart => (self.line_start_smart(sel.head), None),
                Movement::LineEnd => {
                    let line = self.buffer.char_to_line(sel.head);
                    (self.buffer.line_to_char(line) + self.buffer.line_len(line), None)
                }
                Movement::DocStart => (0, None),
                Movement::DocEnd => (len, None),
            };
            let anchor = if extend { sel.anchor } else { head };
            Selection { anchor, head, goal_column: goal }
        });
        self.selections = new;
    }

    /// Mouse click: place a single cursor (or extend the primary with shift).
    pub fn click(&mut self, pos: usize, extend: bool) {
        let pos = pos.min(self.buffer.len_chars());
        let sel = if extend { Selection::new(self.selections.primary().anchor, pos) } else { Selection::cursor(pos) };
        self.set_selections(SelectionSet::single(sel));
    }

    /// Alt+click: add a cursor.
    pub fn add_cursor(&mut self, pos: usize) {
        let pos = pos.min(self.buffer.len_chars());
        self.set_selections(self.selections.push(Selection::cursor(pos)));
    }

    /// Ctrl+Alt+Up/Down: add a cursor on the adjacent line from the primary.
    pub fn add_cursor_vertical(&mut self, down: bool) {
        let edge = if down {
            *self.selections.iter().max_by_key(|s| s.head).expect("non-empty")
        } else {
            *self.selections.iter().min_by_key(|s| s.head).expect("non-empty")
        };
        let line = self.buffer.char_to_line(edge.head);
        if (!down && line == 0) || (down && line + 1 >= self.buffer.len_lines()) {
            return;
        }
        let (pos, goal) = self.vertical(&edge, if down { 1 } else { -1 });
        let sel = Selection { anchor: pos, head: pos, goal_column: goal };
        self.selections = self.selections.push(sel);
        self.history.borrow_mut().break_group();
    }

    pub fn select_all(&mut self) {
        self.set_selections(SelectionSet::single(Selection::new(0, self.buffer.len_chars())));
    }

    /// Range of the word around `pos`, if any.
    pub fn word_at(&self, pos: usize) -> Option<Range<usize>> {
        let b = &self.buffer;
        let is_word = |p: usize| b.char_at(p).is_some_and(|c| class(c) == CharClass::Word);
        let mut start = pos;
        if !is_word(start) {
            if start > 0 && is_word(start - 1) {
                start -= 1;
            } else {
                return None;
            }
        }
        while start > 0 && is_word(start - 1) {
            start -= 1;
        }
        let mut end = start;
        while is_word(end) {
            end += 1;
        }
        Some(start..end)
    }

    /// What to highlight elsewhere in the view: the selected text when there
    /// is a single one-line selection, otherwise the word under the cursor.
    /// The flag says whether only whole-word matches count.
    pub fn occurrence_target(&self) -> Option<(String, bool)> {
        if self.selections.len() != 1 {
            return None;
        }
        let s = self.selections.primary();
        if s.is_empty() {
            let r = self.word_at(s.head)?;
            return Some((self.buffer.slice(r).to_string(), true));
        }
        if s.end() - s.start() > 200 {
            return None;
        }
        let text = self.buffer.slice(s.range()).to_string();
        if text.contains('\n') || text.trim().is_empty() {
            return None;
        }
        let whole = text.chars().all(|c| class(c) == CharClass::Word);
        Some((text, whole))
    }

    /// Double-click.
    pub fn select_word_at(&mut self, pos: usize) {
        match self.word_at(pos) {
            Some(r) => self.set_selections(SelectionSet::single(Selection::new(r.start, r.end))),
            None => self.click(pos, false),
        }
    }

    /// Triple-click / Ctrl+L: select whole lines of the primary selection.
    pub fn select_line(&mut self) {
        let p = self.selections.primary();
        let first = self.buffer.char_to_line(p.start());
        let last = self.buffer.char_to_line(p.end());
        let start = self.buffer.line_to_char(first);
        let end = if last + 1 < self.buffer.len_lines() {
            self.buffer.line_to_char(last + 1)
        } else {
            self.buffer.len_chars()
        };
        self.set_selections(SelectionSet::single(Selection::new(start, end)));
    }

    /// Ctrl+D: select the word under the cursor, then add the next occurrence.
    pub fn select_next_occurrence(&mut self) {
        let primary = self.selections.primary();
        if primary.is_empty() {
            if let Some(r) = self.word_at(primary.head) {
                let set = self.selections.transform(|s| if s == primary { Selection::new(r.start, r.end) } else { s });
                self.set_selections(set);
            }
            return;
        }
        let needle = self.buffer.slice(primary.range()).to_string();
        let matches = self.buffer.find_all(&needle, true);
        let last_end = self.selections.iter().map(|s| s.end()).max().unwrap_or(0);
        let taken = |r: &Range<usize>| self.selections.iter().any(|s| s.range() == *r);
        let next =
            matches.iter().find(|r| r.start >= last_end && !taken(r)).or_else(|| matches.iter().find(|r| !taken(r)));
        if let Some(r) = next.cloned() {
            self.set_selections(self.selections.push(Selection::new(r.start, r.end)));
        }
    }

    /// Escape: collapse to the primary cursor.
    pub fn collapse_selections(&mut self) {
        let p = self.selections.primary();
        self.set_selections(SelectionSet::single(Selection::cursor(p.head)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds an editor from text where `|` marks cursors and `[...]` a selection
    /// (anchor at `[`, head at `]`).
    fn ed(marked: &str) -> EditorState {
        let mut text = String::new();
        let mut sels = Vec::new();
        let mut anchor = None;
        for c in marked.chars() {
            let pos = text.chars().count();
            match c {
                '|' => sels.push(Selection::cursor(pos)),
                '[' => anchor = Some(pos),
                ']' => sels.push(Selection::new(anchor.take().expect("unbalanced"), pos)),
                _ => text.push(c),
            }
        }
        let mut e = EditorState::from_text(&text);
        if !sels.is_empty() {
            e.set_selections(SelectionSet::new(sels, 0));
        }
        e
    }

    /// Renders the editor state back to the marked format.
    fn show(e: &EditorState) -> String {
        let text: Vec<char> = e.buffer.text().chars().collect();
        let mut out = String::new();
        for i in 0..=text.len() {
            for s in e.selections().iter() {
                if s.is_empty() && s.head == i {
                    out.push('|');
                } else if !s.is_empty() && s.start() == i {
                    out.push('[');
                }
            }
            for s in e.selections().iter() {
                if !s.is_empty() && s.end() == i {
                    out.push(']');
                }
            }
            if i < text.len() {
                out.push(text[i]);
            }
        }
        out
    }

    #[test]
    fn typing_at_multiple_cursors() {
        let mut e = ed("a|b\nc|d");
        e.insert_text("XY");
        assert_eq!(show(&e), "aXY|b\ncXY|d");
    }

    #[test]
    fn typing_replaces_selection() {
        let mut e = ed("hello [world]!");
        e.insert_text("ember");
        assert_eq!(show(&e), "hello ember|!");
    }

    #[test]
    fn views_share_text_and_history() {
        let mut a = EditorState::from_text("hello world");
        a.set_selections(SelectionSet::single(Selection::cursor(11)));
        let mut b = a.new_view();
        b.set_selections(SelectionSet::single(Selection::cursor(0)));
        assert!(a.shares_document(&b));

        a.insert_text("!");
        let changes = a.buffer.take_changes();
        b.apply_remote(&changes, a.buffer.rope());
        assert_eq!(b.buffer.text(), "hello world!");
        assert_eq!(b.selections().primary().head, 0, "the other view's cursor stays put");

        // Moving to the other view (a click) starts a new undo step.
        b.set_selections(SelectionSet::single(Selection::cursor(0)));
        b.insert_text(">> ");
        let changes = b.buffer.take_changes();
        a.apply_remote(&changes, b.buffer.rope());
        assert_eq!(a.buffer.text(), ">> hello world!");
        assert_eq!(a.selections().primary().head, 15, "cursors after the edit move with the text");

        // One history: undo in either view undoes the last edit, whichever view made it.
        assert!(a.undo());
        let changes = a.buffer.take_changes();
        b.apply_remote(&changes, a.buffer.rope());
        assert_eq!(b.buffer.text(), "hello world!");
        assert!(b.undo());
        let changes = b.buffer.take_changes();
        a.apply_remote(&changes, b.buffer.rope());
        assert_eq!(a.buffer.text(), "hello world");
        assert!(a.redo());
        assert_eq!(a.buffer.text(), "hello world!");
    }

    #[test]
    fn view_out_of_step_adopts_the_source_text() {
        let mut a = EditorState::from_text("abc");
        let mut b = a.new_view();
        b.set_selections(SelectionSet::single(Selection::cursor(3)));
        a.select_all();
        a.insert_text("a much longer text");
        a.buffer.take_changes();
        // The changes were lost: replaying nothing still ends at the source text.
        b.apply_remote(&[], a.buffer.rope());
        assert_eq!(b.buffer.text(), "a much longer text");
        assert_eq!(b.selections().primary().head, 3);
    }

    #[test]
    fn undo_groups_consecutive_typing() {
        let mut e = ed("|");
        for c in ["a", "b", "c"] {
            e.insert_text(c);
        }
        e.move_cursors(Movement::Left, false);
        e.insert_text("X");
        assert_eq!(show(&e), "abX|c");
        assert!(e.undo());
        assert_eq!(show(&e), "ab|c");
        assert!(e.undo());
        assert_eq!(show(&e), "|");
        assert!(!e.undo());
        assert!(e.redo());
        assert_eq!(e.buffer.text(), "abc");
        assert!(e.redo());
        assert_eq!(e.buffer.text(), "abXc");
    }

    #[test]
    fn backspace_variants() {
        let mut e = ed("ab|c");
        e.backspace();
        assert_eq!(show(&e), "a|c");

        let mut e = ed("        |x");
        e.backspace();
        assert_eq!(show(&e), "    |x");

        let mut e = ed("f(|)");
        e.backspace();
        assert_eq!(show(&e), "f|");

        let mut e = ed("|abc");
        e.backspace();
        assert_eq!(show(&e), "|abc");
    }

    #[test]
    fn newline_keeps_and_adds_indent() {
        let mut e = ed("    let x = 1;|");
        e.newline();
        assert_eq!(show(&e), "    let x = 1;\n    |");

        let mut e = ed("fn main() {|}");
        e.newline();
        assert_eq!(show(&e), "fn main() {\n    |\n}");
    }

    #[test]
    fn vertical_movement_keeps_goal_column() {
        let mut e = ed("abcdef|\nab\nabcdefgh");
        e.move_cursors(Movement::Down, false);
        assert_eq!(show(&e), "abcdef\nab|\nabcdefgh");
        e.move_cursors(Movement::Down, false);
        assert_eq!(show(&e), "abcdef\nab\nabcdef|gh");
    }

    #[test]
    fn word_movement() {
        let mut e = ed("|foo_bar.baz  qux");
        e.move_cursors(Movement::WordRight, false);
        assert_eq!(show(&e), "foo_bar|.baz  qux");
        e.move_cursors(Movement::WordRight, false);
        assert_eq!(show(&e), "foo_bar.|baz  qux");
        e.move_cursors(Movement::WordRight, true);
        assert_eq!(show(&e), "foo_bar.[baz]  qux");
        e.move_cursors(Movement::WordLeft, false);
        assert_eq!(show(&e), "foo_bar.|baz  qux");
    }

    #[test]
    fn smart_home_toggles() {
        let mut e = ed("    code|");
        e.move_cursors(Movement::LineStart, false);
        assert_eq!(show(&e), "    |code");
        e.move_cursors(Movement::LineStart, false);
        assert_eq!(show(&e), "|    code");
    }

    #[test]
    fn indent_and_outdent_lines() {
        let mut e = ed("[a\nb]");
        e.indent();
        assert_eq!(e.buffer.text(), "    a\n    b");
        e.outdent();
        assert_eq!(e.buffer.text(), "a\nb");
    }

    #[test]
    fn tab_inserts_to_next_stop() {
        let mut e = ed("ab|");
        e.indent();
        assert_eq!(show(&e), "ab  |");
    }

    #[test]
    fn toggle_comment_roundtrip() {
        let mut e = ed("  [a\n    b]");
        e.toggle_line_comment("//");
        assert_eq!(e.buffer.text(), "  // a\n  //   b");
        e.toggle_line_comment("//");
        assert_eq!(e.buffer.text(), "  a\n    b");
    }

    #[test]
    fn select_next_occurrence_adds_cursors() {
        let mut e = ed("fo|o bar foo foo");
        e.select_next_occurrence();
        assert_eq!(show(&e), "[foo] bar foo foo");
        e.select_next_occurrence();
        e.select_next_occurrence();
        assert_eq!(show(&e), "[foo] bar [foo] [foo]");
        e.insert_text("x");
        assert_eq!(e.buffer.text(), "x bar x x");
    }

    #[test]
    fn add_cursor_below_then_type() {
        let mut e = ed("a|bc\ndef\ng");
        e.add_cursor_vertical(true);
        e.add_cursor_vertical(true);
        e.insert_text("!");
        assert_eq!(e.buffer.text(), "a!bc\nd!ef\ng!");
    }

    #[test]
    fn cut_whole_line_and_paste_distributes() {
        let mut e = ed("one\ntw|o\nthree");
        let clip = e.cut();
        assert_eq!(clip, vec!["two\n".to_string()]);
        assert_eq!(e.buffer.text(), "one\nthree");

        let mut e = ed("|a\n|b");
        e.paste("1\n2");
        assert_eq!(e.buffer.text(), "1a\n2b");
    }

    #[test]
    fn dirty_tracking() {
        let mut e = ed("|");
        assert!(!e.is_dirty());
        e.insert_text("x");
        assert!(e.is_dirty());
        e.mark_saved();
        assert!(!e.is_dirty());
        e.undo();
        assert!(e.is_dirty());
    }

    #[test]
    fn delete_word_left() {
        let mut e = ed("let value|");
        e.delete_word_left();
        assert_eq!(show(&e), "let |");
    }
}

#[cfg(test)]
mod replace_tests {
    use super::*;
    use crate::search::SearchQuery;

    #[test]
    fn replace_all_is_one_undo_step() {
        let mut ed = EditorState::from_text("fire, fire and more fire");
        let search = SearchQuery { pattern: "fire".into(), ..Default::default() }.compile().unwrap().unwrap();
        let n = ed.replace_ranges(search.replacements(&ed.buffer, "ember"));
        assert_eq!(n, 3);
        assert_eq!(ed.buffer.text(), "ember, ember and more ember");
        assert!(ed.undo());
        assert_eq!(ed.buffer.text(), "fire, fire and more fire");
        assert!(ed.redo());
        assert_eq!(ed.buffer.text(), "ember, ember and more ember");
    }

    #[test]
    fn select_range_clamps() {
        let mut ed = EditorState::from_text("abc");
        ed.select_range(1..99);
        assert_eq!(ed.selections().primary().range(), 1..3);
    }
}

#[cfg(test)]
mod bracket_tests {
    use super::*;

    fn at(text: &str, pos: usize) -> Option<(usize, usize)> {
        let mut ed = EditorState::from_text(text);
        ed.select_range(pos..pos);
        ed.matching_bracket()
    }

    #[test]
    fn finds_partners_in_both_directions_and_nesting() {
        let text = "fn a() { b[(1)] }";
        assert_eq!(at(text, 5), Some((4, 5)), "after '(' of a()");
        assert_eq!(at(text, 7), Some((7, 16)), "before the opening brace");
        assert_eq!(at(text, 17), Some((7, 16)), "after the closing brace");
        assert_eq!(at(text, 11), Some((10, 14)), "after '[' — nested");
        assert_eq!(at(text, 2), None, "not next to a bracket");
        assert_eq!(at("((", 1), None, "unbalanced");
    }
}

/// Char-column ranges where `needle` occurs in `line`; with `whole_word`,
/// only matches not touching other word characters.
pub fn occurrences_in_line(line: &str, needle: &str, whole_word: bool) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let is_word = |c: Option<char>| c.is_some_and(|c| class(c) == CharClass::Word);
    let mut out = Vec::new();
    let mut col = 0;
    let mut last = 0;
    for (byte, _) in line.match_indices(needle) {
        if byte < last {
            continue; // overlapping
        }
        col += line[last..byte].chars().count();
        let len = needle.chars().count();
        let ok = !whole_word
            || (!is_word(line[..byte].chars().next_back()) && !is_word(line[byte + needle.len()..].chars().next()));
        if ok {
            out.push(col..col + len);
        }
        col += len;
        last = byte + needle.len();
    }
    out
}

#[cfg(test)]
mod occurrence_tests {
    use super::{EditorState, occurrences_in_line};
    use crate::{Selection, SelectionSet};

    #[test]
    fn target_is_word_or_selection() {
        let mut ed = EditorState::from_text("let foo = foo_bar + foo;\nx");
        ed.set_selections(SelectionSet::single(Selection::cursor(5)));
        assert_eq!(ed.occurrence_target(), Some(("foo".into(), true)));
        ed.set_selections(SelectionSet::single(Selection::new(8, 11)));
        assert_eq!(ed.occurrence_target(), Some(("= f".into(), false)));
        ed.set_selections(SelectionSet::single(Selection::new(20, 26)));
        assert_eq!(ed.occurrence_target(), None, "multi-line selections are skipped");
        ed.set_selections(SelectionSet::single(Selection::cursor(3)));
        assert_eq!(ed.occurrence_target(), Some(("let".into(), true)), "cursor right after a word");
        ed.set_selections(SelectionSet::single(Selection::new(3, 4)));
        assert_eq!(ed.occurrence_target(), None, "whitespace-only selection");
    }

    #[test]
    fn whole_word_matching_in_a_line() {
        let line = "foo foo_bar barfoo (foo) é foo";
        assert_eq!(occurrences_in_line(line, "foo", true), vec![0..3, 20..23, 27..30]);
        assert_eq!(occurrences_in_line(line, "foo", false).len(), 5);
        assert_eq!(occurrences_in_line("aaaa", "aa", false), vec![0..2, 2..4], "no overlaps");
        assert!(occurrences_in_line("abc", "", false).is_empty());
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::{EditorState, Movement};
    use crate::{Selection, SelectionSet};

    #[test]
    fn up_down_move_by_visual_rows() {
        // 8 columns: "one two three" -> "one two " / "three"
        let mut ed = EditorState::from_text("one two three\nx");
        ed.set_wrap_width(Some(8));
        ed.sync_wrap();
        assert_eq!(ed.visual_rows(), 3);
        assert_eq!(ed.visual_row_of(9), 1, "'h' of three is on the second row");
        ed.set_selections(SelectionSet::single(Selection::cursor(2)));
        ed.move_cursors(Movement::Down, false);
        assert_eq!(ed.selections().primary().head, 10, "same column on the next row: th|ree");
        ed.move_cursors(Movement::Down, false);
        assert_eq!(ed.selections().primary().head, 15, "x line, clamped to its end");
        ed.move_cursors(Movement::Up, false);
        assert_eq!(ed.selections().primary().head, 10, "goal column kept");
        ed.move_cursors(Movement::Up, false);
        assert_eq!(ed.selections().primary().head, 2);
        // From the end of the first row (col 7, before the break) down.
        ed.set_selections(SelectionSet::single(Selection::cursor(7)));
        ed.move_cursors(Movement::Down, false);
        assert_eq!(ed.selections().primary().head, 13, "end of 'three'");
        ed.move_cursors(Movement::Up, false);
        assert_eq!(ed.selections().primary().head, 7, "back up stays on the first row");
    }

    #[test]
    fn wrap_follows_edits_and_can_be_turned_off() {
        let mut ed = EditorState::from_text("aaaa bbbb");
        ed.set_wrap_width(Some(8));
        ed.sync_wrap();
        assert_eq!(ed.visual_rows(), 2);
        ed.set_selections(SelectionSet::single(Selection::cursor(4)));
        ed.insert_text(" cccc dddd");
        ed.sync_wrap();
        assert_eq!(ed.visual_rows(), 4, "aaaa / cccc / dddd / bbbb");
        ed.set_wrap_width(None);
        ed.sync_wrap();
        assert_eq!(ed.visual_rows(), 1);
        assert_eq!(ed.row_to_line(0), (0, 0));
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::EditorState;

    #[test]
    fn read_only_text_never_changes() {
        let mut ed = EditorState::from_text("fixed\ntext");
        ed.read_only = true;
        ed.insert_text("x");
        ed.newline();
        ed.backspace();
        ed.indent();
        ed.toggle_line_comment("//");
        ed.paste("pasted");
        let _ = ed.cut();
        assert_eq!(ed.replace_ranges(vec![(0..5, "y".into())]), 0);
        assert!(!ed.undo());
        assert_eq!(ed.buffer.text(), "fixed\ntext");
        assert!(!ed.is_dirty());
        ed.select_all();
        assert_eq!(ed.copy(), vec!["fixed\ntext".to_string()], "copying still works");
    }
}

#[cfg(test)]
mod save_fixup_tests {
    use super::EditorState;

    #[test]
    fn trims_and_adds_the_final_newline() {
        let mut ed = EditorState::from_text("a  \n\tb\t\n   \nc");
        let edits = ed.save_fixups(true, true);
        ed.replace_ranges(edits);
        assert_eq!(ed.buffer.text(), "a\n\tb\n\nc\n", "leading indentation stays");
        assert!(ed.save_fixups(true, true).is_empty(), "nothing left to do");
        assert!(EditorState::from_text("").save_fixups(true, true).is_empty(), "empty files stay empty");
        assert!(EditorState::from_text("x ").save_fixups(false, false).is_empty(), "both off");
    }
}
