//! The code editor view. All editing logic lives in `ember_text::EditorState`;
//! this module maps input to it and paints the visible part of the buffer.

use crate::actions::*;
use crate::theme::{ActiveTheme, c};
use ember_core::language::{Language, PLAIN_TEXT, language_for_path};
use ember_i18n::{t, tf};
use ember_text::{Buffer, EditorState, Movement, Selection, SelectionSet};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, Render, ScrollWheelEvent, ShapedLine, SharedString, Style, Task, TextRun,
    UTF16Selection, Window, div, fill, point, prelude::*, px, relative, size,
};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod conflicts;
mod lsp;
pub mod snippet;
pub use conflicts::{AcceptBothChanges, AcceptCurrentChange, AcceptIncomingChange, NextConflict, PreviousConflict};
pub use lsp::{
    CompletionAccept, CompletionDismiss, CompletionEntry, CompletionNext, CompletionPrev, DiagnosticMark,
    FindReferences, FormatDocument, GoToDefinition, InlayHint, QuickFix, RenameSymbol, SemanticSpan, Severity,
    SignatureDismiss, TriggerCompletion, TriggerParameterHints, strip_snippet,
};

/// How a breakpoint is drawn in the gutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakpointMark {
    Plain,
    /// Has a condition or hit count.
    Conditional,
    /// A logpoint: prints instead of stopping.
    Log,
}

pub enum EditorEvent {
    /// Save was asked for with format on save on: format, then `write_now`.
    FormatAndSave,
    Saved(PathBuf),
    Error(String),
    /// The buffer's contents changed (typing, undo, replace…).
    Edited,
    /// Language features requested at a char offset.
    Hover(usize),
    GoToDefinition(usize),
    Complete(usize),
    Format,
    References(usize),
    /// Rename the symbol at this offset (the workspace asks for the new name).
    Rename(usize),
    /// Code actions for the current selection.
    CodeActions,
    SignatureHelp(usize),
    /// The cursor moved to another line, or the text changed (0-based line).
    CursorMoved(usize),
    /// Add or remove a breakpoint on this (0-based) line.
    ToggleBreakpoint(usize),
    /// Add a breakpoint on this (0-based) line if needed and edit its condition.
    EditBreakpoint(usize),
    /// An edit moved breakpoints: (old line, new line), 0-based.
    BreakpointsMoved(Vec<(usize, usize)>),
}

/// Scroll position shared by editors that scroll together (the two sides of
/// a side-by-side diff); see [`Editor::link_scroll`].
pub type ScrollLink = std::rc::Rc<std::cell::RefCell<SharedScroll>>;

#[derive(Default)]
pub struct SharedScroll {
    scroll: Point<f32>,
    /// Goes up on every change.
    seq: u64,
    /// The linked editors, redrawn when one of them scrolls.
    members: Vec<gpui::EntityId>,
}

/// A generated inline diff shown in a read-only editor.
struct DiffDecor {
    /// The file it compares, and the tab title.
    of: PathBuf,
    title: String,
    kinds: Vec<ember_git::RowKind>,
    /// Gutter text per line: old and new line numbers and a +/- sign.
    gutter: Vec<String>,
}

impl EventEmitter<EditorEvent> for Editor {}

pub struct Editor {
    pub state: EditorState,
    path: Option<PathBuf>,
    language: Language,
    focus_handle: FocusHandle,
    scroll: Point<f32>,
    /// Shared with another editor that scrolls along (the counter last seen),
    /// and the scroll position after the last layout.
    scroll_link: Option<(ScrollLink, u64)>,
    laid_out_scroll: Point<f32>,
    marked_range: Option<Range<usize>>,
    layout: Option<LayoutSnapshot>,
    selecting: bool,
    autoscroll: bool,
    saving: bool,
    last_version: u64,
    /// Search results to highlight (sorted char ranges) and the current one.
    search_matches: Vec<Range<usize>>,
    active_match: Option<usize>,
    /// Cursor blink: visible phase, generation (restarts on input), the
    /// running timer, and whether the editor had focus at the last paint.
    blink_visible: bool,
    blink_epoch: usize,
    blink_task: Option<Task<()>>,
    painted_focused: bool,
    /// Parse tree for highlighting (None for languages without a grammar),
    /// and the buffer version it was last brought up to date with.
    syntax: Option<ember_syntax::Syntax>,
    syntax_version: u64,
    /// Committed text for the change markers in the gutter, and the hunks
    /// computed for a given buffer version.
    diff_base: Option<std::sync::Arc<String>>,
    hunks: Option<(u64, Vec<ember_git::Hunk>)>,
    diagnostics: Vec<DiagnosticMark>,
    /// Highlighting from the language server, sorted by position.
    semantic: Vec<SemanticSpan>,
    /// Hints drawn inside the text, sorted by position; they follow edits
    /// until the server sends new ones.
    inlay_hints: Vec<InlayHint>,
    hover: Option<lsp::Hover>,
    hover_pos: Option<usize>,
    hover_task: Option<Task<()>>,
    completion: Option<lsp::CompletionMenu>,
    /// Characters after which the language server wants to offer completions.
    completion_triggers: Vec<String>,
    signature: Option<lsp::SignatureView>,
    signature_triggers: Vec<String>,
    diff: Option<DiffDecor>,
    /// Faded text after the end of a line (inline blame): line, text.
    annotation: Option<(usize, String)>,
    /// Merge conflicts in the text and the buffer version they were found in.
    conflicts: Option<(u64, std::rc::Rc<Vec<ember_git::Conflict>>)>,
    /// Cursor line and buffer version last reported with `CursorMoved`.
    cursor_reported: (usize, u64),
    /// Breakpoint lines and the line execution is stopped on (0-based).
    breakpoints: Vec<(usize, BreakpointMark)>,
    /// Where each breakpoint's line starts (a char position), kept up to
    /// date through edits so breakpoints move with their code.
    breakpoint_anchors: Vec<usize>,
    exec_line: Option<usize>,
    /// Scrollbar drag in progress: how far below the thumb's top it was grabbed.
    scrollbar_grab: Option<f32>,
    /// The drag above is on the minimap slider rather than the scrollbar.
    drag_minimap: bool,
    minimap_cache: Option<MinimapCache>,
    caret: CaretAnim,
    /// Tab stops of the snippet just inserted, while the cursor stays in them.
    snippet: Option<snippet::Session>,
    /// Every view of this document, this one included (empty until split).
    peers: std::rc::Rc<std::cell::RefCell<Vec<gpui::WeakEntity<Editor>>>>,
}

/// Half-period of the cursor blink.
const BLINK_INTERVAL: Duration = Duration::from_millis(530);

/// How long the caret takes to glide to a new position.
const CARET_GLIDE: Duration = Duration::from_millis(90);

/// Width of the scrollbar track (and overview ruler) at the right edge.
const SCROLLBAR_W: f32 = 14.;

/// Smooth caret: the position it is heading to (document coordinates), where
/// the glide started, when, and the buffer version at the last frame — a
/// move caused by typing has a new version and jumps without gliding.
#[derive(Default)]
struct CaretAnim {
    target: Option<Point<f32>>,
    from: Point<f32>,
    start: Option<Instant>,
    version: u64,
}

impl CaretAnim {
    fn at(&self, now: Instant) -> Option<Point<f32>> {
        let target = self.target?;
        let Some(start) = self.start else { return Some(target) };
        let t = now.duration_since(start).as_secs_f32() / CARET_GLIDE.as_secs_f32();
        if t >= 1. {
            return Some(target);
        }
        let e = 1. - (1. - t).powi(3);
        Some(point(self.from.x + (target.x - self.from.x) * e, self.from.y + (target.y - self.from.y) * e))
    }

    /// Where to draw the caret heading for `target`, and whether it is still
    /// moving (so another frame is needed).
    fn step(&mut self, target: Point<f32>, version: u64, max_jump: f32, now: Instant) -> (Point<f32>, bool) {
        if self.target != Some(target) {
            let current = self.at(now);
            let glide = version == self.version && current.is_some_and(|c| (c.y - target.y).abs() <= max_jump);
            self.from = if glide { current.unwrap_or(target) } else { target };
            self.start = glide.then_some(now);
            self.target = Some(target);
        }
        self.version = version;
        let moving = self.start.is_some_and(|s| now.duration_since(s) < CARET_GLIDE);
        (self.at(now).unwrap_or(target), moving)
    }

    fn reset(&mut self) {
        self.target = None;
        self.start = None;
    }
}

/// Minimap: width, height of one line, width of one character.
const MINIMAP_W: f32 = 96.;
const MINIMAP_LINE_H: f32 = 3.;
const MINIMAP_CHAR_W: f32 = 1.;

#[derive(Clone)]
struct MinimapGeometry {
    bounds: Bounds<Pixels>,
    slider: Bounds<Pixels>,
    /// Slider travel in pixels when the file has more lines than fit (the
    /// minimap then scrolls in proportion); None when every line fits.
    room: Option<f32>,
    max_scroll: f32,
    line_height: f32,
}

/// Minimap blocks for a range of lines: (row, column, length, colour). Kept
/// until the text, the range or the theme changes.
struct MinimapCache {
    key: (u64, usize, usize, String),
    blocks: Vec<(usize, usize, usize, gpui::Hsla)>,
}

/// One block per run of non-blank characters of the same colour.
#[allow(clippy::too_many_arguments)]
fn minimap_blocks(
    buffer: &Buffer,
    syntax: Option<&ember_syntax::Syntax>,
    first: usize,
    count: usize,
    tab: usize,
    max_cols: usize,
    theme: &ember_theme::Theme,
    font: &gpui::Font,
) -> Vec<(usize, usize, usize, gpui::Hsla)> {
    let rope = buffer.rope();
    let end = (first + count).min(buffer.len_lines());
    let spans =
        syntax.map(|s| s.highlights(rope, rope.line_to_byte(first)..rope.line_to_byte(end))).unwrap_or_default();
    let mut next = 0;
    let mut cache = HashMap::new();
    let mut out = Vec::new();
    for (row, line) in (first..end).enumerate() {
        // Only the part that can be seen matters.
        let src: String = buffer.line(line).chars().take(max_cols).collect();
        let (txt, map) = display_text(&src, tab);
        let mut no_brackets = 0;
        let mut highlight = Highlight {
            spans: &spans,
            next: &mut next,
            theme,
            cache: &mut cache,
            font,
            brackets: &[],
            next_bracket: &mut no_brackets,
        };
        let runs = highlight.runs(&src, &map, rope.line_to_byte(line), theme.editor.text);
        let (mut pos, mut col) = (0, 0);
        for run in runs {
            let color = gpui::Hsla { a: run.color.a * 0.7, ..run.color };
            let mut start = None;
            for ch in txt[pos..pos + run.len].chars() {
                if ch.is_whitespace() {
                    if let Some(s) = start.take() {
                        out.push((row, s, col - s, color));
                    }
                } else if start.is_none() {
                    start = Some(col);
                }
                col += 1;
            }
            if let Some(s) = start {
                out.push((row, s, col - s, color));
            }
            pos += run.len;
        }
    }
    out
}

#[derive(Clone)]
struct ScrollbarGeometry {
    track: Bounds<Pixels>,
    thumb: Bounds<Pixels>,
    max_scroll: f32,
}

/// One visual row: a whole line, or one piece of a soft-wrapped line.
struct DisplayLine {
    line: usize,
    /// Visual row index in the document, and its top on screen.
    row: usize,
    y: Pixels,
    /// Char columns of the line this row shows: `start..end`.
    start: usize,
    end: usize,
    /// The line's last row (it may extend past `end` with the newline).
    last: bool,
    /// Rows after the first of a wrapped line are shifted right by this.
    indent: Pixels,
    shaped: ShapedLine,
    /// Byte offset in the row's display text for each char column from
    /// `start` (len = end - start + 1).
    char_to_byte: Vec<usize>,
}

struct LayoutSnapshot {
    bounds: Bounds<Pixels>,
    /// Where the gutter ends and the text begins.
    gutter_right: Pixels,
    scrollbar: Option<ScrollbarGeometry>,
    minimap: Option<MinimapGeometry>,
    text_x: Pixels,
    line_height: Pixels,
    lines: Vec<DisplayLine>,
    /// The merge conflict actions: where, which conflict, what they keep.
    lenses: Vec<(Bounds<Pixels>, usize, ember_git::Resolution)>,
}

/// Expands tabs to spaces for display, keeping a char → byte map.
fn display_text(line: &str, tab: usize) -> (String, Vec<usize>) {
    let tab = tab.max(1);
    let mut out = String::with_capacity(line.len());
    let mut map = Vec::with_capacity(line.len() + 1);
    let mut col = 0;
    for ch in line.chars() {
        map.push(out.len());
        if ch == '\t' {
            let n = tab - col % tab;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    map.push(out.len());
    (out, map)
}

impl DisplayLine {
    /// A row showing a whole line.
    fn whole(line: usize, shaped: ShapedLine, char_to_byte: Vec<usize>) -> Self {
        let end = char_to_byte.len().saturating_sub(1);
        Self { line, row: line, y: px(0.), start: 0, end, last: true, indent: px(0.), shaped, char_to_byte }
    }

    fn x_for_col(&self, col: usize) -> Pixels {
        let local = col.saturating_sub(self.start);
        let byte = self.char_to_byte.get(local).copied().unwrap_or_else(|| *self.char_to_byte.last().unwrap_or(&0));
        self.indent + self.shaped.x_for_index(byte)
    }

    fn col_for_x(&self, x: Pixels) -> usize {
        let byte = self.shaped.closest_index_for_x(x - self.indent);
        self.start + self.char_to_byte.partition_point(|&b| b < byte).min(self.char_to_byte.len() - 1)
    }

    /// Whether the cursor at `col` is drawn on this row (a column at a wrap
    /// point belongs to the row below).
    fn contains(&self, col: usize) -> bool {
        col >= self.start && (col < self.end || (self.last && col == self.end))
    }

    /// Horizontal extent on this row of the columns `from..to` of its line
    /// (None: from the row start / to the row end). `eol` widens a range
    /// that runs on past the end of the line.
    fn span(&self, from: Option<usize>, to: Option<usize>, eol: Pixels) -> Option<(Pixels, Pixels)> {
        let a = from.map_or(self.start, |c| c.max(self.start));
        if a > self.end || (a == self.end && !self.last && from.is_some()) || to.is_some_and(|c| c < self.start) {
            return None;
        }
        let b = to.map_or(self.end, |c| c.min(self.end));
        let x1 = self.x_for_col(a);
        let mut x2 = self.x_for_col(b);
        if to.is_none() && self.last {
            x2 += eol;
        }
        (x2 > x1).then_some((x1, x2))
    }
}

/// A line being split into visual rows: its display text, char → byte map,
/// highlight runs and the indent of its continuation rows.
struct RowSource {
    line: usize,
    txt: String,
    map: Vec<usize>,
    runs: Vec<TextRun>,
    indent: Pixels,
}

/// `base` with `top` laid over it: both sorted and non-overlapping; where
/// they overlap, `top` wins and `base` spans are cut around it.
fn overlay_spans(base: Vec<ember_syntax::Span>, top: &[ember_syntax::Span]) -> Vec<ember_syntax::Span> {
    if top.is_empty() {
        return base;
    }
    let mut out: Vec<ember_syntax::Span> = Vec::with_capacity(base.len() + top.len());
    // The first top span that may still overlap a base span (both are sorted).
    let mut first = 0;
    for b in base {
        while first < top.len() && top[first].range.end <= b.range.start {
            first += 1;
        }
        let mut cur = b.range.start;
        for t in top[first..].iter().take_while(|t| t.range.start < b.range.end) {
            if t.range.start > cur {
                out.push(ember_syntax::Span { range: cur..t.range.start, name: b.name });
            }
            cur = cur.max(t.range.end);
        }
        if cur < b.range.end {
            out.push(ember_syntax::Span { range: cur..b.range.end, name: b.name });
        }
    }
    out.extend(top.iter().cloned());
    out.sort_by_key(|s| s.range.start);
    out
}

/// Inserts inlay hints into a line's display text. `hints` are (char
/// column, text), sorted by column; each is drawn with `style`. Columns at
/// and after a hint move past it, so the cursor and selections skip it.
fn insert_hints(
    txt: &mut String,
    map: &mut [usize],
    runs: &mut Vec<TextRun>,
    hints: &[(usize, &str)],
    style: &TextRun,
) {
    for &(col, text) in hints.iter().rev() {
        let col = col.min(map.len() - 1);
        let at = map[col];
        txt.insert_str(at, text);
        for b in &mut map[col..] {
            *b += text.len();
        }
        let mut run = style.clone();
        run.len = text.len();
        insert_run(runs, at, run);
    }
}

/// Puts `run` at byte `at` of a line's runs, splitting the run there.
fn insert_run(runs: &mut Vec<TextRun>, at: usize, run: TextRun) {
    let mut pos = 0;
    for i in 0..runs.len() {
        let len = runs[i].len;
        if at == pos {
            runs.insert(i, run);
            return;
        }
        if at < pos + len {
            let mut tail = runs[i].clone();
            tail.len = pos + len - at;
            runs[i].len = at - pos;
            runs.insert(i + 1, run);
            runs.insert(i + 2, tail);
            return;
        }
        pos += len;
    }
    runs.push(run);
}

/// Text runs for the display bytes `start..end` of a line.
fn slice_runs(runs: &[TextRun], start: usize, end: usize) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut pos = 0;
    for r in runs {
        let (a, b) = (pos, pos + r.len);
        pos = b;
        let (s, e) = (a.max(start), b.min(end));
        if s < e {
            let mut r = r.clone();
            r.len = e - s;
            out.push(r);
        }
    }
    if out.is_empty()
        && let Some(r) = runs.first()
    {
        let mut r = r.clone();
        r.len = 0;
        out.push(r);
    }
    out
}

/// Indentation from `.editorconfig` (unset properties keep the settings).
fn apply_editorconfig(state: &mut EditorState, props: &ember_settings::editorconfig::Properties) {
    if let Some(spaces) = props.insert_spaces {
        state.insert_spaces = spaces;
    }
    if let Some(size) = props.tab_size {
        state.tab_size = size;
    }
}

impl Editor {
    pub fn new(buffer: Buffer, path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut state = EditorState::new(buffer);
        let editor_settings = &cx.settings().editor;
        state.tab_size = editor_settings.tab_size;
        state.insert_spaces = editor_settings.insert_spaces;
        // .editorconfig files win over the settings for the files they cover.
        let editorconfig = path.as_deref().map(ember_settings::editorconfig::properties_for).unwrap_or_default();
        apply_editorconfig(&mut state, &editorconfig);
        let language = path.as_deref().map(language_for_path).unwrap_or(PLAIN_TEXT);
        let last_version = state.buffer.version();
        let syntax = init_syntax(&mut state, language);
        Self {
            state,
            path,
            language,
            focus_handle: cx.focus_handle(),
            scroll: point(0., 0.),
            scroll_link: None,
            laid_out_scroll: point(0., 0.),
            marked_range: None,
            layout: None,
            selecting: false,
            autoscroll: true,
            saving: false,
            last_version,
            search_matches: Vec::new(),
            active_match: None,
            blink_visible: true,
            blink_epoch: 0,
            blink_task: None,
            painted_focused: false,
            syntax,
            syntax_version: last_version,
            diff_base: None,
            hunks: None,
            diagnostics: Vec::new(),
            semantic: Vec::new(),
            inlay_hints: Vec::new(),
            hover: None,
            hover_pos: None,
            hover_task: None,
            completion: None,
            completion_triggers: Vec::new(),
            signature: None,
            signature_triggers: Vec::new(),
            diff: None,
            annotation: None,
            conflicts: None,
            cursor_reported: (usize::MAX, 0),
            breakpoints: Vec::new(),
            breakpoint_anchors: Vec::new(),
            exec_line: None,
            scrollbar_grab: None,
            drag_minimap: false,
            minimap_cache: None,
            caret: CaretAnim::default(),
            peers: Default::default(),
            snippet: None,
        }
    }

    /// Replaces `range` with a snippet and selects its first placeholder;
    /// Tab and Shift+Tab then move between placeholders.
    pub fn insert_snippet(&mut self, range: Range<usize>, body: &str, cx: &mut Context<Self>) {
        let line = self.state.buffer.char_to_line(range.start);
        let indent = self.state.buffer.indentation(line);
        let unit = if self.state.insert_spaces { " ".repeat(self.state.tab_size) } else { "\t".into() };
        let body = snippet::adapt_body(body, &indent, &unit);
        let vars = snippet::Variables {
            file_name: self
                .path
                .as_deref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            file_stem: self
                .path
                .as_deref()
                .and_then(|p| p.file_stem())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            selected: self.state.buffer.slice(range.clone()).to_string(),
        };
        let parsed = snippet::parse(&body, &vars);
        let end = range.start + parsed.text.chars().count();
        self.snippet = None;
        self.replace_ranges(vec![(range.clone(), parsed.text.clone())], cx);
        match snippet::Session::new(&parsed, range.start) {
            Some(session) => {
                self.state.buffer.set_track_changes(true);
                self.snippet = Some(session);
                self.select_snippet_stop(cx);
            }
            None => {
                let at = parsed.stops.iter().find(|(n, _)| *n == 0).map_or(end, |(_, r)| range.start + r.start);
                self.state.select_range(at..at);
                self.changed(cx);
            }
        }
    }

    /// Selects every range of the current tab stop (one cursor each).
    fn select_snippet_stop(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &self.snippet else { return };
        let ranges = session.stops[session.current].clone();
        let last = session.is_last();
        let sels: Vec<Selection> = ranges.iter().map(|r| Selection::new(r.start, r.end)).collect();
        self.state.set_selections(SelectionSet::new(sels, 0));
        if last {
            self.snippet = None;
        }
        self.changed(cx);
    }

    /// Tab inside a snippet: the next placeholder. False when there is no snippet.
    fn next_snippet_stop(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(session) = &mut self.snippet else { return false };
        if forward {
            session.current += 1;
        } else if session.current > 0 {
            session.current -= 1;
        }
        self.select_snippet_stop(cx);
        true
    }

    #[cfg(test)]
    pub(crate) fn snippet_active_for_test(&self) -> bool {
        self.snippet.is_some()
    }

    /// Another view of this document for a split editor: same text and undo
    /// history, its own cursor and scroll position. Edits in either view
    /// reach the other at once.
    pub fn new_view(&mut self, cx: &mut Context<Self>) -> Entity<Editor> {
        let changes = self.state.buffer.take_changes();
        self.push_to_peers(changes, cx);
        let state = self.state.new_view();
        let (path, language, diff_base, triggers, sig) = (
            self.path.clone(),
            self.language,
            self.diff_base.clone(),
            self.completion_triggers.clone(),
            self.signature_triggers.clone(),
        );
        let peers = self.peers.clone();
        if peers.borrow().is_empty() {
            peers.borrow_mut().push(cx.entity().downgrade());
        }
        let view = cx.new(|cx| {
            let mut e = Editor::new(Buffer::new(), None, cx);
            e.state = state;
            e.path = path;
            e.language = language;
            e.syntax = init_syntax(&mut e.state, language);
            e.last_version = e.state.buffer.version();
            e.syntax_version = e.last_version;
            e.diff_base = diff_base;
            e.completion_triggers = triggers;
            e.signature_triggers = sig;
            e.peers = peers.clone();
            e
        });
        peers.borrow_mut().push(view.downgrade());
        view
    }

    /// The problem shown at the end of each line: per (0-based) line, the most
    /// severe one's first message line, with "(+n)" for the others on it.
    pub fn inline_diagnostics(&self) -> std::collections::BTreeMap<usize, (Severity, String)> {
        let rank = |s: Severity| match s {
            Severity::Error => 0,
            Severity::Warning => 1,
            Severity::Info => 2,
        };
        let buffer = &self.state.buffer;
        let mut per_line: std::collections::BTreeMap<usize, (&DiagnosticMark, usize)> = Default::default();
        for diag in &self.diagnostics {
            let line = buffer.char_to_line(diag.range.start.min(buffer.len_chars()));
            per_line
                .entry(line)
                .and_modify(|(best, n)| {
                    *n += 1;
                    if rank(diag.severity) < rank(best.severity) {
                        *best = diag;
                    }
                })
                .or_insert((diag, 1));
        }
        per_line
            .into_iter()
            .filter_map(|(line, (diag, count))| {
                let mut message: String = diag.message.lines().next()?.trim().chars().take(160).collect();
                if message.is_empty() {
                    return None;
                }
                if count > 1 {
                    message.push_str(&format!("  (+{})", count - 1));
                }
                Some((line, (diag.severity, message)))
            })
            .collect()
    }

    /// Whether `other` shows the same document (a split of this editor).
    pub fn is_view_of(&self, other: &Editor) -> bool {
        self.state.shares_document(&other.state)
    }

    /// Sends this view's edits to the other views of the document.
    fn push_to_peers(&mut self, changes: Vec<ember_text::Transaction>, cx: &mut Context<Self>) {
        if changes.is_empty() {
            return;
        }
        let me = cx.entity_id();
        let rope = self.state.buffer.rope().clone();
        let line_ending = self.state.buffer.line_ending();
        let peers: Vec<Entity<Editor>> = {
            let mut list = self.peers.borrow_mut();
            list.retain(|p| p.upgrade().is_some());
            list.iter().filter_map(|p| p.upgrade()).filter(|p| p.entity_id() != me).collect()
        };
        for peer in peers {
            peer.update(cx, |p, cx| p.apply_remote(&changes, &rope, line_ending, cx));
        }
    }

    /// Edits made in another view of this document.
    fn apply_remote(
        &mut self,
        changes: &[ember_text::Transaction],
        source: &ropey::Rope,
        line_ending: ember_text::LineEnding,
        cx: &mut Context<Self>,
    ) {
        self.state.apply_remote(changes, source);
        self.map_semantic_spans(changes);
        self.map_inlay_hints(changes);
        self.state.buffer.set_line_ending(line_ending);
        // The source view reports the edit (language servers, plugins); this one only shows it.
        self.state.buffer.take_changes();
        self.last_version = self.state.buffer.version();
        self.marked_range = None;
        self.annotation = None;
        self.hover = None;
        self.completion = None;
        cx.notify();
    }

    /// The other views of this document are saved too.
    fn mark_peers_saved(&mut self, cx: &mut Context<Self>) {
        let me = cx.entity_id();
        let peers: Vec<Entity<Editor>> =
            self.peers.borrow().iter().filter_map(|p| p.upgrade()).filter(|p| p.entity_id() != me).collect();
        for peer in peers {
            peer.update(cx, |p, cx| {
                p.state.mark_saved();
                cx.notify();
            });
        }
    }

    pub fn set_completion_triggers(&mut self, triggers: Vec<String>) {
        self.completion_triggers = triggers;
    }

    /// The committed text to compare against (None: not tracked by Git).
    pub fn set_diff_base(&mut self, base: Option<String>, cx: &mut Context<Self>) {
        self.diff_base = base.map(std::sync::Arc::new);
        self.hunks = None;
        cx.notify();
    }

    /// Changed line ranges against the committed text (cached per buffer version).
    fn sync_hunks(&mut self) {
        let version = self.state.buffer.version();
        match &self.diff_base {
            None => self.hunks = None,
            Some(_) if self.hunks.as_ref().is_some_and(|(v, _)| *v == version) => {}
            Some(base) => {
                let current = self.state.buffer.text();
                let hunks = if current.len() > 2 << 20 { Vec::new() } else { ember_git::line_diff(base, &current) };
                self.hunks = Some((version, hunks));
            }
        }
    }

    /// (line, start col, end col) of each visual row drawn in the last frame.
    #[cfg(test)]
    pub(crate) fn rows_for_test(&self) -> Vec<(usize, usize, usize)> {
        self.layout.as_ref().map(|l| l.lines.iter().map(|d| (d.line, d.start, d.end)).collect()).unwrap_or_default()
    }

    /// The text drawn on each visual row in the last frame (inlay hints included).
    #[cfg(test)]
    pub(crate) fn row_texts_for_test(&self) -> Vec<String> {
        self.layout.as_ref().map(|l| l.lines.iter().map(|d| d.shaped.text.to_string()).collect()).unwrap_or_default()
    }

    /// Screen point of the char at `pos` in the last frame (its row's middle).
    #[cfg(test)]
    pub(crate) fn point_for_test(&self, pos: usize) -> Option<Point<Pixels>> {
        let (line, col) = self.state.buffer.line_col(pos);
        let l = self.layout.as_ref()?;
        let d = l.lines.iter().filter(|d| d.line == line).find(|d| d.contains(col))?;
        Some(point(l.text_x + d.x_for_col(col) + px(1.), d.y + l.line_height / 2.))
    }

    /// Minimap bounds and the text area's right edge from the last frame.
    #[cfg(test)]
    pub(crate) fn minimap_for_test(&self) -> Option<Bounds<Pixels>> {
        self.layout.as_ref().and_then(|l| l.minimap.as_ref()).map(|m| m.bounds)
    }

    /// Vertical scroll offset and the scrollbar track from the last frame.
    #[cfg(test)]
    pub(crate) fn scrollbar_for_test(&self) -> (f32, Option<Bounds<Pixels>>) {
        let sb = self.layout.as_ref().and_then(|l| l.scrollbar.as_ref()).map(|s| s.track);
        (self.scroll.y, sb)
    }

    #[cfg(test)]
    pub(crate) fn hunks_for_test(&mut self) -> Vec<ember_git::Hunk> {
        self.sync_hunks();
        self.hunks.as_ref().map(|(_, h)| h.clone()).unwrap_or_default()
    }

    /// Brings the parse tree up to date with the buffer (incrementally).
    fn sync_syntax(&mut self) {
        let version = self.state.buffer.version();
        if let Some(syntax) = &mut self.syntax
            && self.syntax_version != version
        {
            syntax.edit(&self.state.buffer.take_edits());
            syntax.reparse(self.state.buffer.rope());
            self.syntax_version = version;
        }
    }

    #[cfg(test)]
    pub(crate) fn highlight_names_for_test(&mut self) -> Vec<(String, &'static str)> {
        self.sync_syntax();
        let rope = self.state.buffer.rope().clone();
        self.syntax
            .as_ref()
            .map(|s| s.highlights(&rope, 0..rope.len_bytes()))
            .unwrap_or_default()
            .into_iter()
            .map(|sp| (rope.byte_slice(sp.range).to_string(), sp.name))
            .collect()
    }

    /// Shows the cursor solid and (re)starts blinking. Blinking stops by
    /// itself when the editor loses focus, so an idle window doesn't repaint.
    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_visible = true;
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        if !cx.settings().editor.cursor_blink {
            self.blink_task = None;
            return;
        }
        let epoch = self.blink_epoch;
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let keep_going = this.update(cx, |e, cx| {
                    if e.blink_epoch != epoch || !e.painted_focused {
                        e.blink_visible = true;
                        return false;
                    }
                    e.blink_visible = !e.blink_visible;
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Highlights search results; `active` is drawn stronger.
    pub fn set_search_matches(&mut self, matches: Vec<Range<usize>>, active: Option<usize>, cx: &mut Context<Self>) {
        self.search_matches = matches;
        self.active_match = active;
        cx.notify();
    }

    /// Selects `range` and scrolls it into view.
    pub fn reveal_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.state.select_range(range);
        self.changed(cx);
    }

    /// Applies replacements as one undo step (Replace / Replace All).
    pub fn replace_ranges(&mut self, replacements: Vec<(Range<usize>, String)>, cx: &mut Context<Self>) -> usize {
        let n = self.state.replace_ranges(replacements);
        self.changed(cx);
        n
    }

    fn emit_if_edited(&mut self, cx: &mut Context<Self>) {
        let changes = self.state.buffer.take_changes();
        self.map_semantic_spans(&changes);
        self.map_inlay_hints(&changes);
        if let Some(session) = &mut self.snippet {
            for tx in &changes {
                session.map(|pos, after| {
                    tx.map_pos(pos, if after { ember_text::Assoc::After } else { ember_text::Assoc::Before })
                });
            }
        }
        self.move_breakpoints(&changes, cx);
        self.push_to_peers(changes, cx);
        let v = self.state.buffer.version();
        if v != self.last_version {
            self.last_version = v;
            cx.emit(EditorEvent::Edited);
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The file changed on disk. Unless there are unsaved edits, adopt the new
    /// text (as one undoable step) and stay clean. Returns false if the editor
    /// is dirty, so the caller can warn instead.
    pub fn apply_disk_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let normalized = text.replace("\r\n", "\n");
        if normalized == self.state.buffer.text() {
            return true;
        }
        if self.state.is_dirty() {
            return false;
        }
        let len = self.state.buffer.len_chars();
        self.state.replace_ranges(vec![(0..len, normalized)]);
        self.state.mark_saved();
        let changes = self.state.buffer.take_changes();
        self.push_to_peers(changes, cx);
        self.mark_peers_saved(cx);
        self.last_version = self.state.buffer.version();
        self.marked_range = None;
        cx.notify();
        true
    }

    /// Points the editor at a new location (after a rename in the explorer).
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let language = language_for_path(&path);
        if language != self.language {
            self.language = language;
            self.syntax = init_syntax(&mut self.state, language);
            self.syntax_version = self.state.buffer.version();
        }
        apply_editorconfig(&mut self.state, &ember_settings::editorconfig::properties_for(&path));
        self.path = Some(path);
        cx.notify();
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// One side of a side-by-side diff of `of`: the old text (`old_side`)
    /// or the new one, with filler rows facing lines of the other side.
    pub fn new_diff_side(
        of: PathBuf,
        title: String,
        rows: Vec<ember_git::DiffRow>,
        old_side: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut editor = Self::new_diff(of, title, rows.clone(), cx);
        let width = rows.iter().filter_map(|r| if old_side { r.old } else { r.new }).max().unwrap_or(1);
        let width = width.to_string().len();
        if let Some(diff) = editor.diff.as_mut() {
            diff.gutter = rows
                .iter()
                .map(|r| {
                    let n = if old_side { r.old } else { r.new };
                    let sign = match r.kind {
                        ember_git::RowKind::Added => "+",
                        ember_git::RowKind::Removed => "−",
                        _ => " ",
                    };
                    format!("{:>width$} {sign}", n.map_or(String::new(), |n| n.to_string()))
                })
                .collect();
        }
        editor
    }

    /// Scrolls together with every other editor given the same `link`.
    pub fn link_scroll(&mut self, link: ScrollLink, cx: &mut Context<Self>) {
        let seen = {
            let mut shared = link.borrow_mut();
            shared.members.push(cx.entity_id());
            shared.seq
        };
        self.scroll_link = Some((link, seen));
    }

    /// A read-only inline diff of `of` (removed and added lines interleaved).
    pub fn new_diff(of: PathBuf, title: String, rows: Vec<ember_git::DiffRow>, cx: &mut Context<Self>) -> Self {
        let text = rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join("\n");
        // Built with the path so the language (and highlighting) matches the file.
        let mut editor = Self::new(Buffer::from_text(&text), Some(of.clone()), cx);
        editor.path = None;
        editor.state.read_only = true;
        let width = rows.iter().filter_map(|r| r.old.max(r.new)).max().unwrap_or(1).to_string().len();
        let gutter = rows
            .iter()
            .map(|r| {
                let num = |n: Option<usize>| n.map_or(String::new(), |n| n.to_string());
                let sign = match r.kind {
                    ember_git::RowKind::Added => "+",
                    ember_git::RowKind::Removed => "−",
                    ember_git::RowKind::Same | ember_git::RowKind::Filler => " ",
                };
                format!("{:>width$} {:>width$} {sign}", num(r.old), num(r.new))
            })
            .collect();
        editor.diff = Some(DiffDecor { of, title, kinds: rows.iter().map(|r| r.kind).collect(), gutter });
        editor
    }

    /// Breakpoint lines and the stopped line, from the debugger (0-based).
    pub fn set_debug_marks(
        &mut self,
        breakpoints: Vec<(usize, BreakpointMark)>,
        exec_line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if !breakpoints.is_empty() {
            // Edits are needed to move breakpoints with their code.
            self.state.buffer.set_track_changes(true);
        }
        let buffer = &self.state.buffer;
        let last = buffer.len_lines().saturating_sub(1);
        self.breakpoint_anchors = breakpoints.iter().map(|(l, _)| buffer.line_to_char((*l).min(last))).collect();
        if self.breakpoints != breakpoints || self.exec_line != exec_line {
            self.breakpoints = breakpoints;
            self.exec_line = exec_line;
            cx.notify();
        }
    }

    /// Moves breakpoints with their code through `changes`, and tells the
    /// debugger which ones moved. Two that land on one line become one.
    fn move_breakpoints(&mut self, changes: &[ember_text::Transaction], cx: &mut Context<Self>) {
        if self.breakpoints.is_empty() || changes.is_empty() {
            return;
        }
        for anchor in &mut self.breakpoint_anchors {
            for tx in changes {
                *anchor = tx.map_pos(*anchor, ember_text::Assoc::After);
            }
        }
        let buffer = &self.state.buffer;
        let len = buffer.len_chars();
        let mut moved = Vec::new();
        let mut kept: Vec<(usize, BreakpointMark)> = Vec::new();
        let mut anchors = Vec::new();
        for ((line, mark), anchor) in self.breakpoints.iter().zip(&self.breakpoint_anchors) {
            let anchor = (*anchor).min(len);
            let new_line = buffer.char_to_line(anchor);
            if new_line != *line {
                moved.push((*line, new_line));
            }
            if !kept.iter().any(|(l, _)| *l == new_line) {
                kept.push((new_line, *mark));
                anchors.push(buffer.line_to_char(new_line));
            }
        }
        if !moved.is_empty() {
            self.breakpoints = kept;
            self.breakpoint_anchors = anchors;
            cx.emit(EditorEvent::BreakpointsMoved(moved));
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_marks_for_test(&self) -> (Vec<usize>, Option<usize>) {
        (self.breakpoints.iter().map(|(l, _)| *l).collect(), self.exec_line)
    }

    #[cfg(test)]
    pub(crate) fn breakpoint_marks_for_test(&self) -> Vec<(usize, BreakpointMark)> {
        self.breakpoints.clone()
    }

    fn toggle_breakpoint_action(
        &mut self,
        _: &crate::actions::ToggleBreakpoint,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line = self.state.buffer.char_to_line(self.state.selections().primary().head);
        cx.emit(EditorEvent::ToggleBreakpoint(line));
    }

    fn edit_breakpoint_action(&mut self, _: &crate::actions::EditBreakpoint, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.state.buffer.char_to_line(self.state.selections().primary().head);
        cx.emit(EditorEvent::EditBreakpoint(line));
    }

    /// The file this diff view compares, if it is one.
    pub fn diff_of(&self) -> Option<&Path> {
        self.diff.as_ref().map(|d| d.of.as_path())
    }

    /// Shows `text` after `line` if the cursor is still there and the text unchanged.
    pub fn set_annotation(&mut self, line: usize, version: u64, text: String, cx: &mut Context<Self>) {
        let head_line = self.state.buffer.char_to_line(self.state.selections().primary().head);
        if head_line == line && self.state.buffer.version() == version {
            self.annotation = Some((line, text));
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn diff_kinds_for_test(&self) -> Option<Vec<ember_git::RowKind>> {
        self.diff.as_ref().map(|d| d.kinds.clone())
    }

    /// The merge conflict actions as last drawn: where, which conflict, what they keep.
    #[cfg(test)]
    pub(crate) fn lenses_for_test(&self) -> Vec<(Bounds<Pixels>, usize, ember_git::Resolution)> {
        self.layout.as_ref().map(|l| l.lenses.clone()).unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn annotation_for_test(&self) -> Option<String> {
        self.annotation.as_ref().map(|a| a.1.clone())
    }

    pub fn title(&self) -> String {
        if let Some(d) = &self.diff {
            return d.title.clone();
        }
        match &self.path {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            None => t("common.untitled").into(),
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.emit_if_edited(cx);
        if let Some(session) = &self.snippet
            && !self.state.selections().iter().any(|s| session.contains(s.head))
        {
            self.snippet = None;
        }
        self.autoscroll = true;
        self.marked_range = None;
        self.restart_blink(cx);
        self.refilter_completions();
        self.check_signature();
        // Report line changes (for inline blame); a stale annotation goes away.
        let line = self.state.buffer.char_to_line(self.state.selections().primary().head);
        let version = self.state.buffer.version();
        if self.cursor_reported != (line, version) {
            self.cursor_reported = (line, version);
            self.annotation = None;
            if self.path.is_some() {
                cx.emit(EditorEvent::CursorMoved(line));
            }
        }
        if self.hover.is_some() {
            self.hover = None;
        }
        self.emit_if_edited(cx);
        cx.notify();
    }

    fn page_lines(&self) -> usize {
        self.layout
            .as_ref()
            .map(|l| (f32::from(l.bounds.size.height) / f32::from(l.line_height)).floor() as usize)
            .unwrap_or(20)
            .saturating_sub(1)
            .max(1)
    }

    fn mv(&mut self, m: Movement, extend: bool, cx: &mut Context<Self>) {
        self.state.move_cursors(m, extend);
        self.changed(cx);
    }

    // ------------------------------------------------------------- mouse

    fn offset_for_point(&self, p: Point<Pixels>) -> Option<usize> {
        let l = self.layout.as_ref()?;
        let lh = f32::from(l.line_height);
        let y = f32::from(p.y - l.bounds.top()) + self.scroll.y;
        let last = self.state.visual_rows().saturating_sub(1);
        let row = if y < 0. { 0 } else { ((y / lh).floor() as usize).min(last) };
        let (line, seg) = self.state.row_to_line(row);
        let col = match l.lines.iter().find(|d| d.row == row) {
            // Past the end of a row that continues below: its last char.
            Some(d) if !d.last => d.col_for_x(p.x - l.text_x).min(d.end.saturating_sub(1).max(d.start)),
            Some(d) => d.col_for_x(p.x - l.text_x),
            None => {
                let breaks = self.state.row_breaks(line);
                let start = if seg == 0 { 0 } else { breaks[seg - 1] };
                match breaks.get(seg) {
                    _ if p.x < l.text_x => start,
                    Some(&end) => end.saturating_sub(1),
                    None => self.state.buffer.line_len(line),
                }
            }
        };
        Some(self.state.buffer.pos_at(line, col))
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        self.hide_hover(cx);
        self.completion = None;
        if let Some(mm) = self.layout.as_ref().and_then(|l| l.minimap.clone())
            && mm.bounds.contains(&ev.position)
        {
            // Same as the scrollbar: grab the slider, or centre it on the click.
            let y = f32::from(ev.position.y);
            let grab = if mm.slider.contains(&ev.position) {
                y - f32::from(mm.slider.top())
            } else {
                f32::from(mm.slider.size.height) / 2.
            };
            self.scrollbar_grab = Some(grab);
            self.drag_minimap = true;
            self.drag_scrollbar(ev.position.y, cx);
            return;
        }
        if let Some(sb) = self.layout.as_ref().and_then(|l| l.scrollbar.clone())
            && sb.track.contains(&ev.position)
        {
            self.drag_minimap = false;
            // Grab the thumb where it was clicked; a click on the track
            // centres the thumb there and keeps dragging.
            let y = f32::from(ev.position.y);
            let grab = if sb.thumb.contains(&ev.position) {
                y - f32::from(sb.thumb.top())
            } else {
                f32::from(sb.thumb.size.height) / 2.
            };
            self.scrollbar_grab = Some(grab);
            self.drag_scrollbar(ev.position.y, cx);
            return;
        }
        // A merge conflict action: keep that side.
        if let Some((_, ix, resolution)) =
            self.layout.as_ref().and_then(|l| l.lenses.iter().find(|(b, ..)| b.contains(&ev.position)).copied())
        {
            self.resolve_conflict(ix, resolution, cx);
            return;
        }
        // A click in the gutter toggles a breakpoint on that line.
        if let Some(l) = self.layout.as_ref()
            && ev.position.x < l.gutter_right
            && self.path.is_some()
            && let Some(pos) = self.offset_for_point(ev.position)
        {
            cx.emit(EditorEvent::ToggleBreakpoint(self.state.buffer.char_to_line(pos)));
            return;
        }
        let Some(pos) = self.offset_for_point(ev.position) else { return };
        if ev.modifiers.control && ev.click_count == 1 {
            // Ctrl+Click: go to definition.
            self.state.click(pos, false);
            self.changed(cx);
            cx.emit(EditorEvent::GoToDefinition(pos));
            return;
        }
        match ev.click_count {
            2 => self.state.select_word_at(pos),
            3.. => {
                self.state.click(pos, false);
                self.state.select_line();
            }
            _ if ev.modifiers.alt => self.state.add_cursor(pos),
            _ => self.state.click(pos, ev.modifiers.shift),
        }
        self.selecting = ev.click_count == 1 && !ev.modifiers.alt;
        self.changed(cx);
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.scrollbar_grab.is_some() {
            return; // handled by the window-level listener while dragging
        }
        if !self.selecting && ev.pressed_button.is_none() {
            self.track_hover(ev, cx);
        }
        if self.selecting
            && ev.pressed_button == Some(MouseButton::Left)
            && let Some(pos) = self.offset_for_point(ev.position)
        {
            self.state.click(pos, true);
            self.changed(cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selecting = false;
        if self.scrollbar_grab.take().is_some() {
            cx.notify();
        }
    }

    /// Moves the scrollbar thumb (or minimap slider) so the grab point is at `y`.
    fn drag_scrollbar(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(grab) = self.scrollbar_grab else { return };
        if self.drag_minimap {
            let Some(mm) = self.layout.as_ref().and_then(|l| l.minimap.clone()) else { return };
            let top = f32::from(y - mm.bounds.top()) - grab;
            self.scroll.y = match mm.room {
                Some(room) if room > 0. => (top / room).clamp(0., 1.) * mm.max_scroll,
                _ => {
                    let f = (top / MINIMAP_LINE_H).max(0.);
                    let line = f as usize;
                    let row = self.state.first_row_of_line(line) as f32 + (f - line as f32);
                    (row * mm.line_height).clamp(0., mm.max_scroll)
                }
            };
            cx.notify();
            return;
        }
        let Some(sb) = self.layout.as_ref().and_then(|l| l.scrollbar.clone()) else { return };
        let room = f32::from(sb.track.size.height - sb.thumb.size.height);
        if room <= 0. {
            return;
        }
        let top = f32::from(y - sb.track.top()) - grab;
        self.scroll.y = (top / room).clamp(0., 1.) * sb.max_scroll;
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lh = self.layout.as_ref().map(|l| l.line_height).unwrap_or(px(20.));
        let d = ev.delta.pixel_delta(lh);
        let (dx, dy) = if ev.modifiers.shift && f32::from(d.x) == 0. { (d.y, d.x) } else { (d.x, d.y) };
        self.scroll.y = (self.scroll.y - f32::from(dy)).max(0.);
        self.scroll.x = (self.scroll.x - f32::from(dx)).max(0.);
        cx.notify();
    }

    // ------------------------------------------------------------- clipboard & files

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.state.copy().join("\n")));
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.state.cut().join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.changed(cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.state.paste(&text.replace("\r\n", "\n"));
            self.changed(cx);
        }
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        // With format on save the workspace formats first, then calls `write_now`.
        if cx.settings().editor.format_on_save && self.path.is_some() && !self.state.read_only && !self.saving {
            cx.emit(EditorEvent::FormatAndSave);
            return;
        }
        self.save_now(window, cx);
    }

    /// Writes to the current path (no prompt; nothing for untitled buffers).
    pub fn write_now(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.path.clone()
            && !self.state.read_only
            && !self.saving
        {
            self.write_to(path, cx);
        }
    }

    /// Saves to the current path, or asks for one if the buffer is untitled.
    pub fn save_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.read_only {
            return;
        }
        if self.saving {
            return;
        }
        match self.path.clone() {
            Some(path) => self.write_to(path, cx),
            None => {
                let dir = std::env::current_dir().unwrap_or_default();
                let rx = cx.prompt_for_new_path(&dir, None);
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(path))) = rx.await {
                        this.update(cx, |ed, cx| {
                            ed.language = language_for_path(&path);
                            ed.path = Some(path.clone());
                            ed.write_to(path, cx);
                        })
                        .ok();
                    }
                })
                .detach();
            }
        }
    }

    fn write_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let files = cx.settings().files.clone();
        let ec = ember_settings::editorconfig::properties_for(&path);
        let fixups = self.state.save_fixups(
            ec.trim_trailing_whitespace.unwrap_or(files.trim_trailing_whitespace),
            ec.insert_final_newline.unwrap_or(files.insert_final_newline),
        );
        if !fixups.is_empty() {
            self.state.replace_ranges(fixups);
            self.changed(cx);
        }
        let text = self.state.buffer.to_disk_string();
        let version = self.state.buffer.version();
        self.saving = true;
        let task = cx.background_spawn({
            let path = path.clone();
            async move { ember_search::write_atomic(&path, text.as_bytes()) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |ed, cx| {
                ed.saving = false;
                match result {
                    Ok(()) => {
                        // Only mark clean if nothing changed while writing.
                        if ed.state.buffer.version() == version {
                            ed.state.mark_saved();
                            ed.mark_peers_saved(cx);
                        }
                        cx.emit(EditorEvent::Saved(path));
                    }
                    Err(e) => cx.emit(EditorEvent::Error(tf(
                        "notice.couldnt_save",
                        &[("name", &path.display()), ("error", &e)],
                    ))),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn utf16_to_char(&self, u: usize) -> usize {
        let rope = self.state.buffer.rope();
        rope.utf16_cu_to_char(u.min(rope.len_utf16_cu()))
    }
    fn char_to_utf16(&self, c: usize) -> usize {
        let rope = self.state.buffer.rope();
        rope.char_to_utf16_cu(c.min(rope.len_chars()))
    }
    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.utf16_to_char(r.start)..self.utf16_to_char(r.end)
    }
    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.char_to_utf16(r.start)..self.char_to_utf16(r.end)
    }
}

macro_rules! movement_actions {
    ($($fn_name:ident: $action:ident => $movement:expr, $extend:expr;)*) => {
        impl Editor {
            $(fn $fn_name(&mut self, _: &$action, _: &mut Window, cx: &mut Context<Self>) {
                let pages = self.page_lines();
                #[allow(clippy::redundant_closure_call)]
                self.mv(($movement)(pages), $extend, cx);
            })*
        }
    };
}

movement_actions! {
    move_left: MoveLeft => |_| Movement::Left, false;
    move_right: MoveRight => |_| Movement::Right, false;
    move_up: MoveUp => |_| Movement::Up, false;
    move_down: MoveDown => |_| Movement::Down, false;
    move_word_left: MoveWordLeft => |_| Movement::WordLeft, false;
    move_word_right: MoveWordRight => |_| Movement::WordRight, false;
    move_line_start: MoveLineStart => |_| Movement::LineStart, false;
    move_line_end: MoveLineEnd => |_| Movement::LineEnd, false;
    move_doc_start: MoveDocStart => |_| Movement::DocStart, false;
    move_doc_end: MoveDocEnd => |_| Movement::DocEnd, false;
    page_up: PageUp => Movement::PageUp, false;
    page_down: PageDown => Movement::PageDown, false;
    select_left: SelectLeft => |_| Movement::Left, true;
    select_right: SelectRight => |_| Movement::Right, true;
    select_up: SelectUp => |_| Movement::Up, true;
    select_down: SelectDown => |_| Movement::Down, true;
    select_word_left: SelectWordLeft => |_| Movement::WordLeft, true;
    select_word_right: SelectWordRight => |_| Movement::WordRight, true;
    select_line_start: SelectLineStart => |_| Movement::LineStart, true;
    select_line_end: SelectLineEnd => |_| Movement::LineEnd, true;
    select_doc_start: SelectDocStart => |_| Movement::DocStart, true;
    select_doc_end: SelectDocEnd => |_| Movement::DocEnd, true;
    select_page_up: SelectPageUp => Movement::PageUp, true;
    select_page_down: SelectPageDown => Movement::PageDown, true;
}

macro_rules! edit_actions {
    ($($fn_name:ident: $action:ident => |$s:ident| $body:expr;)*) => {
        impl Editor {
            $(fn $fn_name(&mut self, _: &$action, _: &mut Window, cx: &mut Context<Self>) {
                let $s = &mut self.state;
                $body;
                self.changed(cx);
            })*
        }
    };
}

edit_actions! {
    backspace: Backspace => |s| s.backspace();
    delete: Delete => |s| s.delete_forward();
    delete_word_left: DeleteWordLeft => |s| s.delete_word_left();
    delete_word_right: DeleteWordRight => |s| s.delete_word_right();
    newline: Newline => |s| s.newline();
    undo: Undo => |s| s.undo();
    redo: Redo => |s| s.redo();
    select_all: SelectAll => |s| s.select_all();
    select_line: SelectLine => |s| s.select_line();
    select_next: SelectNextOccurrence => |s| s.select_next_occurrence();
    add_cursor_above: AddCursorAbove => |s| s.add_cursor_vertical(false);
    add_cursor_below: AddCursorBelow => |s| s.add_cursor_vertical(true);
}

impl Editor {
    /// Tab: the next snippet placeholder, else indent.
    fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.next_snippet_stop(true, cx) {
            self.state.indent();
            self.changed(cx);
        }
    }

    /// Shift+Tab: the previous snippet placeholder, else outdent.
    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.next_snippet_stop(false, cx) {
            self.state.outdent();
            self.changed(cx);
        }
    }

    /// Escape: leaves a snippet, else collapses selections.
    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if self.snippet.take().is_none() {
            self.state.collapse_selections();
        }
        self.changed(cx);
    }
}

impl Editor {
    fn toggle_comment(&mut self, _: &ToggleComment, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(prefix) = self.language.line_comment {
            self.state.toggle_line_comment(prefix);
            self.changed(cx);
        }
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut key_context = gpui::KeyContext::new_with_defaults();
        key_context.add("Editor");
        if self.completion_visible() {
            key_context.add("showing_completions");
        }
        if self.signature.is_some() {
            key_context.add("showing_signature");
        }
        let popups = self.render_popups(cx);
        div()
            .id("editor")
            .key_context(key_context)
            .on_action(cx.listener(Self::go_to_definition))
            .on_action(cx.listener(Self::format_document))
            .on_action(cx.listener(Self::accept_current))
            .on_action(cx.listener(Self::accept_incoming))
            .on_action(cx.listener(Self::accept_both))
            .on_action(cx.listener(Self::next_conflict))
            .on_action(cx.listener(Self::previous_conflict))
            .on_action(cx.listener(Self::trigger_completion))
            .on_action(cx.listener(Self::completion_next))
            .on_action(cx.listener(Self::completion_prev))
            .on_action(cx.listener(Self::completion_accept))
            .on_action(cx.listener(Self::completion_dismiss))
            .on_action(cx.listener(Self::find_references))
            .on_action(cx.listener(Self::rename_symbol))
            .on_action(cx.listener(Self::quick_fix))
            .on_action(cx.listener(Self::trigger_parameter_hints))
            .on_action(cx.listener(Self::signature_dismiss))
            .on_action(cx.listener(Self::toggle_breakpoint_action))
            .on_action(cx.listener(Self::edit_breakpoint_action))
            .children(popups)
            .track_focus(&self.focus_handle)
            .size_full()
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_word_left))
            .on_action(cx.listener(Self::move_word_right))
            .on_action(cx.listener(Self::move_line_start))
            .on_action(cx.listener(Self::move_line_end))
            .on_action(cx.listener(Self::move_doc_start))
            .on_action(cx.listener(Self::move_doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::select_page_up))
            .on_action(cx.listener(Self::select_page_down))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::select_line))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::add_cursor_above))
            .on_action(cx.listener(Self::add_cursor_below))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::save))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(EditorElement { editor: cx.entity() })
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.state.buffer.slice(range).to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let p = self.state.selections().primary();
        Some(UTF16Selection { range: self.range_to_utf16(&p.range()), reversed: p.is_reversed() })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = range_utf16.map(|r| self.range_from_utf16(&r)).or(self.marked_range.clone());
        if let Some(r) = target {
            self.state.set_selections(SelectionSet::single(Selection::new(r.start, r.end)));
        }
        self.state.insert_text(text);
        self.changed(cx);
        if text.chars().all(|c| c.is_alphanumeric() || c == '_') {
            self.suggest_snippets(cx);
        }
        if !self.completion_visible() && self.completion_triggers.iter().any(|t| t == text) {
            cx.emit(EditorEvent::Complete(self.state.selections().primary().head));
        }
        if self.signature_triggers.iter().any(|t| t == text) {
            cx.emit(EditorEvent::SignatureHelp(self.state.selections().primary().head));
        } else if text == ")" {
            self.signature = None;
        }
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
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.state.selections().primary().range());
        self.state.set_selections(SelectionSet::single(Selection::new(range.start, range.end)));
        self.state.insert_text(text);
        self.emit_if_edited(cx);
        let len = text.chars().count();
        self.autoscroll = true;
        self.marked_range = (len > 0).then(|| range.start..range.start + len);
        if let Some(sel) = new_selected_range_utf16 {
            // The new selection is relative to the inserted text, in UTF-16 units.
            let to_chars = |u: usize| text.encode_utf16().take(u).count().min(len);
            let s = Selection::new(range.start + to_chars(sel.start), range.start + to_chars(sel.end));
            self.state.set_selections(SelectionSet::single(s));
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let start = self.utf16_to_char(range_utf16.start);
        let (line, col) = self.state.buffer.line_col(start);
        let l = self.layout.as_ref()?;
        let d = l.lines.iter().filter(|d| d.line == line).find(|d| d.contains(col))?;
        let y = l.bounds.top() + px(d.row as f32 * f32::from(l.line_height) - self.scroll.y);
        Some(Bounds::new(point(l.text_x + d.x_for_col(col), y), size(px(2.), l.line_height)))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let pos = self.offset_for_point(p)?;
        Some(self.char_to_utf16(pos))
    }
}

/// Sets up highlighting for `language`, if it has a grammar.
fn init_syntax(state: &mut EditorState, language: Language) -> Option<ember_syntax::Syntax> {
    let grammar = ember_syntax::grammar(language.id);
    state.buffer.set_track_edits(grammar.is_some());
    grammar.map(|g| {
        let mut syntax = ember_syntax::Syntax::new(g);
        syntax.reparse(state.buffer.rope());
        syntax
    })
}

/// Turns highlight spans into text runs for one display line.
struct Highlight<'a> {
    spans: &'a [ember_syntax::Span],
    /// Index of the first span that may still apply (lines are visited in order).
    next: &'a mut usize,
    theme: &'a ember_theme::Theme,
    cache: &'a mut HashMap<&'static str, Option<ember_theme::SyntaxStyle>>,
    font: &'a gpui::Font,
    /// Bracket tokens (document byte, depth), sorted, and the next one to check.
    brackets: &'a [(usize, usize)],
    next_bracket: &'a mut usize,
}

impl Highlight<'_> {
    /// `src`: the line's text; `map`: display byte offset per char (tabs
    /// expanded); `line_start`: the line's byte offset in the document.
    fn runs(&mut self, src: &str, map: &[usize], line_start: usize, default: ember_theme::Color) -> Vec<TextRun> {
        let mut runs: Vec<TextRun> = Vec::new();
        let mut current: Option<(Option<ember_theme::SyntaxStyle>, usize)> = None;
        for (ci, (bi, _)) in src.char_indices().enumerate() {
            let doc = line_start + bi;
            while *self.next < self.spans.len() && self.spans[*self.next].range.end <= doc {
                *self.next += 1;
            }
            let mut style = match self.spans.get(*self.next) {
                Some(span) if span.range.start <= doc => {
                    *self.cache.entry(span.name).or_insert_with(|| self.theme.syntax_style(span.name))
                }
                _ => None,
            };
            while *self.next_bracket < self.brackets.len() && self.brackets[*self.next_bracket].0 < doc {
                *self.next_bracket += 1;
            }
            if let Some(&(at, depth)) = self.brackets.get(*self.next_bracket)
                && at == doc
            {
                let colors = &self.theme.editor.brackets;
                style = Some(ember_theme::SyntaxStyle {
                    color: Some(colors[depth % colors.len()]),
                    ..style.unwrap_or_default()
                });
            }
            let len = map[ci + 1] - map[ci];
            match &mut current {
                Some((s, l)) if *s == style => *l += len,
                _ => {
                    if let Some((s, l)) = current.take() {
                        runs.push(self.run(s, l, default));
                    }
                    current = Some((style, len));
                }
            }
        }
        if let Some((s, l)) = current {
            runs.push(self.run(s, l, default));
        }
        if runs.is_empty() {
            runs.push(self.run(None, 0, default));
        }
        runs
    }

    fn run(&self, style: Option<ember_theme::SyntaxStyle>, len: usize, default: ember_theme::Color) -> TextRun {
        let style = style.unwrap_or_default();
        let mut font = self.font.clone();
        if style.bold {
            font.weight = gpui::FontWeight::BOLD;
        }
        if style.italic {
            font.style = gpui::FontStyle::Italic;
        }
        TextRun {
            len,
            font,
            color: c(style.color.unwrap_or(default)).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }
}

// ----------------------------------------------------------------- element

struct EditorElement {
    editor: Entity<Editor>,
}

pub struct Prepaint {
    background: PaintQuad,
    diff_bg: Vec<PaintQuad>,
    annotation: Option<(ShapedLine, Point<Pixels>)>,
    /// Merge conflict actions after each `<<<<<<<` line.
    lenses: Vec<(ShapedLine, Point<Pixels>)>,
    /// Problem messages after the end of their lines (`editor.inline_diagnostics`).
    inline_diagnostics: Vec<(ShapedLine, Point<Pixels>)>,
    current_line: Option<PaintQuad>,
    markers: Vec<PaintQuad>,
    squiggles: Vec<PaintQuad>,
    /// Indent guides and the matching-bracket highlight (drawn under the text).
    guides: Vec<PaintQuad>,
    matches: Vec<PaintQuad>,
    selections: Vec<PaintQuad>,
    marked: Option<PaintQuad>,
    text: Vec<(ShapedLine, Point<Pixels>)>,
    gutter: Vec<(ShapedLine, Point<Pixels>)>,
    cursors: Vec<PaintQuad>,
    /// Track (while hovered) and thumb.
    scrollbar: Vec<PaintQuad>,
    ruler: Vec<PaintQuad>,
    scrollbar_hitbox: Hitbox,
    minimap: Vec<PaintQuad>,
    minimap_hitbox: Option<Hitbox>,
    text_area: Bounds<Pixels>,
    line_height: Pixels,
}

impl IntoElement for EditorElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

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
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let theme = cx.theme().clone();
        let colors = theme.editor.clone();
        let scrollbar_color = theme.ui.scrollbar;
        let es = cx.settings().editor.clone();
        let font = gpui::font(SharedString::from(es.font_family.clone()));
        let font_size = px(es.font_size);
        let line_height = px((es.font_size * es.line_height).round());
        let text_system = window.text_system().clone();
        let focused = self.editor.read(cx).focus_handle.is_focused(window);
        let track = Bounds::from_corners(point(bounds.right() - px(SCROLLBAR_W), bounds.top()), bounds.bottom_right());
        let scrollbar_hitbox = window.insert_hitbox(track, HitboxBehavior::Normal);
        let (grabbed, on_minimap) = {
            let e = self.editor.read(cx);
            (e.scrollbar_grab.is_some(), e.drag_minimap)
        };
        let scrollbar_hot = scrollbar_hitbox.is_hovered(window) || (grabbed && !on_minimap);
        // The minimap sits left of the scrollbar, in editors wide enough for it.
        let minimap_rect = (es.minimap && f32::from(bounds.size.width) > 480.).then(|| {
            Bounds::from_corners(
                point(bounds.right() - px(SCROLLBAR_W + MINIMAP_W), bounds.top()),
                point(bounds.right() - px(SCROLLBAR_W), bounds.bottom()),
            )
        });
        let minimap_hitbox = minimap_rect.map(|r| window.insert_hitbox(r, HitboxBehavior::Normal));
        let minimap_hot = minimap_hitbox.as_ref().is_some_and(|h| h.is_hovered(window)) || (grabbed && on_minimap);
        let now = Instant::now();
        let mut caret_moving = false;

        let run = |len: usize, color| TextRun {
            len,
            font: font.clone(),
            color: c(color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shape = |text: String, color| {
            let len = text.len();
            text_system.shape_line(SharedString::from(text), font_size, &[run(len, color)], None)
        };

        let (added, modified, deleted) = (theme.ui.success, theme.ui.warning, theme.ui.error);
        let (diag_error, diag_warning, diag_info) = (theme.ui.error, theme.ui.warning, theme.ui.info);
        self.editor.update(cx, |ed, ecx| {
            ed.sync_syntax();
            ed.sync_hunks();
            let line_count = ed.state.buffer.len_lines();
            let lh = f32::from(line_height);
            let height = f32::from(bounds.size.height);

            let char_w = shape("0".into(), colors.text).width;
            let gutter_w = if let Some(diff) = &ed.diff {
                let chars = diff.gutter.first().map_or(5, |g| g.chars().count()) as f32;
                px(chars * f32::from(char_w) + 30.)
            } else if es.line_numbers {
                let digits = line_count.max(99).to_string().len() as f32;
                px(digits * f32::from(char_w) + 36.)
            } else {
                px(12.)
            };
            let text_right = minimap_rect.map_or(bounds.right(), |r| r.left());
            let text_area =
                Bounds::from_corners(point(bounds.left() + gutter_w, bounds.top()), point(text_right, bounds.bottom()));
            let text_w = f32::from(text_area.size.width);

            // Soft wrap at the width of the text area (never for files over 4 MB).
            let wrap_cols = (es.word_wrap && ed.state.buffer.len_chars() <= 4 << 20).then(|| {
                let scrollbar = if minimap_rect.is_some() { 0. } else { SCROLLBAR_W };
                let usable = text_w - 12. - scrollbar - f32::from(char_w);
                (usable / f32::from(char_w)).floor().max(8.) as usize
            });
            ed.state.set_wrap_width(wrap_cols);
            ed.state.sync_wrap();
            let wrapping = wrap_cols.is_some();
            if wrapping {
                ed.scroll.x = 0.;
            }
            // Found first: it needs `ed` mutably (it caches).
            let conflicts = ed.conflicts();
            let state = &ed.state;
            let buffer = &state.buffer;
            let rows_total = state.visual_rows();

            // Keep the primary cursor in view after edits and movement.
            let head = state.selections().primary().head;
            let (head_line, head_col) = buffer.line_col(head);
            if ed.autoscroll {
                let y = state.visual_row_of(head) as f32 * lh;
                if y < ed.scroll.y {
                    ed.scroll.y = y;
                } else if y + lh > ed.scroll.y + height {
                    ed.scroll.y = y + lh - height;
                }
                if !wrapping {
                    let (txt, map) = display_text(&buffer.line(head_line).to_string(), state.tab_size);
                    let line = DisplayLine::whole(head_line, shape(txt, colors.text), map);
                    let x = f32::from(line.x_for_col(head_col));
                    let margin = f32::from(char_w) * 4.;
                    if x < ed.scroll.x + margin {
                        ed.scroll.x = (x - margin).max(0.);
                    } else if x > ed.scroll.x + text_w - margin {
                        ed.scroll.x = x - text_w + margin;
                    }
                }
                ed.autoscroll = false;
            }
            // Linked editors: take a scroll the other one made since the last
            // frame, unless this one scrolled itself.
            let mut adopted = false;
            if let Some((link, seen)) = ed.scroll_link.as_mut() {
                let shared = link.borrow();
                if shared.seq != *seen && ed.scroll == ed.laid_out_scroll {
                    ed.scroll = shared.scroll;
                    *seen = shared.seq;
                    adopted = true;
                }
            }
            ed.scroll.y = ed.scroll.y.clamp(0., (rows_total.saturating_sub(1)) as f32 * lh);
            if ed.scroll != ed.laid_out_scroll
                && !adopted
                && let Some((link, seen)) = ed.scroll_link.as_mut()
            {
                // Tell the others; they follow when they are next drawn.
                let mut shared = link.borrow_mut();
                shared.seq += 1;
                shared.scroll = ed.scroll;
                *seen = shared.seq;
                let me = ecx.entity_id();
                let others: Vec<gpui::EntityId> = shared.members.iter().copied().filter(|m| *m != me).collect();
                drop(shared);
                // After this frame: a redraw asked for while drawing is dropped.
                ecx.defer(move |cx| {
                    for other in others {
                        cx.notify(other);
                    }
                });
            }
            ed.laid_out_scroll = ed.scroll;

            let first = (ed.scroll.y / lh).floor() as usize;
            let y0 = bounds.top() + px(first as f32 * lh - ed.scroll.y);
            let visible = ((height / lh).ceil() as usize + 1).min(rows_total.saturating_sub(first));
            let text_x = text_area.left() + px(12. - ed.scroll.x);

            let cursor_lines: Vec<usize> = state.selections().iter().map(|s| buffer.char_to_line(s.head)).collect();
            let rope = buffer.rope();
            let first_line = state.row_to_line(first).0;
            let end_line = if visible > 0 { state.row_to_line(first + visible - 1).0 + 1 } else { first_line };
            let view_bytes = rope.line_to_byte(first_line)..rope.line_to_byte(end_line.min(line_count));
            let brackets = match &ed.syntax {
                Some(s) if es.bracket_colors => s.brackets(view_bytes.clone()),
                _ => Vec::new(),
            };
            let mut bracket_ix = 0;
            let mut spans = ed.syntax.as_ref().map(|s| s.highlights(rope, view_bytes.clone())).unwrap_or_default();
            if es.semantic_highlighting && !ed.semantic.is_empty() {
                // The server's classification wins over the grammar's where it has one.
                let (first_char, end_char) = (rope.byte_to_char(view_bytes.start), rope.byte_to_char(view_bytes.end));
                let from = ed.semantic.partition_point(|s| s.range.end <= first_char);
                let top: Vec<ember_syntax::Span> = ed.semantic[from..]
                    .iter()
                    .take_while(|s| s.range.start < end_char)
                    .filter(|s| s.range.end <= rope.len_chars())
                    .map(|s| ember_syntax::Span {
                        range: rope.char_to_byte(s.range.start)..rope.char_to_byte(s.range.end),
                        name: s.name,
                    })
                    .collect();
                spans = overlay_spans(spans, &top);
            }
            let mut span_ix = 0;
            let mut style_cache = HashMap::new();
            let mut lines: Vec<DisplayLine> = Vec::with_capacity(visible);
            let mut text = Vec::with_capacity(visible);
            let mut gutter = Vec::with_capacity(visible);
            // The line being split into rows: its display text, char→byte map and runs.
            let mut current: Option<RowSource> = None;
            for i in 0..visible {
                let row = first + i;
                let (line, seg) = state.row_to_line(row);
                let y = y0 + px(i as f32 * lh);
                if current.as_ref().is_none_or(|c| c.line != line) {
                    let src = buffer.line(line).to_string();
                    let (mut txt, mut map) = display_text(&src, state.tab_size);
                    let mut highlight = Highlight {
                        spans: &spans,
                        next: &mut span_ix,
                        theme: &theme,
                        cache: &mut style_cache,
                        font: &font,
                        brackets: &brackets,
                        next_bracket: &mut bracket_ix,
                    };
                    let mut runs = highlight.runs(&src, &map, rope.line_to_byte(line), colors.text);
                    if es.inlay_hints && !ed.inlay_hints.is_empty() {
                        let line_start = buffer.line_to_char(line);
                        let line_end = line_start + map.len() - 1;
                        let from = ed.inlay_hints.partition_point(|h| h.pos < line_start);
                        let hints: Vec<(usize, &str)> = ed.inlay_hints[from..]
                            .iter()
                            .take_while(|h| h.pos <= line_end)
                            .map(|h| (h.pos - line_start, h.label.as_str()))
                            .collect();
                        if !hints.is_empty() {
                            let style = TextRun {
                                background_color: Some(c(colors.line_number.with_alpha(0x22)).into()),
                                ..run(0, colors.line_number)
                            };
                            insert_hints(&mut txt, &mut map, &mut runs, &hints, &style);
                        }
                    }
                    let indent = match wrap_cols {
                        Some(cols) => {
                            let n = ember_text::wrap::continuation_indent(src.chars(), cols, state.tab_size);
                            char_w * n as f32
                        }
                        None => px(0.),
                    };
                    current = Some(RowSource { line, txt, map, runs, indent });
                }
                let Some(RowSource { txt, map, runs, indent: line_indent, .. }) = current.as_ref() else { continue };
                let indent = if seg == 0 { px(0.) } else { *line_indent };
                let breaks = state.row_breaks(line);
                let start = if seg == 0 { 0 } else { breaks[seg - 1] };
                let last = seg >= breaks.len();
                let end = if last { map.len() - 1 } else { breaks[seg] };
                let (b0, b1) = (map[start], map[end]);
                let shaped = text_system.shape_line(
                    SharedString::from(txt[b0..b1].to_string()),
                    font_size,
                    &slice_runs(runs, b0, b1),
                    None,
                );
                text.push((shaped.clone(), point(text_x + indent, y)));
                if let Some(label) = ed.diff.as_ref().and_then(|d| d.gutter.get(line)).filter(|_| seg == 0) {
                    let num = shape(label.clone(), colors.line_number);
                    let x = bounds.left() + gutter_w - px(18.) - num.width;
                    gutter.push((num, point(x, y)));
                } else if es.line_numbers && seg == 0 && ed.diff.is_none() {
                    let active = cursor_lines.contains(&line);
                    let num = shape(
                        (line + 1).to_string(),
                        if active { colors.line_number_active } else { colors.line_number },
                    );
                    let x = bounds.left() + gutter_w - px(18.) - num.width;
                    gutter.push((num, point(x, y)));
                }
                let char_to_byte = map[start..=end].iter().map(|b| b - b0).collect();
                lines.push(DisplayLine { line, row, y, start, end, last, indent, shaped, char_to_byte });
            }

            let row_top = |row: usize| y0 + px(row as f32 * lh - first as f32 * lh);

            // Diff views: tint added and removed lines across the whole width.
            let mut diff_bg = Vec::new();
            // Debugging: the stopped line is tinted (drawn with the diff tints).
            if let Some(exec) = ed.exec_line {
                for d in lines.iter().filter(|d| d.line == exec) {
                    diff_bg.push(fill(
                        Bounds::new(point(bounds.left(), d.y), size(bounds.size.width, line_height)),
                        c(theme.ui.warning.with_alpha(0x33)),
                    ));
                }
            }
            if let Some(diff) = &ed.diff {
                for d in &lines {
                    let tint = match diff.kinds.get(d.line) {
                        Some(ember_git::RowKind::Added) => Some(added.with_alpha(0x26)),
                        Some(ember_git::RowKind::Removed) => Some(deleted.with_alpha(0x26)),
                        // Rows with nothing on this side are shaded.
                        Some(ember_git::RowKind::Filler) => Some(theme.ui.text_muted.with_alpha(0x14)),
                        _ => None,
                    };
                    if let Some(tint) = tint {
                        diff_bg.push(fill(
                            Bounds::new(point(bounds.left(), d.y), size(bounds.size.width, line_height)),
                            c(tint),
                        ));
                    }
                }
            }

            // Problems shown at the end of their lines: the most severe one per
            // line (first line of its message), and a light tint over the line.
            let mut inline_diagnostics = Vec::new();
            let mut diag_lines: Vec<usize> = Vec::new();
            if es.inline_diagnostics && !ed.diagnostics.is_empty() {
                let per_line = ed.inline_diagnostics();
                for d in lines.iter().filter(|d| d.last) {
                    let Some((severity, message)) = per_line.get(&d.line) else { continue };
                    let color = match severity {
                        Severity::Error => diag_error,
                        Severity::Warning => diag_warning,
                        Severity::Info => diag_info,
                    };
                    let message = message.clone();
                    let first_row = lines.iter().find(|r| r.line == d.line).map_or(d.y, |r| r.y);
                    diff_bg.push(fill(
                        Bounds::from_corners(point(bounds.left(), first_row), point(bounds.right(), d.y + line_height)),
                        c(color.with_alpha(0x14)),
                    ));
                    let run = TextRun {
                        len: message.len(),
                        font: font.clone(),
                        color: c(color.with_alpha(0xb0)).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = text_system.shape_line(SharedString::from(message), font_size, &[run], None);
                    inline_diagnostics.push((shaped, point(text_x + d.indent + d.shaped.width + char_w * 4., d.y)));
                    diag_lines.push(d.line);
                }
            }

            // Inline blame after the end of the cursor's line (its last row),
            // unless a problem is shown there.
            let annotation =
                ed.annotation.as_ref().filter(|(line, _)| !diag_lines.contains(line)).and_then(|(line, text)| {
                    let d = lines.iter().rfind(|d| d.line == *line && d.last)?;
                    let mut f = font.clone();
                    f.style = gpui::FontStyle::Italic;
                    let run = TextRun {
                        len: text.len(),
                        font: f,
                        color: c(colors.line_number).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = text_system.shape_line(SharedString::from(text.clone()), font_size, &[run], None);
                    Some((shaped, point(text_x + d.indent + d.shaped.width + char_w * 4., d.y)))
                });
            // Merge conflicts: the current change tinted like added lines, the
            // incoming one like information, and the actions after each start.
            let mut lenses = Vec::new();
            let mut lens_hits = Vec::new();
            for (ix, conflict) in conflicts.iter().enumerate() {
                let ours_end = conflict.base.unwrap_or(conflict.separator);
                for d in lines.iter().filter(|d| conflict.contains(d.line)) {
                    let (color, alpha) = match d.line {
                        l if l == conflict.start => (added, 0x40),
                        l if l < ours_end => (added, 0x1c),
                        l if l < conflict.separator => (colors.line_number, 0x18),
                        l if l == conflict.separator => continue,
                        l if l == conflict.end => (diag_info, 0x40),
                        _ => (diag_info, 0x1c),
                    };
                    diff_bg.push(fill(
                        Bounds::new(point(bounds.left(), d.y), size(bounds.size.width, line_height)),
                        c(color.with_alpha(alpha)),
                    ));
                }
                let Some(d) = lines.iter().rfind(|d| d.line == conflict.start && d.last) else { continue };
                let mut x = text_x + d.indent + d.shaped.width + char_w * 3.;
                let actions = [
                    (t("conflict.accept_current"), ember_git::Resolution::Current),
                    (t("conflict.accept_incoming"), ember_git::Resolution::Incoming),
                    (t("conflict.accept_both"), ember_git::Resolution::Both),
                ];
                for (i, (label, resolution)) in actions.into_iter().enumerate() {
                    if i > 0 {
                        let bar = shape(" | ".to_string(), colors.line_number);
                        let w = bar.width;
                        lenses.push((bar, point(x, d.y)));
                        x += w;
                    }
                    let shaped = shape(label.to_string(), theme.ui.accent);
                    let w = shaped.width;
                    lens_hits.push((Bounds::new(point(x, d.y), size(w, line_height)), ix, resolution));
                    lenses.push((shaped, point(x, d.y)));
                    x += w;
                }
            }

            let find = |line: usize, col: usize| lines.iter().filter(|d| d.line == line).find(|d| d.contains(col));
            let rows_in = |sl: usize, el: usize| lines.iter().filter(move |d| d.line >= sl && d.line <= el);
            let band = |d: &DisplayLine, x1: Pixels, x2: Pixels| {
                Bounds::from_corners(point(text_x + x1, d.y), point(text_x + x2, d.y + line_height))
            };

            // Indent guides: one line per indentation level; blank lines carry
            // the level of the line above so guides don't break.
            let mut guides = Vec::new();
            let tab = state.tab_size.max(1);
            let mut carry = 0usize;
            let mut indent_of: Option<(usize, usize)> = None;
            for d in &lines {
                let indent = match indent_of {
                    Some((l, n)) if l == d.line => n,
                    _ => {
                        let mut cols = 0usize;
                        let mut blank = true;
                        for ch in buffer.line(d.line).chars() {
                            match ch {
                                ' ' => cols += 1,
                                '\t' => cols += tab - cols % tab,
                                _ => {
                                    blank = false;
                                    break;
                                }
                            }
                        }
                        let n = if blank { carry } else { cols };
                        if !blank {
                            carry = cols;
                        }
                        indent_of = Some((d.line, n));
                        n
                    }
                };
                for level in 0..indent / tab {
                    let x = text_x + char_w * (level * tab) as f32;
                    guides.push(fill(Bounds::new(point(x, d.y), size(px(1.), line_height)), c(colors.indent_guide)));
                }
            }
            // The bracket at the cursor and its partner.
            if focused && let Some((a, b)) = state.matching_bracket() {
                for pos in [a, b] {
                    let (l, col) = buffer.line_col(pos);
                    if let Some(d) = find(l, col) {
                        let (x1, x2) = (d.x_for_col(col), d.x_for_col(col + 1));
                        guides.push(fill(band(d, x1, x2), c(colors.bracket_match)));
                    }
                }
            }

            // Git change markers at the left edge of the gutter.
            let mut markers = Vec::new();
            // Breakpoints: a dot left of the line number; the stopped line gets an arrow-like bar.
            for d in lines.iter().filter(|d| d.start == 0) {
                let dot = px(9.);
                let y = d.y + (line_height - dot) / 2.;
                if let Some((_, mark)) = ed.breakpoints.iter().find(|(l, _)| *l == d.line) {
                    let origin = point(bounds.left() + px(7.), y);
                    // Plain: a dot. Conditional: a dot with a bar across. Logpoint: a rounded square.
                    let radius = if *mark == BreakpointMark::Log { px(2.) } else { dot / 2. };
                    markers.push(fill(Bounds::new(origin, size(dot, dot)), c(theme.ui.error)).corner_radii(radius));
                    if *mark == BreakpointMark::Conditional {
                        let bar = Bounds::new(point(origin.x + px(2.), origin.y + px(4.)), size(dot - px(4.), px(1.)));
                        markers.push(fill(bar, c(theme.editor.background)));
                    }
                }
                if ed.exec_line == Some(d.line) {
                    markers.push(
                        fill(
                            Bounds::new(
                                point(bounds.left() + px(5.), d.y + px(2.)),
                                size(px(3.), line_height - px(4.)),
                            ),
                            c(theme.ui.warning),
                        )
                        .corner_radii(px(1.5)),
                    );
                }
            }
            if let Some((_, hunks)) = &ed.hunks {
                let last_visible = first + visible;
                for h in hunks {
                    let x = bounds.left() + px(2.);
                    let s_row = state.first_row_of_line(h.lines.start);
                    match h.kind {
                        ember_git::HunkKind::Deleted => {
                            if s_row >= first && s_row <= last_visible {
                                let y = row_top(s_row) - px(2.);
                                markers.push(fill(Bounds::new(point(x, y), size(px(6.), px(4.))), c(deleted)));
                            }
                        }
                        kind => {
                            let s = s_row.max(first);
                            let e = state.first_row_of_line(h.lines.end).min(last_visible);
                            if s < e {
                                let color = if kind == ember_git::HunkKind::Added { added } else { modified };
                                markers.push(fill(
                                    Bounds::new(point(x, row_top(s)), size(px(3.), line_height * (e - s) as f32)),
                                    c(color),
                                ));
                            }
                        }
                    }
                }
            }

            // Current line: every row of it that is on screen.
            let current_line = {
                let s = state.first_row_of_line(head_line).max(first);
                let e = state.first_row_of_line(head_line + 1).min(first + visible);
                (es.highlight_current_line && focused && s < e).then(|| {
                    fill(
                        Bounds::new(
                            point(bounds.left(), row_top(s)),
                            size(bounds.size.width, line_height * (e - s) as f32),
                        ),
                        c(colors.current_line),
                    )
                })
            };

            // Other occurrences of the word / selection under the cursor
            // (not while a search is showing its own highlights).
            let mut matches = Vec::new();
            if es.occurrence_highlight
                && focused
                && ed.search_matches.is_empty()
                && let Some((needle, whole)) = state.occurrence_target()
            {
                let mut found: Option<(usize, Vec<Range<usize>>)> = None;
                for d in &lines {
                    if found.as_ref().is_none_or(|f| f.0 != d.line) {
                        let src = buffer.line(d.line).to_string();
                        found = Some((d.line, ember_text::editor::occurrences_in_line(&src, &needle, whole)));
                    }
                    for r in found.as_ref().map(|f| f.1.as_slice()).unwrap_or_default() {
                        if let Some((x1, x2)) = d.span(Some(r.start), Some(r.end), px(0.)) {
                            matches.push(fill(band(d, x1, x2), c(colors.word_highlight)).corner_radii(px(3.)));
                        }
                    }
                }
            }

            // Search highlights on visible lines (matches are sorted by start).
            if !ed.search_matches.is_empty() && !lines.is_empty() {
                let view_start = buffer.line_to_char(first_line);
                let view_end = if end_line < line_count { buffer.line_to_char(end_line) } else { buffer.len_chars() };
                let from = ed.search_matches.partition_point(|m| m.end < view_start);
                for (ix, m) in ed.search_matches.iter().enumerate().skip(from) {
                    if m.start > view_end {
                        break;
                    }
                    let color = if ed.active_match == Some(ix) { colors.find_match_active } else { colors.find_match };
                    let (sl, sc) = buffer.line_col(m.start);
                    let (el, ec) = buffer.line_col(m.end);
                    for d in rows_in(sl, el) {
                        let span = d.span((d.line == sl).then_some(sc), (d.line == el).then_some(ec), char_w * 0.6);
                        if let Some((x1, x2)) = span {
                            matches.push(fill(band(d, x1, x2), c(color)));
                        }
                    }
                }
            }

            // Diagnostics: a thick underline under the affected text.
            let mut squiggles = Vec::new();
            for diag in &ed.diagnostics {
                let color = match diag.severity {
                    Severity::Error => diag_error,
                    Severity::Warning => diag_warning,
                    Severity::Info => diag_info,
                };
                let end = diag.range.end.max(diag.range.start + 1).min(buffer.len_chars().max(diag.range.start));
                let (sl, sc) = buffer.line_col(diag.range.start);
                let (el, ec) = buffer.line_col(end);
                for d in rows_in(sl, el) {
                    let (x1, x2) = match d.span((d.line == sl).then_some(sc), (d.line == el).then_some(ec), px(0.)) {
                        Some(x) => x,
                        // Zero-width (e.g. at the end of a line): mark one cell.
                        None if d.line == sl && d.contains(sc) => (d.x_for_col(sc), d.x_for_col(sc) + char_w),
                        None => continue,
                    };
                    let y = d.y + line_height - px(2.);
                    squiggles.push(fill(
                        Bounds::from_corners(point(text_x + x1, y), point(text_x + x2, y + px(1.5))),
                        c(color),
                    ));
                }
            }

            let mut selections = Vec::new();
            let mut cursors = Vec::new();
            let single = state.selections().len() == 1;
            if !single || !es.smooth_caret {
                ed.caret.reset();
            }
            for sel in state.selections().iter() {
                if !sel.is_empty() {
                    let (sl, sc) = buffer.line_col(sel.start());
                    let (el, ec) = buffer.line_col(sel.end());
                    for d in rows_in(sl, el) {
                        let span = d.span((d.line == sl).then_some(sc), (d.line == el).then_some(ec), char_w * 0.6);
                        if let Some((x1, x2)) = span {
                            selections.push(fill(band(d, x1, x2), c(colors.selection)).corner_radii(px(3.)));
                        }
                    }
                }
                let (hl, hc) = buffer.line_col(sel.head);
                if single && es.smooth_caret {
                    // Glide in document coordinates, then map to the screen.
                    let target = find(hl, hc).map(|d| point(f32::from(d.x_for_col(hc)), d.row as f32 * lh));
                    if let Some(target) = target {
                        let (at, moving) = ed.caret.step(target, buffer.version(), height, now);
                        caret_moving = moving;
                        if focused && (ed.blink_visible || moving) {
                            let origin = point(text_x + px(at.x), bounds.top() + px(at.y - ed.scroll.y));
                            cursors.push(fill(Bounds::new(origin, size(px(2.), line_height)), c(colors.cursor)));
                        }
                    }
                } else if focused
                    && ed.blink_visible
                    && let Some(d) = find(hl, hc)
                {
                    let x = text_x + d.x_for_col(hc);
                    cursors.push(fill(Bounds::new(point(x, d.y), size(px(2.), line_height)), c(colors.cursor)));
                }
            }

            let marked = ed.marked_range.clone().and_then(|r| {
                let (l, sc) = buffer.line_col(r.start);
                let ec = if buffer.char_to_line(r.end) == l { buffer.line_col(r.end).1 } else { buffer.line_len(l) };
                let d = find(l, sc)?;
                let y = d.y + line_height - px(2.);
                Some(fill(
                    Bounds::from_corners(
                        point(text_x + d.x_for_col(sc), y),
                        point(text_x + d.x_for_col(ec.min(d.end)), y + px(1.5)),
                    ),
                    c(colors.cursor),
                ))
            });

            let content_h = rows_total as f32 * lh + height - lh;
            let mut scrollbar = Vec::new();
            let mut geometry = None;
            if content_h > height + 1. {
                let thumb_h = (height * height / content_h).max(24.);
                let max_scroll = (rows_total.saturating_sub(1)) as f32 * lh;
                let t = if max_scroll > 0. { ed.scroll.y / max_scroll } else { 0. };
                let y = bounds.top() + px(t * (height - thumb_h));
                if scrollbar_hot {
                    scrollbar.push(fill(track, c(scrollbar_color.with_alpha(0x10))));
                }
                // The thumb widens and brightens while hovered or dragged.
                let (w, alpha) = if scrollbar_hot { (10., 0x55) } else { (6., (scrollbar_color.0 & 0xFF) as u8) };
                let thumb = Bounds::new(point(bounds.right() - px(2. + w), y), size(px(w), px(thumb_h)));
                scrollbar.push(fill(thumb, c(scrollbar_color.with_alpha(alpha))).corner_radii(px(w / 2.)));
                geometry = Some(ScrollbarGeometry {
                    track,
                    thumb: Bounds::new(point(track.left(), y), size(track.size.width, px(thumb_h))),
                    max_scroll,
                });
            }

            // Overview ruler: where the changes, problems, matches and the
            // cursor are in the whole file, drawn along the scrollbar track.
            let mut ruler = Vec::new();
            {
                let span = content_h.max(height);
                let y_of = |row: usize| bounds.top() + px(row as f32 * lh / span * height);
                let h_of = |rows: usize| px((rows as f32 * lh / span * height).max(2.));
                let right = bounds.right();
                if let Some((_, hunks)) = &ed.hunks {
                    for h in hunks {
                        let color = match h.kind {
                            ember_git::HunkKind::Added => added,
                            ember_git::HunkKind::Modified => modified,
                            ember_git::HunkKind::Deleted => deleted,
                        };
                        let s_row = state.first_row_of_line(h.lines.start);
                        let n = state.first_row_of_line(h.lines.end).saturating_sub(s_row).max(1);
                        ruler.push(fill(
                            Bounds::new(point(right - px(SCROLLBAR_W), y_of(s_row)), size(px(3.), h_of(n))),
                            c(color),
                        ));
                    }
                }
                let mut last_y = None;
                for m in ed.search_matches.iter().take(20_000) {
                    let y = y_of(state.visual_row_of(m.start));
                    if last_y == Some(y) {
                        continue;
                    }
                    last_y = Some(y);
                    ruler.push(fill(
                        Bounds::new(point(right - px(9.), y), size(px(4.), px(2.))),
                        c(colors.find_match_active),
                    ));
                }
                for d in &ed.diagnostics {
                    let color = match d.severity {
                        Severity::Error => diag_error,
                        Severity::Warning => diag_warning,
                        Severity::Info => continue,
                    };
                    let row = state.visual_row_of(d.range.start.min(buffer.len_chars()));
                    ruler.push(fill(Bounds::new(point(right - px(4.), y_of(row)), size(px(4.), px(3.))), c(color)));
                }
                ruler.push(fill(
                    Bounds::new(
                        point(right - px(SCROLLBAR_W), y_of(state.visual_row_of(head))),
                        size(px(SCROLLBAR_W), px(2.)),
                    ),
                    c(colors.cursor.with_alpha(0x99)),
                ));
            }

            // Minimap: the code in miniature, with a slider over the visible part.
            let mut minimap = Vec::new();
            let mut minimap_geometry = None;
            if let Some(mb) = minimap_rect {
                let mh = MINIMAP_LINE_H;
                let cap = ((height / mh).floor() as usize).max(2);
                let max_scroll = (rows_total.saturating_sub(1)) as f32 * lh;
                let ratio = if max_scroll > 0. { (ed.scroll.y / max_scroll).clamp(0., 1.) } else { 0. };
                let (mm_first, room) = if line_count > cap {
                    (((line_count - cap) as f32 * ratio).round() as usize, Some((cap - 1) as f32 * mh))
                } else {
                    (0, None)
                };
                let count = cap.min(line_count - mm_first);
                let max_cols = ((MINIMAP_W - 10.) / MINIMAP_CHAR_W) as usize;
                let key = (buffer.version(), mm_first, count, theme.name.clone());
                if ed.minimap_cache.as_ref().is_none_or(|c| c.key != key) {
                    let blocks = minimap_blocks(
                        buffer,
                        ed.syntax.as_ref(),
                        mm_first,
                        count,
                        state.tab_size,
                        max_cols,
                        &theme,
                        &font,
                    );
                    ed.minimap_cache = Some(MinimapCache { key, blocks });
                }
                minimap.push(fill(Bounds::new(mb.origin, size(px(1.), mb.size.height)), c(colors.indent_guide)));
                let x0 = mb.left() + px(8.);
                if let Some(cache) = &ed.minimap_cache {
                    for &(row, col, len, color) in &cache.blocks {
                        if col >= max_cols {
                            continue;
                        }
                        let w = len.min(max_cols - col) as f32 * MINIMAP_CHAR_W;
                        let origin = point(x0 + px(col as f32 * MINIMAP_CHAR_W), mb.top() + px(row as f32 * mh));
                        minimap.push(fill(Bounds::new(origin, size(px(w), px(mh - 1.))), color));
                    }
                }
                // The minimap shows lines; with wrapping, the line at the top of the view.
                let top_line = if wrapping { first_line as f32 } else { ed.scroll.y / lh };
                let slider_y = mb.top() + px((top_line - mm_first as f32) * mh);
                let slider = Bounds::new(point(mb.left(), slider_y), size(mb.size.width, px(height / lh * mh)));
                let alpha = if minimap_hot { 0x30 } else { 0x16 };
                minimap.push(fill(slider, c(scrollbar_color.with_alpha(alpha))));
                minimap_geometry = Some(MinimapGeometry { bounds: mb, slider, room, max_scroll, line_height: lh });
            }

            if caret_moving {
                window.request_animation_frame();
            }
            ed.layout = Some(LayoutSnapshot {
                bounds,
                gutter_right: text_area.left(),
                scrollbar: geometry,
                minimap: minimap_geometry,
                text_x,
                line_height,
                lines,
                lenses: lens_hits,
            });
            ed.painted_focused = focused;

            Prepaint {
                background: fill(bounds, c(colors.background)),
                diff_bg,
                annotation,
                lenses,
                inline_diagnostics,
                current_line,
                markers,
                squiggles,
                guides,
                matches,
                selections,
                marked,
                text,
                gutter,
                cursors,
                scrollbar,
                ruler,
                scrollbar_hitbox,
                minimap,
                minimap_hitbox,
                text_area,
                line_height,
            }
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        window.paint_quad(p.background.clone());
        for q in p.diff_bg.drain(..) {
            window.paint_quad(q);
        }
        if let Some(q) = p.current_line.take() {
            window.paint_quad(q);
        }
        let lh = p.line_height;
        window.with_content_mask(Some(ContentMask { bounds: p.text_area }), |window| {
            for q in p.guides.drain(..) {
                window.paint_quad(q);
            }
            for q in p.matches.drain(..) {
                window.paint_quad(q);
            }
            for q in p.selections.drain(..) {
                window.paint_quad(q);
            }
            for (line, origin) in &p.text {
                line.paint(*origin, lh, window, cx).ok();
            }
            if let Some((text, origin)) = &p.annotation {
                text.paint(*origin, lh, window, cx).ok();
            }
            for (text, origin) in &p.lenses {
                text.paint(*origin, lh, window, cx).ok();
            }
            for (text, origin) in &p.inline_diagnostics {
                text.paint(*origin, lh, window, cx).ok();
            }
            for q in p.squiggles.drain(..) {
                window.paint_quad(q);
            }
            if let Some(q) = p.marked.take() {
                window.paint_quad(q);
            }
            for q in p.cursors.drain(..) {
                window.paint_quad(q);
            }
        });
        for (num, origin) in &p.gutter {
            num.paint(*origin, lh, window, cx).ok();
        }
        for q in p.markers.drain(..) {
            window.paint_quad(q);
        }
        if let Some(hitbox) = &p.minimap_hitbox {
            window.with_content_mask(Some(ContentMask { bounds: hitbox.bounds }), |window| {
                for q in p.minimap.drain(..) {
                    window.paint_quad(q);
                }
            });
            window.set_cursor_style(CursorStyle::Arrow, hitbox);
        }
        for q in p.scrollbar.drain(..).chain(p.ruler.drain(..)) {
            window.paint_quad(q);
        }
        window.set_cursor_style(CursorStyle::Arrow, &p.scrollbar_hitbox);

        // Repaint when the pointer enters or leaves the scrollbar, and keep
        // dragging the thumb even when the pointer leaves the editor.
        let hitbox = p.scrollbar_hitbox.clone();
        let minimap_hitbox = p.minimap_hitbox.clone();
        let hovered = move |window: &Window| {
            hitbox.is_hovered(window) || minimap_hitbox.as_ref().is_some_and(|h| h.is_hovered(window))
        };
        let was_hovered = hovered(window);
        let editor = self.editor.clone();
        let dragging = editor.read(cx).scrollbar_grab.is_some();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if dragging {
                editor.update(cx, |e, cx| e.drag_scrollbar(ev.position.y, cx));
            } else if hovered(window) != was_hovered {
                window.refresh();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{CARET_GLIDE, CaretAnim, display_text, insert_hints, overlay_spans};

    #[test]
    fn semantic_spans_win_over_grammar_spans() {
        let span = |a: usize, b: usize, name: &'static str| ember_syntax::Span { range: a..b, name };
        let show = |v: Vec<ember_syntax::Span>| {
            v.into_iter().map(|s| (s.range.start, s.range.end, s.name)).collect::<Vec<_>>()
        };
        // Grammar: `variable` 0..10, `keyword` 12..15, `string` 20..30.
        let base = vec![span(0, 10, "variable"), span(12, 15, "keyword"), span(20, 30, "string")];
        // Server: a parameter inside the first, one across the gap into the keyword,
        // one in plain text, and one inside the string.
        let top = [span(2, 4, "parameter"), span(9, 13, "function"), span(16, 18, "type"), span(22, 24, "escape")];
        assert_eq!(
            show(overlay_spans(base, &top)),
            [
                (0, 2, "variable"),
                (2, 4, "parameter"),
                (4, 9, "variable"),
                (9, 13, "function"),
                (13, 15, "keyword"),
                (16, 18, "type"),
                (20, 22, "string"),
                (22, 24, "escape"),
                (24, 30, "string"),
            ]
        );
        // A top span covering several base spans replaces them all.
        let base = vec![span(0, 2, "a"), span(3, 5, "b"), span(6, 8, "c")];
        assert_eq!(show(overlay_spans(base, &[span(1, 7, "t")])), [(0, 1, "a"), (1, 7, "t"), (7, 8, "c")]);
        // Nothing on top: unchanged.
        assert_eq!(show(overlay_spans(vec![span(0, 1, "a")], &[])), [(0, 1, "a")]);
    }

    use gpui::point;
    use std::time::Instant;

    #[test]
    fn inlay_hints_are_spliced_into_the_display_text() {
        let run = |len: usize, color: u32| gpui::TextRun {
            len,
            font: gpui::font("Consolas"),
            color: gpui::rgb(color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // "let x = f(1)" with a type hint after `x` and a parameter hint before `1`.
        let (mut txt, mut map) = display_text("let x = f(1)", 4);
        let mut runs = vec![run(4, 1), run(8, 2)];
        insert_hints(&mut txt, &mut map, &mut runs, &[(5, ": i32"), (10, "n: ")], &run(0, 9));
        assert_eq!(txt, "let x: i32 = f(n: 1)");
        // Columns before a hint keep their bytes; the hinted column and later ones move past it.
        assert_eq!(map, [0, 1, 2, 3, 4, 10, 11, 12, 13, 14, 18, 19, 20]);
        let lens: Vec<(usize, u32)> =
            runs.iter().map(|r| (r.len, if r.color == gpui::rgb(9).into() { 9 } else { 0 })).collect();
        assert_eq!(lens, [(4, 0), (1, 0), (5, 9), (5, 0), (3, 9), (2, 0)]);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), txt.len());
        // A hint at the end of the line.
        let (mut txt, mut map) = display_text("x", 4);
        let mut runs = vec![run(1, 1)];
        insert_hints(&mut txt, &mut map, &mut runs, &[(1, " // end")], &run(0, 9));
        assert_eq!((txt.as_str(), map), ("x // end", vec![0, 8]));
        assert_eq!(runs.iter().map(|r| r.len).collect::<Vec<_>>(), [1, 7]);
    }

    #[test]
    fn minimap_blocks_follow_words() {
        let buffer = ember_text::Buffer::from_text("fn main() {\n\tlet x = 1;\n}");
        let theme = ember_theme::ember_dark();
        let font = gpui::font("Consolas");
        let blocks = super::minimap_blocks(&buffer, None, 0, 3, 4, 80, &theme, &font);
        let cells: Vec<(usize, usize, usize)> = blocks.iter().map(|&(r, c, l, _)| (r, c, l)).collect();
        assert_eq!(
            cells,
            vec![(0, 0, 2), (0, 3, 6), (0, 10, 1), (1, 4, 3), (1, 8, 1), (1, 10, 1), (1, 12, 2), (2, 0, 1)],
            "tabs expand to the tab size; blanks split blocks"
        );
        let only_first = super::minimap_blocks(&buffer, None, 1, 1, 4, 5, &theme, &font);
        assert_eq!(only_first.iter().map(|b| (b.0, b.1, b.2)).collect::<Vec<_>>(), vec![(0, 4, 3)], "range and width");
    }

    #[test]
    fn caret_glides_on_moves_but_not_while_typing() {
        let t0 = Instant::now();
        let mut caret = CaretAnim::default();
        let (at, moving) = caret.step(point(0., 0.), 1, 500., t0);
        assert_eq!((at, moving), (point(0., 0.), false), "first frame: no glide");

        // Arrow key: same buffer version, so the caret glides.
        let (at, moving) = caret.step(point(100., 0.), 1, 500., t0);
        assert!(moving && at.x < 100.);
        let half = t0 + CARET_GLIDE / 2;
        let (mid, _) = caret.step(point(100., 0.), 1, 500., half);
        assert!(mid.x > 0. && mid.x < 100., "part-way at half time: {mid:?}");
        let (end, moving) = caret.step(point(100., 0.), 1, 500., t0 + CARET_GLIDE);
        assert_eq!((end, moving), (point(100., 0.), false));

        // Typing bumps the version: jump straight there.
        let (at, moving) = caret.step(point(108., 0.), 2, 500., t0 + CARET_GLIDE);
        assert_eq!((at, moving), (point(108., 0.), false));

        // Far jumps (beyond max_jump) don't glide either.
        let (at, moving) = caret.step(point(0., 9000.), 2, 500., t0 + CARET_GLIDE);
        assert_eq!((at, moving), (point(0., 9000.), false));
    }

    #[test]
    fn tabs_expand_to_stops() {
        let (text, map) = display_text("\tab\tc", 4);
        assert_eq!(text, "    ab  c");
        assert_eq!(map, vec![0, 4, 5, 6, 8, 9]);
    }

    #[test]
    fn multibyte_map() {
        let (text, map) = display_text("é🔥", 4);
        assert_eq!(text, "é🔥");
        assert_eq!(map, vec![0, 2, 6]);
    }

    #[test]
    fn brackets_take_their_depth_colour() {
        let theme = ember_theme::ember_dark();
        let src = "f(a[b], \"(\");";
        let mut syntax = ember_syntax::Syntax::new(ember_syntax::grammar("rust").unwrap());
        let rope = ropey::Rope::from_str(src);
        assert!(syntax.reparse(&rope));
        let brackets = syntax.brackets(0..rope.len_bytes());
        let spans = syntax.highlights(&rope, 0..rope.len_bytes());
        let font = gpui::font("Cascadia Code");
        let (mut next, mut next_bracket, mut cache) = (0, 0, std::collections::HashMap::new());
        let mut h = super::Highlight {
            spans: &spans,
            next: &mut next,
            theme: &theme,
            cache: &mut cache,
            font: &font,
            brackets: &brackets,
            next_bracket: &mut next_bracket,
        };
        let (_, map) = display_text(src, 4);
        let runs = h.runs(src, &map, 0, theme.editor.text);
        // The colour of each character, by walking the runs.
        let mut colours = Vec::new();
        for run in &runs {
            colours.extend(std::iter::repeat_n(run.color, run.len));
        }
        let colour_at = |ch: usize| colours[ch];
        let depth = |d: usize| gpui::Hsla::from(crate::theme::c(theme.editor.brackets[d]));
        assert_eq!(colour_at(1), depth(0), "( outer");
        assert_eq!(colour_at(3), depth(1), "[ nested");
        assert_eq!(colour_at(5), depth(1), "] nested");
        assert_eq!(colour_at(11), depth(0), ") outer");
        assert_ne!(colour_at(9), depth(0), "a bracket inside a string keeps the string colour");
    }
}
