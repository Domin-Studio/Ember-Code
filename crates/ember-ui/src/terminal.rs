//! The terminal panel: tabs of shells, each painted on an exact cell grid.

use crate::find::{FindBar, FindEvent};
use crate::theme::{ActiveTheme, c};
use ember_i18n::{t, tf};
use ember_terminal::{
    CellView, CursorShape, FindStatus, Key, Palette, Profile, Rgb, SearchOptions, Snapshot, TermSize, Terminal,
    TerminalEvent,
};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, Corner, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId, IntoElement,
    KeyBinding, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, NoAction, PaintQuad, Pixels,
    Point, Render, ScrollWheelEvent, ShapedLine, SharedString, Style, Subscription, Task, TextRun, UTF16Selection,
    Window, anchored, deferred, div, fill, point, prelude::*, px, relative, size, svg,
};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

/// Output stops changing for this long before a task's terminal is searched for problems.
const SCAN_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

/// A task's terminal: its output is searched for problems with `matcher`.
pub struct TaskOutput {
    pub name: String,
    pub matcher: crate::problem_matchers::Matcher,
    pub background: Option<crate::problem_matchers::Background>,
    /// Relative paths in the output are relative to this folder.
    pub root: PathBuf,
}

const PADDING: f32 = 6.;

gpui::actions!(terminal, [SplitTerminal, FocusNextPane, FocusPreviousPane, FindInTerminal]);

/// Keys the shell needs that are global shortcuts elsewhere: inside a
/// terminal they go to the program (Ctrl+W deletes a word, Ctrl+B moves
/// back, Ctrl+T swaps characters…). Palette, Go to File, tab switching and Quit still work, and
/// Ctrl+F searches the terminal's output, as in VS Code.
pub fn bind_keys(cx: &mut App) {
    let t = Some("Terminal");
    // As in VS Code: Ctrl+Shift+5 splits, Alt+←/→ moves between panes.
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-5", SplitTerminal, t),
        KeyBinding::new("alt-right", FocusNextPane, t),
        KeyBinding::new("alt-left", FocusPreviousPane, t),
    ]);
    cx.bind_keys(
        ["ctrl-w", "ctrl-b", "ctrl-n", "ctrl-o", "ctrl-h", "ctrl-k", "ctrl-t", "f3", "shift-f3"]
            .into_iter()
            .map(|k| KeyBinding::new(k, NoAction, t)),
    );
    cx.bind_keys([KeyBinding::new("ctrl-f", FindInTerminal, t)]);
}

fn rgb(c: Rgb) -> gpui::Hsla {
    gpui::rgb(c.to_u32()).into()
}

fn tab_title<'a>(title: &'a str, profile: &'a str) -> &'a str {
    let t = title.trim();
    let is_exe_path = t.contains(['\\', '/']) && t.to_ascii_lowercase().ends_with(".exe");
    if t.is_empty() || is_exe_path { profile } else { t }
}

// ------------------------------------------------------------------ view

pub enum TerminalViewEvent {
    TitleChanged,
    Exited,
    /// Enter in a program's terminal after it ended: close the tab.
    Close,
    /// Ctrl+click on a file path: open it (1-based line and column).
    OpenFile(PathBuf, Option<usize>, Option<usize>),
    /// The process could not be started.
    Failed(String),
    /// The problems now found in a task's output: task name, tool, problems.
    TaskProblems(String, String, Vec<crate::problem_matchers::TaskProblem>),
}

/// A terminal that is never drawn (its panel hidden) still starts after this long.
const START_ANYWAY: std::time::Duration = std::time::Duration::from_millis(1000);

/// What a link in the output points to, once checked.
#[derive(Clone, Debug, PartialEq)]
enum LinkTarget {
    Url(String),
    File(PathBuf, Option<usize>, Option<usize>),
}

pub struct TerminalView {
    terminal: Terminal,
    title: String,
    focus_handle: FocusHandle,
    /// Cell size and grid origin from the last paint (for mouse → cell).
    cell: (Pixels, Pixels),
    origin: Point<Pixels>,
    selecting: bool,
    /// The button held down while the program has the mouse, and the last
    /// cell reported (motion is reported once per cell).
    mouse_held: Option<ember_terminal::MouseButton>,
    mouse_cell: Option<(usize, usize)>,
    /// Folder the shell started in (for relative paths in its output).
    cwd: Option<PathBuf>,
    /// The link under the pointer while Ctrl is held: row, columns, target.
    hover_link: Option<(usize, Range<usize>, LinkTarget)>,
    /// A program (not a shell): keep the tab after it ends so its output can be read.
    pub keep_open_on_exit: bool,
    /// Set when the process has ended (with its exit code, if known).
    exited: Option<Option<i32>>,
    /// A task's terminal: where problems are looked for, the pending search
    /// and what it last found.
    task_output: Option<Arc<TaskOutput>>,
    scan_pending: bool,
    last_problems: Option<Vec<crate::problem_matchers::TaskProblem>>,
    _events: Task<()>,
    _start_anyway: Option<Task<()>>,
    #[cfg(test)]
    pub(crate) sent: Vec<Vec<u8>>,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TerminalView {
    /// Starts the shell, then creates the view around it.
    pub fn spawn(profile: Profile, cwd: Option<PathBuf>, cx: &mut App) -> std::io::Result<Entity<Self>> {
        let (tx, rx) = futures::channel::mpsc::unbounded::<TerminalEvent>();
        let scrollback = cx.settings().terminal.scrollback;
        let size = TermSize { cols: 80, rows: 24, cell_width: 8, cell_height: 16 };
        let title = profile.name.clone();
        // The process starts at the first paint, at the size it is shown at:
        // resizing a Windows console right after a program started can lose
        // the output of programs that end at once.
        let terminal = Terminal::spawn_deferred(profile, cwd.clone(), size, scrollback, move |e| {
            let _ = tx.unbounded_send(e);
        });
        Ok(cx.new(|cx| {
            let mut view = Self::with_terminal(terminal, title, rx, cx);
            view.cwd = cwd;
            view._start_anyway = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(START_ANYWAY).await;
                this.update(cx, |view, cx| view.start(cx)).ok();
            }));
            view
        }))
    }

    fn with_terminal(
        terminal: Terminal,
        title: String,
        mut rx: futures::channel::mpsc::UnboundedReceiver<TerminalEvent>,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(first) = rx.next().await {
                // Coalesce bursts of output into one repaint.
                let mut batch = vec![first];
                while let Ok(e) = rx.try_recv() {
                    batch.push(e);
                }
                let alive = this.update(cx, |this, cx| {
                    for e in batch {
                        match e {
                            TerminalEvent::Wakeup | TerminalEvent::Bell => {}
                            TerminalEvent::Title(t) => {
                                if !t.is_empty() {
                                    this.title = t;
                                    cx.emit(TerminalViewEvent::TitleChanged);
                                }
                            }
                            TerminalEvent::Exited(code) => {
                                this.exited = Some(code);
                                cx.emit(TerminalViewEvent::Exited)
                            }
                        }
                    }
                    this.output_changed(cx);
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        });
        Self {
            terminal,
            title,
            focus_handle: cx.focus_handle(),
            cell: (px(8.), px(16.)),
            origin: point(px(0.), px(0.)),
            selecting: false,
            mouse_held: None,
            mouse_cell: None,
            cwd: None,
            hover_link: None,
            keep_open_on_exit: false,
            exited: None,
            task_output: None,
            scan_pending: false,
            last_problems: None,
            _events: events,
            _start_anyway: None,
            #[cfg(test)]
            sent: Vec::new(),
        }
    }

    /// Makes this the terminal of a task whose output is searched for problems
    /// (None: it stops being one).
    pub fn set_task_output(&mut self, output: Option<TaskOutput>) {
        self.task_output = output.map(Arc::new);
        self.last_problems = None;
    }

    pub fn task_name(&self) -> Option<&str> {
        self.task_output.as_ref().map(|o| o.name.as_str())
    }

    /// New output: once it pauses, a task's output is searched for problems
    /// (in the background) and any change is reported.
    pub(crate) fn output_changed(&mut self, cx: &mut Context<Self>) {
        if self.task_output.is_none() || self.scan_pending {
            return;
        }
        self.scan_pending = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SCAN_DELAY).await;
            let Ok(Some((lines, output))) = this.update(cx, |this, _| {
                this.scan_pending = false;
                this.task_output.clone().map(|o| (this.terminal.logical_lines(), o))
            }) else {
                return;
            };
            let search = output.clone();
            let found = cx
                .background_executor()
                .spawn(async move {
                    let run = match &search.background {
                        Some(bg) => bg.last_run(&lines)?,
                        None => &lines[..],
                    };
                    Some(crate::problem_matchers::find_problems(&search.matcher, run, &search.root))
                })
                .await;
            let Some(found) = found else { return };
            this.update(cx, |this, cx| {
                let current = this.task_output.as_ref().is_some_and(|o| Arc::ptr_eq(o, &output));
                if current && this.last_problems.as_ref() != Some(&found) {
                    this.last_problems = Some(found.clone());
                    cx.emit(TerminalViewEvent::TaskProblems(output.name.clone(), output.matcher.owner().into(), found));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Starts the process now if it hasn't started (at the current size).
    fn start(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.terminal.start() {
            self.failed(e, cx);
        }
    }

    fn failed(&mut self, error: std::io::Error, cx: &mut Context<Self>) {
        self.exited = Some(None);
        cx.emit(TerminalViewEvent::Failed(error.to_string()));
    }

    /// The tab label: the program's title, unless that's just the path of an
    /// executable (Windows consoles default to it), then the profile name.
    pub fn title(&self) -> &str {
        tab_title(&self.title, &self.terminal.profile.name)
    }

    fn send_key(&mut self, key: Key, ctrl: bool, alt: bool, shift: bool) -> bool {
        #[cfg(test)]
        if let Some(b) = ember_terminal::key_bytes(key, ctrl, alt, shift, false) {
            self.sent.push(b);
        }
        self.terminal.clear_selection();
        self.terminal.press(key, ctrl, alt, shift)
    }

    /// Searches the output and scrollback for `pattern` (empty: stop searching).
    pub fn set_search(&mut self, pattern: &str, options: SearchOptions, cx: &mut Context<Self>) -> Result<(), String> {
        let result = self.terminal.set_search(pattern, options);
        cx.notify();
        result
    }

    /// Selects the next match (`down`: newer output) and scrolls to it.
    pub fn find(&mut self, down: bool, cx: &mut Context<Self>) -> Option<FindStatus> {
        let found = self.terminal.find(down);
        cx.notify();
        found
    }

    /// Selects the newest match (for a new or changed query) and scrolls to it.
    pub fn find_newest(&mut self, cx: &mut Context<Self>) -> Option<FindStatus> {
        self.terminal.clear_selection();
        self.find(false, cx)
    }

    /// The match count of the search, and which match is selected.
    pub fn search_status(&self) -> Option<FindStatus> {
        self.terminal.search_status()
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.terminal.clear_search();
        self.terminal.clear_selection();
        cx.notify();
    }

    /// The selected text, if any (seeds the find bar).
    pub fn selection(&self) -> Option<String> {
        self.terminal.selected_text()
    }

    /// Types `text` into the shell as if the user had.
    pub fn send_text(&mut self, text: &str) {
        #[cfg(test)]
        self.sent.push(text.as_bytes().to_vec());
        self.terminal.clear_selection();
        self.terminal.type_text(text);
    }

    fn copy(&self, cx: &mut App) -> bool {
        match self.terminal.selected_text() {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
            #[cfg(test)]
            self.sent.push(text.as_bytes().to_vec());
            self.terminal.paste(&text);
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.exited.is_some() {
            // The program has ended: Enter closes the tab; nothing else goes anywhere.
            if ev.keystroke.key == "enter" {
                cx.emit(TerminalViewEvent::Close);
            }
            cx.stop_propagation();
            return;
        }
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let key = ks.key.as_str();
        let handled = match (m.control, m.shift, key) {
            (true, true, "c") => {
                self.copy(cx);
                true
            }
            (true, _, "v") | (false, true, "insert") => {
                self.paste(cx);
                true
            }
            // Ctrl+C copies when there's a selection, otherwise interrupts.
            (true, false, "c") if self.copy(cx) => {
                self.terminal.clear_selection();
                true
            }
            _ => {
                // AltGr (Ctrl+Alt) produces characters on many layouts: let them arrive as text.
                let altgr_char = m.control && m.alt && ks.key_char.as_ref().is_some_and(|c| !c.is_empty());
                match Key::from_name(key) {
                    Some(Key::Char(_)) if (!m.control && !m.alt) || altgr_char => false,
                    Some(k) => self.send_key(k, m.control, m.alt, m.shift),
                    None => false,
                }
            }
        };
        if handled {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn cell_at(&self, p: Point<Pixels>) -> (usize, usize, bool) {
        let (w, h) = self.cell;
        let x = f32::from(p.x - self.origin.x).max(0.) / f32::from(w);
        let y = f32::from(p.y - self.origin.y).max(0.) / f32::from(h);
        let size = self.terminal.size();
        let col = (x.floor() as usize).min(size.cols.saturating_sub(1));
        let row = (y.floor() as usize).min(size.rows.saturating_sub(1));
        (row, col, x.fract() > 0.5)
    }

    /// The checked link at a cell: addresses always, paths only if the file exists.
    fn link_at(&self, row: usize, col: usize) -> Option<(usize, Range<usize>, LinkTarget)> {
        let text = self.terminal.row_text(row);
        let (cols, link) = ember_terminal::link_at(&text, col)?;
        let target = match link {
            ember_terminal::Link::Url(url) => LinkTarget::Url(url),
            ember_terminal::Link::File { path, line, col } => {
                let p = PathBuf::from(&path);
                let full = if p.is_absolute() { p } else { self.cwd.as_ref()?.join(p) };
                if !full.is_file() {
                    return None;
                }
                LinkTarget::File(full, line, col)
            }
        };
        Some((row, cols, target))
    }

    /// Updates the underlined link for the pointer at `p` (only with Ctrl/Cmd held).
    fn update_hover_link(&mut self, p: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        let link = if held && !self.selecting {
            let (row, col, _) = self.cell_at(p);
            self.link_at(row, col)
        } else {
            None
        };
        if link != self.hover_link {
            self.hover_link = link;
            cx.notify();
        }
    }

    fn open_link(&mut self, target: LinkTarget, cx: &mut Context<Self>) {
        match target {
            LinkTarget::Url(url) => cx.open_url(&url),
            LinkTarget::File(path, line, col) => cx.emit(TerminalViewEvent::OpenFile(path, line, col)),
        }
    }

    #[cfg(test)]
    pub(crate) fn link_target_for_test(&self, row: usize, col: usize) -> Option<String> {
        self.link_at(row, col).map(|(_, _, t)| match t {
            LinkTarget::Url(u) => u,
            LinkTarget::File(p, l, c) => format!("{}:{}:{}", p.display(), l.unwrap_or(0), c.unwrap_or(0)),
        })
    }

    #[cfg(test)]
    pub(crate) fn exited_for_test(&self) -> Option<Option<i32>> {
        self.exited
    }

    /// Starts keeping a copy of what is sent to the program (tests only).
    #[cfg(test)]
    pub(crate) fn record_input_for_test(&self) {
        self.terminal.record_input_for_test();
    }

    #[cfg(test)]
    pub(crate) fn recorded_input_for_test(&self) -> Vec<Vec<u8>> {
        self.terminal.recorded_input_for_test()
    }

    #[cfg(test)]
    pub(crate) fn cell_for_test(&self) -> (Pixels, Pixels) {
        self.cell
    }

    #[cfg(test)]
    pub(crate) fn selection_for_test(&self) -> Option<String> {
        self.terminal.selected_text()
    }

    /// The window position of the middle of a screen cell (tests only).
    #[cfg(test)]
    pub(crate) fn cell_center_for_test(&self, row: usize, col: usize) -> Point<Pixels> {
        let (w, h) = self.cell;
        point(self.origin.x + w * (col as f32 + 0.5), self.origin.y + h * (row as f32 + 0.5))
    }

    #[cfg(test)]
    pub(crate) fn feed_for_test(&self, bytes: &[u8]) {
        self.terminal.feed_for_test(bytes);
    }

    #[cfg(test)]
    pub(crate) fn screen_for_test(&self) -> String {
        self.terminal.screen_text()
    }

    fn mouse_mods(m: &gpui::Modifiers) -> ember_terminal::MouseModifiers {
        ember_terminal::MouseModifiers { shift: m.shift, alt: m.alt, ctrl: m.control }
    }

    /// Gives a press to the program if it has asked for the mouse. Shift held
    /// keeps the mouse for selecting, as in other terminals.
    fn report_press(&mut self, button: ember_terminal::MouseButton, ev: &MouseDownEvent) -> bool {
        if ev.modifiers.shift {
            return false;
        }
        let (row, col, _) = self.cell_at(ev.position);
        let mods = Self::mouse_mods(&ev.modifiers);
        if !self.terminal.report_mouse(Some(button), ember_terminal::MouseAction::Press, row, col, mods) {
            return false;
        }
        // A click the program gets ends any selection, as in xterm.
        self.terminal.clear_selection();
        self.mouse_held = Some(button);
        self.mouse_cell = Some((row, col));
        true
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        // Ctrl+click (Cmd+click on macOS) opens a link instead of selecting.
        if ev.modifiers.secondary() {
            let (row, col, _) = self.cell_at(ev.position);
            if let Some((_, _, target)) = self.link_at(row, col) {
                self.open_link(target, cx);
                return;
            }
        }
        if self.report_press(ember_terminal::MouseButton::Left, ev) {
            return;
        }
        let (row, col, right) = self.cell_at(ev.position);
        self.terminal.start_selection(row, col, right, ev.click_count >= 2);
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.update_hover_link(ev.position, ev.modifiers.secondary(), cx);
        if !self.selecting && !ev.modifiers.shift && self.terminal.wants_mouse() {
            let (row, col, _) = self.cell_at(ev.position);
            if self.mouse_cell != Some((row, col)) {
                self.mouse_cell = Some((row, col));
                let held = self.mouse_held.filter(|_| ev.dragging() || ev.pressed_button.is_some());
                let mods = Self::mouse_mods(&ev.modifiers);
                self.terminal.report_mouse(held, ember_terminal::MouseAction::Move, row, col, mods);
            }
            return;
        }
        if self.selecting && ev.dragging() {
            let (row, col, right) = self.cell_at(ev.position);
            self.terminal.update_selection(row, col, right);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, ev: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(button) = self.mouse_held.take() {
            let (row, col, _) = self.cell_at(ev.position);
            let mods = Self::mouse_mods(&ev.modifiers);
            self.terminal.report_mouse(Some(button), ember_terminal::MouseAction::Release, row, col, mods);
            return;
        }
        self.selecting = false;
        if self.terminal.selected_text().is_none() {
            self.terminal.clear_selection();
        }
        cx.notify();
    }

    /// Right-click: copy the selection, or paste if there is none.
    fn on_right_click(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        if self.report_press(ember_terminal::MouseButton::Right, ev) {
            return;
        }
        if self.copy(cx) {
            self.terminal.clear_selection();
        } else {
            self.paste(cx);
        }
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dy = f32::from(ev.delta.pixel_delta(window.line_height()).y);
        let lines = (dy / f32::from(self.cell.1)).round() as i32;
        if lines == 0 {
            return;
        }
        if !ev.modifiers.shift && self.terminal.wants_mouse() {
            let (row, col, _) = self.cell_at(ev.position);
            let button =
                if lines > 0 { ember_terminal::MouseButton::WheelUp } else { ember_terminal::MouseButton::WheelDown };
            let mods = Self::mouse_mods(&ev.modifiers);
            for _ in 0..lines.unsigned_abs().min(20) {
                self.terminal.report_mouse(Some(button), ember_terminal::MouseAction::Press, row, col, mods);
            }
            return;
        }
        if self.terminal.is_alt_screen() {
            // Full-screen programs scroll with the arrow keys.
            let key = if lines > 0 { Key::Up } else { Key::Down };
            for _ in 0..lines.unsigned_abs().min(20) {
                self.terminal.press(key, false, false, false);
            }
        } else {
            self.terminal.scroll(lines);
        }
        cx.notify();
    }

    fn palette(cx: &App) -> Palette {
        let theme = cx.theme();
        let mut p = match theme.appearance {
            ember_theme::Appearance::Light => Palette::light(),
            ember_theme::Appearance::Dark => Palette::dark(),
        };
        let to_rgb = |col: ember_theme::Color| Rgb::hex(col.0 >> 8);
        p.background = to_rgb(theme.ui.panel);
        p.foreground = to_rgb(theme.editor.text);
        p.cursor = to_rgb(theme.editor.cursor);
        p
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if !text.is_empty() {
            self.send_text(text);
            cx.notify();
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        // IME composition is committed through `replace_text_in_range`.
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element)
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(ElementId::from(("terminal", cx.entity_id())))
            .debug_selector(|| "terminal-view".into())
            .key_context("Terminal")
            .track_focus(&self.focus_handle)
            .size_full()
            .cursor(if self.hover_link.is_some() { gpui::CursorStyle::PointingHand } else { gpui::CursorStyle::IBeam })
            .on_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(|this, ev: &gpui::ModifiersChangedEvent, window, cx| {
                this.update_hover_link(window.mouse_position(), ev.modifiers.secondary(), cx)
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, ev: &MouseDownEvent, window, _| {
                    window.focus(&this.focus_handle);
                    this.report_press(ember_terminal::MouseButton::Middle, ev);
                }),
            )
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(TerminalElement { view: cx.entity() }))
            .when_some(self.exited.filter(|_| self.keep_open_on_exit), |d, code| {
                let ui = cx.theme().ui.clone();
                let text = match code {
                    Some(code) => tf("terminal.exited_code", &[("code", &code)]),
                    None => t("terminal.exited").to_string(),
                };
                d.child(
                    div()
                        .flex_none()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(c(ui.border))
                        .bg(c(ui.surface))
                        .text_xs()
                        .text_color(c(if code.is_some_and(|c| c != 0) { ui.error } else { ui.text_muted }))
                        .child(text),
                )
            })
    }
}

// ------------------------------------------------------------------ element

struct TerminalElement {
    view: Entity<TerminalView>,
}

pub struct TerminalPrepaint {
    background: PaintQuad,
    quads: Vec<PaintQuad>,
    text: Vec<(ShapedLine, Point<Pixels>)>,
    overlay: Vec<PaintQuad>,
    /// The character under a block cursor, drawn in the background colour on top.
    cursor_glyph: Option<(ShapedLine, Point<Pixels>)>,
    line_height: Pixels,
}

impl IntoElement for TerminalElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

#[derive(Clone, Copy, PartialEq)]
struct RunStyle {
    fg: Rgb,
    bold: bool,
    italic: bool,
    underline: bool,
    strikeout: bool,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = TerminalPrepaint;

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
    ) -> TerminalPrepaint {
        let palette = TerminalView::palette(cx);
        let selection_color = cx.theme().editor.selection;
        let (match_color, current_match_color) = (cx.theme().editor.find_match, cx.theme().editor.find_match_active);
        let settings = cx.settings();
        let font = gpui::font(SharedString::from(settings.editor.font_family.clone()));
        let font_size = px(settings.terminal.font_size);
        let line_height = px((settings.terminal.font_size * 1.3).round());
        let text_system = window.text_system().clone();
        let focused = self.view.read(cx).focus_handle.is_focused(window);

        let run = |len: usize, style: RunStyle| {
            let mut f = font.clone();
            if style.bold {
                f.weight = gpui::FontWeight::BOLD;
            }
            if style.italic {
                f.style = gpui::FontStyle::Italic;
            }
            TextRun {
                len,
                font: f,
                color: rgb(style.fg),
                background_color: None,
                underline: style.underline.then(|| gpui::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(rgb(style.fg)),
                    wavy: false,
                }),
                strikethrough: style
                    .strikeout
                    .then(|| gpui::StrikethroughStyle { thickness: px(1.), color: Some(rgb(style.fg)) }),
            }
        };
        let cell_w = text_system
            .shape_line(
                SharedString::from("M"),
                font_size,
                &[run(
                    1,
                    RunStyle { fg: palette.foreground, bold: false, italic: false, underline: false, strikeout: false },
                )],
                None,
            )
            .width;

        let origin = point(bounds.left() + px(PADDING), bounds.top() + px(PADDING));
        let cols = ((f32::from(bounds.size.width) - 2. * PADDING) / f32::from(cell_w)).floor().max(2.) as usize;
        let rows = ((f32::from(bounds.size.height) - 2. * PADDING) / f32::from(line_height)).floor().max(1.) as usize;

        let snapshot: Snapshot = self.view.update(cx, |view, cx| {
            view.cell = (cell_w, line_height);
            view.origin = origin;
            // A program that has ended can't redraw: resizing would lose its output.
            if view.exited.is_none()
                && let Err(e) = view.terminal.resize(TermSize {
                    cols,
                    rows,
                    cell_width: f32::from(cell_w).round() as u16,
                    cell_height: f32::from(line_height).round() as u16,
                })
            {
                view.failed(e, cx);
            }
            view.terminal.snapshot(&palette)
        });

        let cell_origin =
            |row: usize, col: usize| point(origin.x + cell_w * col as f32, origin.y + line_height * row as f32);
        let mut quads = Vec::new();
        let mut text = Vec::new();
        let mut overlay = Vec::new();
        let mut cursor_glyph = None;
        for (r, row) in snapshot.rows.iter().enumerate() {
            // Backgrounds: merge runs of equal colour.
            let mut c0 = 0;
            while c0 < row.len() {
                let bg = row[c0].bg;
                let mut c1 = c0 + 1;
                while c1 < row.len() && row[c1].bg == bg {
                    c1 += 1;
                }
                if bg != palette.background {
                    quads.push(fill(
                        Bounds::new(cell_origin(r, c0), size(cell_w * (c1 - c0) as f32, line_height)),
                        rgb(bg),
                    ));
                }
                c0 = c1;
            }
            // Search matches, then the selection (a selected match is the current one).
            let kind = |cell: &CellView| match (cell.found, cell.selected) {
                (true, true) => Some(current_match_color),
                (true, false) => Some(match_color),
                (false, true) => Some(selection_color),
                (false, false) => None,
            };
            let mut c0 = 0;
            while c0 < row.len() {
                let Some(color) = kind(&row[c0]) else {
                    c0 += 1;
                    continue;
                };
                let mut c1 = c0 + 1;
                while c1 < row.len() && kind(&row[c1]) == Some(color) {
                    c1 += 1;
                }
                overlay.push(fill(
                    Bounds::new(cell_origin(r, c0), size(cell_w * (c1 - c0) as f32, line_height)),
                    c(color),
                ));
                c0 = c1;
            }
            // Text: one shaped segment per style run, split at non-ASCII so
            // every glyph lands exactly on its cell.
            let mut col = 0;
            while col < row.len() {
                let cell: &CellView = &row[col];
                if cell.spacer || (cell.c == ' ' && !cell.underline && !cell.strikeout) {
                    col += 1;
                    continue;
                }
                let style = RunStyle {
                    fg: cell.fg,
                    bold: cell.bold,
                    italic: cell.italic,
                    underline: cell.underline,
                    strikeout: cell.strikeout,
                };
                let mut s = String::new();
                let start = col;
                if !cell.c.is_ascii() {
                    s.push(cell.c);
                    col += if cell.wide { 2 } else { 1 };
                } else {
                    while col < row.len() {
                        let c2 = &row[col];
                        let st = RunStyle {
                            fg: c2.fg,
                            bold: c2.bold,
                            italic: c2.italic,
                            underline: c2.underline,
                            strikeout: c2.strikeout,
                        };
                        if !c2.c.is_ascii() || c2.spacer || st != style {
                            break;
                        }
                        s.push(c2.c);
                        col += 1;
                    }
                }
                let trimmed = if style.underline || style.strikeout { s.as_str() } else { s.trim_end() };
                if !trimmed.is_empty() {
                    let shaped = text_system.shape_line(
                        SharedString::from(trimmed.to_string()),
                        font_size,
                        &[run(trimmed.len(), style)],
                        None,
                    );
                    text.push((shaped, cell_origin(r, start)));
                }
            }
        }
        // The link under the pointer (Ctrl held) is underlined.
        if let Some((row, cols, _)) = &self.view.read(cx).hover_link
            && *row < snapshot.rows.len()
        {
            let at = cell_origin(*row, cols.start);
            let w = cell_w * (cols.end - cols.start) as f32;
            overlay.push(fill(
                Bounds::new(point(at.x, at.y + line_height - px(2.)), size(w, px(1.))),
                c(cx.theme().ui.accent),
            ));
        }
        if let Some((r, col, shape)) = snapshot.cursor {
            let at = cell_origin(r, col);
            let wide = snapshot.rows[r][col].wide;
            let w = cell_w * if wide { 2. } else { 1. };
            let color = rgb(palette.cursor);
            match (focused, shape) {
                (true, CursorShape::Block) => {
                    overlay.push(fill(Bounds::new(at, size(w, line_height)), color));
                    let ch = snapshot.rows[r][col].c;
                    if ch != ' ' {
                        let style = RunStyle {
                            fg: palette.background,
                            bold: false,
                            italic: false,
                            underline: false,
                            strikeout: false,
                        };
                        let s = ch.to_string();
                        let shaped = text_system.shape_line(
                            SharedString::from(s.clone()),
                            font_size,
                            &[run(s.len(), style)],
                            None,
                        );
                        cursor_glyph = Some((shaped, at));
                    }
                }
                (true, CursorShape::Beam) => overlay.push(fill(Bounds::new(at, size(px(2.), line_height)), color)),
                (true, CursorShape::Underline) => {
                    overlay.push(fill(Bounds::new(point(at.x, at.y + line_height - px(2.)), size(w, px(2.))), color))
                }
                (false, _) => {
                    // Hollow block when the terminal isn't focused.
                    let t = px(1.);
                    overlay.push(fill(Bounds::new(at, size(w, t)), color));
                    overlay.push(fill(Bounds::new(point(at.x, at.y + line_height - t), size(w, t)), color));
                    overlay.push(fill(Bounds::new(at, size(t, line_height)), color));
                    overlay.push(fill(Bounds::new(point(at.x + w - t, at.y), size(t, line_height)), color));
                }
            }
        }
        TerminalPrepaint {
            background: fill(bounds, rgb(palette.background)),
            quads,
            text,
            overlay,
            cursor_glyph,
            line_height,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut TerminalPrepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus_handle.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(p.background.clone());
            for q in p.quads.drain(..) {
                window.paint_quad(q);
            }
            // Text, then selection and cursor, then the glyph under a block cursor.
            for (line, origin) in &p.text {
                line.paint(*origin, p.line_height, window, cx).ok();
            }
            for q in p.overlay.drain(..) {
                window.paint_quad(q);
            }
            if let Some((line, origin)) = &p.cursor_glyph {
                line.paint(*origin, p.line_height, window, cx).ok();
            }
        });
    }
}

// ------------------------------------------------------------------ panel

pub enum TerminalPanelEvent {
    /// The last terminal closed.
    Empty,
    Error(String),
    /// Open a file at a 1-based line and column (from a Ctrl+click).
    OpenFile(PathBuf, Option<usize>, Option<usize>),
    /// The problems found in a task's output: task name, tool, problems.
    TaskProblems(String, String, Vec<crate::problem_matchers::TaskProblem>),
}

/// One terminal in the panel. Terminals with the same `tab` are panes shown
/// side by side under one tab, and sit next to each other in the list.
struct Pane {
    view: Entity<TerminalView>,
    tab: usize,
    _sub: Subscription,
}

pub struct TerminalPanel {
    terminals: Vec<Pane>,
    /// The focused terminal (an index into `terminals`).
    active: usize,
    cwd: Option<PathBuf>,
    profiles: Vec<Profile>,
    profile_menu: Option<Point<Pixels>>,
    /// The find bar over the active terminal (Ctrl+F), once opened.
    find: Option<(Entity<FindBar>, Subscription)>,
    find_visible: bool,
}

impl EventEmitter<TerminalPanelEvent> for TerminalPanel {}

impl TerminalPanel {
    pub fn new(cwd: Option<PathBuf>, _: &mut Context<Self>) -> Self {
        Self {
            terminals: Vec::new(),
            active: 0,
            cwd,
            profiles: ember_terminal::detect_profiles(),
            profile_menu: None,
            find: None,
            find_visible: false,
        }
    }

    /// Opens the find bar over the active terminal, seeded with its selection.
    fn on_find(&mut self, _: &FindInTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.active_view() else { return };
        let bar = match &self.find {
            Some((bar, _)) => bar.clone(),
            None => {
                let bar = cx.new(FindBar::new);
                let sub = cx.subscribe_in(&bar, window, |this, _, ev: &FindEvent, window, cx| match ev {
                    FindEvent::Closed => {
                        this.find_visible = false;
                        this.focus_active(window, cx);
                        cx.notify();
                    }
                });
                self.find = Some((bar.clone(), sub));
                bar
            }
        };
        let seed = view.read(cx).selection().filter(|s| !s.contains('\n') && s.chars().count() <= 200);
        self.find_visible = true;
        bar.update(cx, |b, cx| {
            b.set_terminal(Some(view), cx);
            b.focus_query(seed, window, cx);
        });
        cx.notify();
    }

    /// Points a visible find bar at the active terminal (after switching tabs).
    fn retarget_find(&mut self, cx: &mut Context<Self>) {
        if let Some((bar, _)) = &self.find {
            let view = self.active_view().filter(|_| self.find_visible);
            if view.is_none() {
                self.find_visible = false;
            }
            bar.update(cx, |b, cx| b.set_terminal(view, cx));
        }
    }

    #[cfg(test)]
    pub(crate) fn view_for_test(&self, ix: usize) -> Entity<TerminalView> {
        self.terminals[ix].view.clone()
    }

    #[cfg(test)]
    pub(crate) fn find_bar_for_test(&self) -> Option<Entity<FindBar>> {
        self.find.as_ref().filter(|_| self.find_visible).map(|(b, _)| b.clone())
    }

    pub fn set_cwd(&mut self, cwd: Option<PathBuf>) {
        self.cwd = cwd;
    }

    pub fn is_empty(&self) -> bool {
        self.terminals.is_empty()
    }

    pub fn active_view(&self) -> Option<Entity<TerminalView>> {
        self.terminals.get(self.active).map(|p| p.view.clone())
    }

    /// Index ranges of `terminals` that share a tab, in tab order.
    fn tabs(&self) -> Vec<Range<usize>> {
        let mut tabs: Vec<Range<usize>> = Vec::new();
        for (i, pane) in self.terminals.iter().enumerate() {
            match tabs.last_mut() {
                Some(r) if self.terminals[r.start].tab == pane.tab => r.end = i + 1,
                _ => tabs.push(i..i + 1),
            }
        }
        tabs
    }

    /// The panes of the active terminal's tab.
    fn active_tab(&self) -> Range<usize> {
        self.tabs().into_iter().find(|r| r.contains(&self.active)).unwrap_or(0..0)
    }

    /// Focuses terminal `ix` (a pane or another tab).
    pub(crate) fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.terminals.len() {
            self.active = ix;
            self.retarget_find(cx);
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// Splits the active terminal: a new shell beside it in the same tab.
    fn on_split(&mut self, _: &SplitTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.terminals.get(self.active).map(|p| p.tab) else { return };
        self.open(None, Some(tab), None, window, cx);
    }

    fn on_focus_next_pane(&mut self, _: &FocusNextPane, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.active_tab();
        if tab.len() > 1 {
            let next = if self.active + 1 < tab.end { self.active + 1 } else { tab.start };
            self.activate(next, window, cx);
        }
    }

    fn on_focus_previous_pane(&mut self, _: &FocusPreviousPane, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.active_tab();
        if tab.len() > 1 {
            let prev = if self.active > tab.start { self.active - 1 } else { tab.end - 1 };
            self.activate(prev, window, cx);
        }
    }

    /// The tabs and their panes (titles), and which terminal has focus (tests only).
    #[cfg(test)]
    pub(crate) fn layout_for_test(&self, cx: &App) -> (Vec<Vec<String>>, usize) {
        let tabs = self
            .tabs()
            .into_iter()
            .map(|r| self.terminals[r].iter().map(|p| p.view.read(cx).title().to_string()).collect())
            .collect();
        (tabs, self.active)
    }

    /// Opens a new terminal with the default shell and runs `command` in it.
    pub fn run_command(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.new_terminal(None, window, cx);
        if let Some(view) = self.active_view() {
            let line = format!("{command}\r");
            view.update(cx, |v, _| v.send_text(&line));
        }
    }

    /// Runs a task's command in a new terminal; with `output`, the terminal's
    /// output is searched for problems, and an earlier run's terminal stops
    /// being searched.
    pub fn run_task(&mut self, command: &str, output: Option<TaskOutput>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(o) = &output {
            for p in &self.terminals {
                if p.view.read(cx).task_name() == Some(o.name.as_str()) {
                    p.view.update(cx, |v, _| v.set_task_output(None));
                }
            }
        }
        let before = self.terminals.len();
        self.run_command(command, window, cx);
        if self.terminals.len() > before
            && let Some(view) = self.active_view()
        {
            view.update(cx, |v, _| v.set_task_output(output));
        }
    }

    /// Opens a terminal with `profile` (or the `terminal.shell` setting) and focuses it.
    /// Runs a program (not a shell) in a new tab that stays after it ends, so
    /// its output can be read; Enter then closes it.
    pub fn run_program(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        self.run_program_in(profile, None, window, cx);
    }

    /// Like [`Self::run_program`], in `cwd` (else the folder). Returns
    /// whether the tab opened.
    pub fn run_program_in(
        &mut self,
        profile: Profile,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let before = self.terminals.len();
        self.open(Some(profile), None, cwd, window, cx);
        if self.terminals.len() > before
            && let Some(view) = self.active_view()
        {
            view.update(cx, |v, _| v.keep_open_on_exit = true);
            return true;
        }
        false
    }

    pub fn new_terminal(&mut self, profile: Option<Profile>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(profile, None, None, window, cx);
    }

    /// Starts a terminal in a new tab, or as a pane of tab `split` (right of
    /// the active pane).
    fn open(
        &mut self,
        profile: Option<Profile>,
        split: Option<usize>,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.profile_menu = None;
        let profile =
            profile.or_else(|| ember_terminal::resolve_profile(&cx.settings().terminal.shell, &self.profiles));
        let Some(profile) = profile else {
            cx.emit(TerminalPanelEvent::Error(t("terminal.no_shell").into()));
            return;
        };
        let name = profile.name.clone();
        let cwd = cwd.or_else(|| self.cwd.clone());
        let view = match TerminalView::spawn(profile, cwd, cx) {
            Ok(v) => v,
            Err(e) => {
                cx.emit(TerminalPanelEvent::Error(tf("terminal.couldnt_start", &[("name", &name), ("error", &e)])));
                return;
            }
        };
        let sub = cx.subscribe(&view, |this, view, ev: &TerminalViewEvent, cx| match ev {
            TerminalViewEvent::TitleChanged => cx.notify(),
            TerminalViewEvent::Exited if view.read(cx).keep_open_on_exit => cx.notify(),
            TerminalViewEvent::Exited | TerminalViewEvent::Close => this.remove(&view, cx),
            TerminalViewEvent::OpenFile(path, line, col) => {
                cx.emit(TerminalPanelEvent::OpenFile(path.clone(), *line, *col))
            }
            TerminalViewEvent::TaskProblems(name, owner, problems) => {
                cx.emit(TerminalPanelEvent::TaskProblems(name.clone(), owner.clone(), problems.clone()))
            }
            TerminalViewEvent::Failed(error) => {
                let name = view.read(cx).title.clone();
                cx.emit(TerminalPanelEvent::Error(tf("terminal.couldnt_start", &[("name", &name), ("error", error)])));
                this.remove(&view, cx);
            }
        });
        window.focus(&view.focus_handle(cx));
        let (ix, tab) = match split {
            Some(tab) => (self.active + 1, tab),
            None => (self.terminals.len(), self.terminals.iter().map(|p| p.tab + 1).max().unwrap_or(0)),
        };
        self.terminals.insert(ix, Pane { view, tab, _sub: sub });
        self.active = ix;
        self.retarget_find(cx);
        cx.notify();
    }

    fn remove(&mut self, view: &Entity<TerminalView>, cx: &mut Context<Self>) {
        if let Some(ix) = self.terminals.iter().position(|p| p.view == *view) {
            // Dropping the view stops its shell; dropping the subscription detaches it.
            let tab = self.terminals.remove(ix).tab;
            let same_tab = |i: usize| self.terminals.get(i).is_some_and(|p| p.tab == tab);
            if self.active == ix {
                // Focus stays in the tab: the pane to the left, else the one to the right.
                if ix > 0 && same_tab(ix - 1) {
                    self.active = ix - 1;
                } else if !same_tab(ix) {
                    self.active = ix.saturating_sub(1);
                }
            } else if self.active > ix {
                self.active -= 1;
            }
            self.active = self.active.min(self.terminals.len().saturating_sub(1));
            self.retarget_find(cx);
            if self.terminals.is_empty() {
                cx.emit(TerminalPanelEvent::Empty);
            }
            cx.notify();
        }
    }

    pub fn kill_active(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.active_view() {
            self.remove(&view, cx);
        }
    }

    pub fn focus_active(&self, window: &mut Window, cx: &App) {
        if let Some(view) = self.active_view() {
            window.focus(&view.focus_handle(cx));
        }
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let icon_button = |id: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .px_1()
                .h(px(22.))
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(c(ui.hover)))
        };
        let find_bar = self.find.as_ref().filter(|_| self.find_visible).map(|(b, _)| b.clone());
        div()
            .on_action(cx.listener(Self::on_split))
            .on_action(cx.listener(Self::on_focus_next_pane))
            .on_action(cx.listener(Self::on_focus_previous_pane))
            .on_action(cx.listener(Self::on_find))
            .flex()
            .flex_col()
            .size_full()
            .bg(c(ui.panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(30.))
                    .px_2()
                    .text_xs()
                    .border_b_1()
                    .border_color(c(ui.border))
                    .child(div().flex().items_center().gap_1().children(self.tabs().into_iter().enumerate().map(
                        |(k, r)| {
                            let active = r.contains(&self.active);
                            // The focused pane's title (or the first pane's), and the pane count.
                            let ix = if active { self.active } else { r.start };
                            let title = self.terminals[ix].view.read(cx).title().to_string();
                            let title = if r.len() > 1 { format!("{title} ({})", r.len()) } else { title };
                            div()
                                .id(("term-tab", k))
                                .px_2()
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .rounded_sm()
                                .cursor_pointer()
                                .when(active, |d| d.bg(c(ui.list_selected)).text_color(c(ui.text)))
                                .when(!active, |d| d.text_color(c(ui.text_muted)).hover(|s| s.bg(c(ui.hover))))
                                .child(SharedString::from(title))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.active = ix;
                                    this.retarget_find(cx);
                                    this.focus_active(window, cx);
                                    cx.notify();
                                }))
                        },
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .text_color(c(ui.text_muted))
                            .child(
                                icon_button("term-new")
                                    .child("+")
                                    .on_click(cx.listener(|this, _, window, cx| this.new_terminal(None, window, cx))),
                            )
                            .child(
                                icon_button("term-profiles")
                                    .child(
                                        svg().path("icons/chevron-down.svg").size(px(12.)).text_color(c(ui.text_muted)),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                            this.profile_menu = Some(ev.position);
                                            cx.stop_propagation();
                                            cx.notify();
                                        }),
                                    ),
                            )
                            .child(
                                icon_button("term-split")
                                    .child(svg().path("icons/split.svg").size(px(13.)).text_color(c(ui.text_muted)))
                                    .tooltip(crate::ui_kit::tooltip(t("terminal.split"), Some("ctrl-shift-5")))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.on_split(&SplitTerminal, window, cx)),
                                    ),
                            )
                            .child(
                                icon_button("term-kill")
                                    .child(svg().path("icons/close.svg").size(px(12.)).text_color(c(ui.text_muted)))
                                    .on_click(cx.listener(|this, _, _, cx| this.kill_active(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child({
                        // The panes of the active tab, side by side.
                        let tab = self.active_tab();
                        let first = tab.start;
                        div().flex().flex_1().min_w_0().h_full().children(tab.map(|ix| {
                            div()
                                .id(("term-pane", ix))
                                .debug_selector(move || format!("term-pane-{ix}"))
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .when(ix > first, |d| d.border_l_1().border_color(c(ui.border)))
                                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                                    if this.active != ix {
                                        this.active = ix;
                                        this.retarget_find(cx);
                                        cx.notify();
                                    }
                                }))
                                .child(self.terminals[ix].view.clone())
                        }))
                    })
                    .when_some(find_bar, |d, bar| d.child(div().absolute().top(px(6.)).right(px(18.)).child(bar))),
            )
            .when_some(self.profile_menu, |d, pos| {
                d.child(
                    deferred(
                        anchored().position(pos).anchor(Corner::TopRight).snap_to_window().child(
                            div()
                                .id("term-profile-menu")
                                .occlude()
                                .min_w(px(200.))
                                .py_1()
                                .rounded_md()
                                .bg(c(ui.surface_raised))
                                .border_1()
                                .border_color(c(ui.border))
                                .shadow_lg()
                                .text_sm()
                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                    this.profile_menu = None;
                                    cx.notify();
                                }))
                                .children(self.profiles.iter().enumerate().map(|(ix, p)| {
                                    let profile = p.clone();
                                    div()
                                        .id(("term-profile", ix))
                                        .px_3()
                                        .py_1()
                                        .mx_1()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(ui.list_selected)))
                                        .child(SharedString::from(p.name.clone()))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.new_terminal(Some(profile.clone()), window, cx)
                                        }))
                                })),
                        ),
                    )
                    .with_priority(1),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tab_titles() {
        let exe = r"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe";
        assert_eq!(super::tab_title(exe, "Windows PowerShell"), "Windows PowerShell");
        assert_eq!(super::tab_title("vim notes.md", "bash"), "vim notes.md");
        assert_eq!(super::tab_title("  ", "bash"), "bash");
    }
}
