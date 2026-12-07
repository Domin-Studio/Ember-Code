//! A text field: cursor and selection, word movement, clipboard, mouse
//! selection, scrolling and IME composition. Single-line by default;
//! [`TextInput::multiline`] makes a box where Enter starts a new line and the
//! box grows with its text up to a number of lines, then scrolls.
//!
//! Offsets inside are UTF-8 byte offsets into `text` (always on char
//! boundaries); the platform input handler speaks UTF-16 and is converted.

use crate::theme::{ActiveTheme, c};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId, IntoElement,
    KeyBinding, KeyContext, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels,
    Point, Render, SharedString, Style, TextRun, UTF16Selection, Window, WrappedLine, actions, div, fill, point,
    prelude::*, px, relative, size,
};
use std::ops::Range;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        Left,
        Right,
        WordLeft,
        WordRight,
        Home,
        End,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Newline,
        Up,
        Down,
        SelectUp,
        SelectDown,
        DocStart,
        DocEnd,
        SelectDocStart,
        SelectDocEnd,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("TextInput");
    // Only multi-line boxes take these, so in a single-line field Enter and
    // the arrows still reach the list or dialog around it.
    let multi = Some("TextInput && multiline");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("ctrl-left", WordLeft, ctx),
        KeyBinding::new("ctrl-right", WordRight, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, ctx),
        KeyBinding::new("shift-home", SelectHome, ctx),
        KeyBinding::new("shift-end", SelectEnd, ctx),
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("ctrl-c", Copy, ctx),
        KeyBinding::new("ctrl-x", Cut, ctx),
        KeyBinding::new("ctrl-v", Paste, ctx),
        KeyBinding::new("shift-insert", Paste, ctx),
        KeyBinding::new("enter", Newline, multi),
        KeyBinding::new("shift-enter", Newline, multi),
        KeyBinding::new("up", Up, multi),
        KeyBinding::new("down", Down, multi),
        KeyBinding::new("shift-up", SelectUp, multi),
        KeyBinding::new("shift-down", SelectDown, multi),
        KeyBinding::new("ctrl-home", DocStart, multi),
        KeyBinding::new("ctrl-end", DocEnd, multi),
        KeyBinding::new("ctrl-shift-home", SelectDocStart, multi),
        KeyBinding::new("ctrl-shift-end", SelectDocEnd, multi),
    ]);
}

pub enum InputEvent {
    Changed,
}

/// Where the text was last drawn: each line with the byte offset it starts
/// at, and the rows they take (a wrapped line takes several).
struct Layout {
    lines: Vec<(usize, WrappedLine)>,
    rows: Vec<Row>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
}

/// One drawn row: a whole line, or the part of a wrapped line on that row.
struct Row {
    /// Index into [`Layout::lines`].
    line: usize,
    /// Byte range in the text.
    start: usize,
    end: usize,
    /// Where the row starts in the unwrapped line.
    x0: Pixels,
}

/// The rows of each line (`start` is the line's offset in the text).
fn rows_of(lines: &[(usize, WrappedLine)]) -> Vec<Row> {
    let mut rows = Vec::new();
    for (i, (start, line)) in lines.iter().enumerate() {
        let layout = &line.unwrapped_layout;
        let ends =
            line.wrap_boundaries().iter().map(|b| layout.runs[b.run_ix].glyphs[b.glyph_ix].index).chain([line.len()]);
        let mut from = 0;
        for end in ends {
            rows.push(Row { line: i, start: start + from, end: start + end, x0: layout.x_for_index(from) });
            from = end;
        }
    }
    rows
}

pub struct TextInput {
    text: String,
    selection: Range<usize>,
    /// True when the cursor is at `selection.start`.
    reversed: bool,
    marked: Option<Range<usize>>,
    placeholder: SharedString,
    focus_handle: FocusHandle,
    /// The most lines shown at once; 1 for a single-line field.
    max_lines: usize,
    scroll_x: Pixels,
    scroll_y: Pixels,
    /// The x Up/Down aim for, kept while moving through shorter lines.
    goal_x: Option<Pixels>,
    layout: Option<Layout>,
    selecting: bool,
    /// A field for a secret: drawn as `*`s and never copied to the clipboard.
    masked: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            text: String::new(),
            selection: 0..0,
            reversed: false,
            marked: None,
            placeholder: placeholder.into(),
            focus_handle: cx.focus_handle(),
            max_lines: 1,
            scroll_x: px(0.),
            scroll_y: px(0.),
            goal_x: None,
            layout: None,
            selecting: false,
            masked: false,
        }
    }

    /// A one-line field for a secret such as an API key: each character is
    /// drawn as `*`, and Copy and Cut do nothing.
    pub fn masked(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self { masked: true, ..Self::new(placeholder, cx) }
    }

    /// The text as drawn. A masked field shows one `*` per byte, so every
    /// offset into the text is also an offset into what is drawn.
    pub(crate) fn shown(&self) -> std::borrow::Cow<'_, str> {
        if self.masked { "*".repeat(self.text.len()).into() } else { self.text.as_str().into() }
    }

    /// A box for several lines: Enter starts a new line, and the box grows
    /// with the text up to `max_lines` lines, then scrolls.
    pub fn multiline(placeholder: impl Into<SharedString>, max_lines: usize, cx: &mut Context<Self>) -> Self {
        Self { max_lines: max_lines.max(2), ..Self::new(placeholder, cx) }
    }

    pub fn is_multiline(&self) -> bool {
        self.max_lines > 1
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>) {
        self.placeholder = placeholder.into();
    }

    /// Replaces the whole text and selects it (like seeding a search box).
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = self.clean(text);
        if text != self.text {
            self.text = text;
            cx.emit(InputEvent::Changed);
        }
        self.selection = 0..self.text.len();
        self.reversed = false;
        self.marked = None;
        cx.notify();
    }

    /// Selects a byte range (clamped to char boundaries).
    pub fn select_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let clamp = |mut i: usize| {
            i = i.min(self.text.len());
            while !self.text.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        self.selection = clamp(range.start)..clamp(range.end);
        self.reversed = false;
        cx.notify();
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        self.selection = 0..self.text.len();
        self.reversed = false;
        cx.notify();
    }

    /// The selected byte range and whether the cursor is at its start (tests).
    #[cfg(test)]
    pub fn selection_for_test(&self) -> (Range<usize>, bool) {
        (self.selection.clone(), self.reversed)
    }

    fn clean(&self, text: &str) -> String {
        if self.is_multiline() { multi_line(text) } else { single_line(text) }
    }

    fn cursor(&self) -> usize {
        if self.reversed { self.selection.start } else { self.selection.end }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selection = offset..offset;
        self.reversed = false;
        self.goal_x = None;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.reversed {
            self.selection.start = offset;
        } else {
            self.selection.end = offset;
        }
        if self.selection.start > self.selection.end {
            self.selection = self.selection.end..self.selection.start;
            self.reversed = !self.reversed;
        }
        self.goal_x = None;
        cx.notify();
    }

    fn prev_boundary(&self, offset: usize) -> usize {
        self.text[..offset].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text[offset..].chars().next().map_or(self.text.len(), |c| offset + c.len_utf8())
    }

    fn word_left(&self, offset: usize) -> usize {
        let before: Vec<(usize, char)> = self.text[..offset].char_indices().collect();
        let mut i = before.len();
        while i > 0 && !is_word(before[i - 1].1) {
            i -= 1;
        }
        while i > 0 && is_word(before[i - 1].1) {
            i -= 1;
        }
        before.get(i).map_or(offset, |(b, _)| *b).min(offset)
    }

    fn word_right(&self, offset: usize) -> usize {
        let mut it = self.text[offset..].char_indices().peekable();
        while it.peek().is_some_and(|(_, c)| !is_word(*c)) {
            it.next();
        }
        while it.peek().is_some_and(|(_, c)| is_word(*c)) {
            it.next();
        }
        it.peek().map_or(self.text.len(), |(i, _)| offset + i)
    }

    // ------------------------------------------------------------ lines

    /// Start of the line `offset` is on.
    fn line_start(&self, offset: usize) -> usize {
        self.text[..offset].rfind('\n').map_or(0, |i| i + 1)
    }

    /// End of the line `offset` is on (before its newline).
    fn line_end(&self, offset: usize) -> usize {
        self.text[offset..].find('\n').map_or(self.text.len(), |i| offset + i)
    }

    fn line_count(&self) -> usize {
        self.text.matches('\n').count() + 1
    }

    fn row_of(&self, offset: usize) -> usize {
        self.text[..offset].matches('\n').count()
    }

    /// The start of each line.
    fn line_starts(&self) -> Vec<usize> {
        std::iter::once(0).chain(self.text.match_indices('\n').map(|(i, _)| i + 1)).collect()
    }

    /// The drawn layout, when it matches the text (not the placeholder).
    fn drawn(&self) -> Option<&Layout> {
        self.layout.as_ref().filter(|l| !self.text.is_empty() && l.lines.len() == self.line_count())
    }

    /// The row `offset` is drawn on (a wrapped line has several). At a wrap
    /// point, the start of the next row. Before the first draw: the line.
    fn visual_row(&self, offset: usize) -> usize {
        match self.drawn() {
            Some(l) => l.rows.iter().rposition(|r| r.start <= offset).unwrap_or(0),
            None => self.row_of(offset),
        }
    }

    fn visual_row_count(&self) -> usize {
        self.drawn().map_or_else(|| self.line_count(), |l| l.rows.len())
    }

    /// Horizontal position of `offset` within its row, as last drawn. Before
    /// the first draw, a rough guess from the character count.
    fn x_for_offset(&self, offset: usize) -> Pixels {
        match self.drawn() {
            Some(l) => {
                let row = &l.rows[self.visual_row(offset)];
                let (start, line) = &l.lines[row.line];
                line.unwrapped_layout.x_for_index(offset - start) - row.x0
            }
            None => px(8. * self.text[self.line_start(offset)..offset].chars().count() as f32),
        }
    }

    /// The offset on visual row `row` closest to `x`.
    fn offset_for_row_x(&self, row: usize, x: Pixels) -> usize {
        let mut i = match self.drawn() {
            Some(l) => {
                let r = &l.rows[row.min(l.rows.len() - 1)];
                let (start, line) = &l.lines[r.line];
                let i = (start + line.unwrapped_layout.closest_index_for_x(x + r.x0)).clamp(r.start, r.end);
                // The end of a wrapped row is the start of the next one; stay on this row.
                if i == r.end && r.end < self.line_end(r.start) { self.prev_boundary(r.end).max(r.start) } else { i }
            }
            None => {
                let starts = self.line_starts();
                let start = starts[row.min(starts.len() - 1)];
                let end = self.line_end(start);
                let chars = (f32::from(x) / 8.).round().max(0.) as usize;
                self.text[start..end].char_indices().nth(chars).map_or(end, |(i, _)| start + i)
            }
        };
        i = i.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    /// The offset one row up (`-1`) or down (`1`) from the cursor, and the x
    /// to keep aiming for. Past the first or last row: the very start or end.
    fn vertical_target(&self, dir: isize) -> (usize, Pixels) {
        let cursor = self.cursor();
        let goal = self.goal_x.unwrap_or_else(|| self.x_for_offset(cursor));
        let target = match self.visual_row(cursor).checked_add_signed(dir) {
            None => 0,
            Some(r) if r >= self.visual_row_count() => self.text.len(),
            Some(r) => self.offset_for_row_x(r, goal),
        };
        (target, goal)
    }

    fn replace(&mut self, range: Range<usize>, new: &str, cx: &mut Context<Self>) {
        let new = self.clean(new);
        self.text.replace_range(range.clone(), &new);
        let cursor = range.start + new.len();
        self.selection = cursor..cursor;
        self.reversed = false;
        self.marked = None;
        self.goal_x = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    // ------------------------------------------------------------ actions

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.select_to(self.prev_boundary(self.cursor()), cx);
        }
        self.replace(self.selection.clone(), "", cx);
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.select_to(self.next_boundary(self.cursor()), cx);
        }
        self.replace(self.selection.clone(), "", cx);
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.select_to(self.word_left(self.cursor()), cx);
        }
        self.replace(self.selection.clone(), "", cx);
    }
    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selection.is_empty() { self.prev_boundary(self.cursor()) } else { self.selection.start };
        self.move_to(to, cx);
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let to = if self.selection.is_empty() { self.next_boundary(self.cursor()) } else { self.selection.end };
        self.move_to(to, cx);
    }
    fn word_left_action(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_left(self.cursor()), cx);
    }
    fn word_right_action(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_right(self.cursor()), cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(self.cursor()), cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_end(self.cursor()), cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.prev_boundary(self.cursor()), cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor()), cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_left(self.cursor()), cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_right(self.cursor()), cx);
    }
    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_start(self.cursor()), cx);
    }
    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.line_end(self.cursor()), cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(cx);
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selection.clone()].to_string()));
        }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.selection.clone()].to_string()));
            self.replace(self.selection.clone(), "", cx);
        }
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.replace(self.selection.clone(), &text, cx);
        }
    }
    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        self.replace(self.selection.clone(), "\n", cx);
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        let (to, goal) = self.vertical_target(-1);
        self.move_to(to, cx);
        self.goal_x = Some(goal);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        let (to, goal) = self.vertical_target(1);
        self.move_to(to, cx);
        self.goal_x = Some(goal);
    }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        let (to, goal) = self.vertical_target(-1);
        self.select_to(to, cx);
        self.goal_x = Some(goal);
    }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        let (to, goal) = self.vertical_target(1);
        self.select_to(to, cx);
        self.goal_x = Some(goal);
    }
    fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }
    fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), cx);
    }
    fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, cx);
    }
    fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.text.len(), cx);
    }

    // ------------------------------------------------------------ mouse

    fn index_for_point(&self, p: Point<Pixels>) -> usize {
        let Some(layout) = &self.layout else { return 0 };
        if self.text.is_empty() {
            return 0;
        }
        let y = f32::from(p.y - layout.bounds.top() + self.scroll_y);
        let row = if y < 0. { 0 } else { (y / f32::from(layout.line_height)).floor() as usize };
        self.offset_for_row_x(row, p.x - layout.bounds.left() + self.scroll_x)
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        let ix = self.index_for_point(ev.position);
        if ev.click_count >= 2 {
            self.select_all_text(cx);
            return;
        }
        self.selecting = true;
        if ev.modifiers.shift {
            self.select_to(ix, cx);
        } else {
            self.move_to(ix, cx);
        }
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && ev.dragging() {
            self.select_to(self.index_for_point(ev.position), cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    // ------------------------------------------------------------ utf-16

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset].encode_utf16().count()
    }

    fn offset_from_utf16(&self, units: usize) -> usize {
        let mut count = 0;
        for (i, ch) in self.text.char_indices() {
            if count >= units {
                return i;
            }
            count += ch.len_utf16();
        }
        self.text.len()
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }
}

/// A single-line field: newlines and tabs from pastes become spaces.
fn single_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ")
}

/// A multi-line box keeps newlines (as `\n`); tabs become spaces.
fn multi_line(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").replace('\t', " ")
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        adjusted.replace(self.range_to_utf16(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.range_to_utf16(&self.selection), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.range_from_utf16(&r))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.selection.clone());
        self.replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .map(|r| self.range_from_utf16(&r))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.selection.clone());
        let text = self.clean(text);
        self.text.replace_range(range.clone(), &text);
        self.marked = (!text.is_empty()).then(|| range.start..range.start + text.len());
        let cursor = range.start + text.len();
        self.selection = match new_selected_range_utf16 {
            Some(sel) => {
                let base = self.offset_to_utf16(range.start);
                self.offset_from_utf16(base + sel.start)..self.offset_from_utf16(base + sel.end)
            }
            None => cursor..cursor,
        };
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let row = self.visual_row(range.start);
        let top = layout.bounds.top() + layout.line_height * row as f32 - self.scroll_y;
        let x = |i: usize| layout.bounds.left() + self.x_for_offset(i) - self.scroll_x;
        let end_x = if self.visual_row(range.end) == row { x(range.end) } else { x(range.start) };
        Some(Bounds::from_corners(point(x(range.start), top), point(end_x, top + layout.line_height)))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.offset_to_utf16(self.index_for_point(p)))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let focused = self.focus_handle.is_focused(window);
        let mut key_context = KeyContext::new_with_defaults();
        key_context.add("TextInput");
        if self.is_multiline() {
            key_context.add("multiline");
        }
        div()
            .id(ElementId::from(("text-input", cx.entity_id())))
            .key_context(key_context)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left_action))
            .on_action(cx.listener(Self::word_right_action))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .flex()
            .when(self.is_multiline(), |d| d.items_start().py(px(3.5)))
            .when(!self.is_multiline(), |d| d.items_center().h(px(26.)))
            .px_2()
            .min_w_0()
            .rounded_md()
            .bg(c(ui.background))
            .border_1()
            .border_color(c(if focused { ui.accent } else { ui.border }))
            .child(TextInputElement { input: cx.entity() })
    }
}

// ----------------------------------------------------------------- element

struct TextInputElement {
    input: Entity<TextInput>,
}

pub struct InputPrepaint {
    /// Each line and where its first row is drawn.
    lines: Vec<(WrappedLine, Point<Pixels>)>,
    selection: Vec<PaintQuad>,
    marked: Option<PaintQuad>,
    cursor: Option<PaintQuad>,
    line_height: Pixels,
}

impl IntoElement for TextInputElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

/// Shapes each line of `text` (one run of `color`), wrapped at `wrap` if given.
fn shape_lines(
    text: &str,
    starts: &[usize],
    font: &gpui::Font,
    font_size: Pixels,
    color: gpui::Hsla,
    wrap: Option<Pixels>,
    window: &Window,
) -> Vec<(usize, WrappedLine)> {
    starts
        .iter()
        .map(|&start| {
            let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
            let line = &text[start..end];
            let run = TextRun {
                len: line.len(),
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_text(SharedString::from(line.to_string()), font_size, &[run], wrap, None)
                .ok()
                .and_then(|l| l.into_iter().next())
                .unwrap_or_default();
            (start, shaped)
        })
        .collect()
}

impl Element for TextInputElement {
    type RequestLayoutState = ();
    type PrepaintState = InputPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let settings = cx.settings();
        let font = gpui::font(SharedString::from(settings.editor.font_family.clone()));
        let font_size = px(settings.workbench.ui_font_size);
        let line_height = px(settings.workbench.ui_font_size * 1.45);
        let input = self.input.read(cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !input.is_multiline() {
            style.size.height = line_height.into();
            return (window.request_layout(style, [], cx), ());
        }
        // As tall as the wrapped text, up to `max_lines` rows.
        let (text, starts, max_lines) = (input.text.clone(), input.line_starts(), input.max_lines);
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known
                .width
                .or(match available.width {
                    gpui::AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                })
                .filter(|w| *w > px(0.));
            let rows = if text.is_empty() {
                1
            } else {
                let lines = shape_lines(&text, &starts, &font, font_size, gpui::black(), width, window);
                lines.iter().map(|(_, l)| l.wrap_boundaries().len() + 1).sum()
            };
            size(width.unwrap_or(px(0.)), line_height * rows.clamp(1, max_lines) as f32)
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> InputPrepaint {
        let theme = cx.theme();
        let (ui, editor_colors) = (theme.ui.clone(), theme.editor.clone());
        let settings = cx.settings();
        let font = gpui::font(SharedString::from(settings.editor.font_family.clone()));
        let font_size = px(settings.workbench.ui_font_size);
        let line_height = px(settings.workbench.ui_font_size * 1.45);
        let focused = self.input.read(cx).focus_handle.is_focused(window);

        self.input.update(cx, |input, _| {
            let has_text = !input.text.is_empty();
            let wrap = input.is_multiline().then_some(bounds.size.width).filter(|w| *w > px(0.));
            let lines = if has_text {
                shape_lines(&input.shown(), &input.line_starts(), &font, font_size, c(ui.text).into(), wrap, window)
            } else {
                let placeholder = input.placeholder.to_string();
                shape_lines(&placeholder, &[0], &font, font_size, c(ui.text_muted).into(), wrap, window)
            };
            let rows = rows_of(&lines);
            // Rows by line, for drawing each line at its first row.
            let first_row: Vec<usize> =
                (0..lines.len()).map(|i| rows.iter().position(|r| r.line == i).unwrap_or(0)).collect();
            let row_count = rows.len();
            input.layout = Some(Layout { lines: lines.clone(), rows, bounds, line_height });

            // Keep the cursor visible inside the field. Multi-line text wraps
            // instead of scrolling sideways.
            let cursor = input.cursor();
            let cursor_x = if has_text { input.x_for_offset(cursor) } else { px(0.) };
            let width = bounds.size.width;
            if input.is_multiline() || lines.iter().all(|(_, l)| l.unwrapped_layout.width < width) {
                input.scroll_x = px(0.);
            } else if cursor_x - input.scroll_x > width - px(2.) {
                input.scroll_x = cursor_x - width + px(2.);
            } else if cursor_x < input.scroll_x {
                input.scroll_x = cursor_x;
            }
            let cursor_row = if has_text { input.visual_row(cursor) } else { 0 };
            let cursor_top = line_height * cursor_row as f32;
            let height = bounds.size.height;
            if cursor_top + line_height - input.scroll_y > height {
                input.scroll_y = cursor_top + line_height - height;
            } else if cursor_top < input.scroll_y {
                input.scroll_y = cursor_top;
            }
            input.scroll_y = input.scroll_y.min((line_height * row_count as f32 - height).max(px(0.)));

            let left = bounds.left() - input.scroll_x;
            let top_of = |row: usize| bounds.top() + line_height * row as f32 - input.scroll_y;

            // Selection: a band on every row it touches; a selected newline
            // shows as a little extra width past the line's end.
            let mut selection = Vec::new();
            if has_text && !input.selection.is_empty() {
                let layout = input.layout.as_ref().expect("set above");
                for (i, row) in layout.rows.iter().enumerate() {
                    let (a, b) = (input.selection.start.max(row.start), input.selection.end.min(row.end));
                    let line_end = row.end == input.line_end(row.start);
                    let past_end = line_end && input.selection.end > row.end && input.selection.start <= row.end;
                    if a > b || (a == b && !past_end) {
                        continue;
                    }
                    let (start, line) = &layout.lines[row.line];
                    let x = |o: usize| left + line.unwrapped_layout.x_for_index(o - start) - row.x0;
                    let x1 = x(b) + if past_end { px(6.) } else { px(0.) };
                    selection.push(fill(
                        Bounds::from_corners(point(x(a), top_of(i)), point(x1, top_of(i) + line_height)),
                        c(editor_colors.selection),
                    ));
                }
            }
            let marked = input.marked.clone().filter(|_| has_text).map(|m| {
                let base = top_of(input.visual_row(m.start)) + line_height;
                let end = m.end.min(input.line_end(m.start));
                let end_x = if input.visual_row(end) == input.visual_row(m.start) {
                    input.x_for_offset(end)
                } else {
                    input.x_for_offset(m.start)
                };
                fill(
                    Bounds::from_corners(
                        point(left + input.x_for_offset(m.start), base - px(2.)),
                        point(left + end_x, base - px(0.5)),
                    ),
                    c(editor_colors.cursor),
                )
            });
            let cursor = focused.then(|| {
                fill(
                    Bounds::new(
                        point(left + cursor_x, top_of(cursor_row) + px(3.)),
                        size(px(1.5), line_height - px(6.)),
                    ),
                    c(editor_colors.cursor),
                )
            });
            let lines =
                lines.into_iter().enumerate().map(|(i, (_, line))| (line, point(left, top_of(first_row[i])))).collect();
            InputPrepaint { lines, selection, marked, cursor, line_height }
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut InputPrepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in p.selection.drain(..) {
                window.paint_quad(q);
            }
            for (line, origin) in &p.lines {
                let rows = line.wrap_boundaries().len() + 1;
                if origin.y + p.line_height * rows as f32 >= bounds.top() && origin.y <= bounds.bottom() {
                    line.paint(*origin, p.line_height, gpui::TextAlign::Left, None, window, cx).ok();
                }
            }
            if let Some(q) = p.marked.take() {
                window.paint_quad(q);
            }
            if let Some(q) = p.cursor.take() {
                window.paint_quad(q);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{multi_line, single_line};

    #[test]
    fn pasted_newlines_become_spaces() {
        assert_eq!(single_line("a\r\nb\nc\td"), "a b c d");
    }

    #[test]
    fn multi_line_keeps_newlines_as_lf() {
        assert_eq!(multi_line("a\r\nb\rc\nd\te"), "a\nb\nc\nd e");
    }
}
