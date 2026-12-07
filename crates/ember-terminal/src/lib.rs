//! The integrated terminal, independent of the UI: a shell in a pseudo-terminal
//! (ConPTY on Windows), VT emulation by `alacritty_terminal`, key encoding and
//! a render snapshot the UI paints.

mod keys;
mod links;
mod mouse;
mod palette;
mod profiles;

pub use keys::{Key, key_bytes};
pub use links::{Link, link_at, links_in};
pub use mouse::{MouseAction, MouseButton, MouseEncoding, MouseModifiers, mouse_report};
pub use palette::{Palette, Rgb};
pub use profiles::{Profile, detect_profiles, resolve_profile};

use alacritty_terminal::event::{Event as AlacEvent, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Direction};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::CursorShape as AlacCursorShape;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// What the UI hears from a running terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// New output; repaint.
    Wakeup,
    Title(String),
    Bell,
    /// The shell exited (exit code if known).
    Exited(Option<i32>),
}

type Callback = Arc<dyn Fn(TerminalEvent) + Send + Sync>;

#[derive(Clone)]
struct Listener {
    callback: Callback,
    /// Set right after the event loop starts; used to answer the terminal's
    /// own queries (cursor position reports etc.).
    pty: Arc<OnceLock<EventLoopSender>>,
    size: Arc<FairMutex<WindowSize>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: AlacEvent) {
        let reply = |text: String| {
            if let Some(tx) = self.pty.get() {
                let _ = tx.send(Msg::Input(Cow::Owned(text.into_bytes())));
            }
        };
        match event {
            AlacEvent::Wakeup => (self.callback)(TerminalEvent::Wakeup),
            AlacEvent::Title(t) => (self.callback)(TerminalEvent::Title(t)),
            AlacEvent::ResetTitle => (self.callback)(TerminalEvent::Title(String::new())),
            AlacEvent::Bell => (self.callback)(TerminalEvent::Bell),
            AlacEvent::PtyWrite(text) => reply(text),
            AlacEvent::TextAreaSizeRequest(format) => reply(format(*self.size.lock())),
            AlacEvent::ChildExit(status) => (self.callback)(TerminalEvent::Exited(status.code())),
            AlacEvent::Exit => (self.callback)(TerminalEvent::Exited(None)),
            // Programs may not read or set the clipboard (OSC 52) or query colours silently.
            AlacEvent::ClipboardStore(..)
            | AlacEvent::ClipboardLoad(..)
            | AlacEvent::ColorRequest(..)
            | AlacEvent::MouseCursorDirty
            | AlacEvent::CursorBlinkingChange => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TermSize {
    pub cols: usize,
    pub rows: usize,
    /// Cell size in pixels (reported to programs that ask).
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

impl TermSize {
    fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.rows.min(u16::MAX as usize) as u16,
            num_cols: self.cols.min(u16::MAX as usize) as u16,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
}

/// One cell, colours resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellView {
    pub c: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    /// First half of a double-width character.
    pub wide: bool,
    /// Second half of a double-width character (draw nothing).
    pub spacer: bool,
    pub selected: bool,
    /// Part of a match of the active search ([`Terminal::set_search`]).
    pub found: bool,
}

/// How [`Terminal::set_search`] matches text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    /// Only whole words (ASCII word boundaries).
    pub whole_word: bool,
    /// The pattern is a regular expression, not plain text.
    pub regex: bool,
}

/// Where [`Terminal::find`] landed: match `index` (1-based, counted from
/// the top of the scrollback) of `total`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindStatus {
    pub index: usize,
    pub total: usize,
}

/// Matches counted at most (the count shows as "10000+" beyond).
pub const MAX_FIND_MATCHES: usize = 10_000;

/// Everything needed to paint the visible screen.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub size: TermSize,
    pub rows: Vec<Vec<CellView>>,
    /// Row and column of the cursor on screen, if visible.
    pub cursor: Option<(usize, usize, CursorShape)>,
    /// How far the view is scrolled back (0 = following output).
    pub display_offset: usize,
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    /// None until the process has started (see [`Terminal::spawn_deferred`]).
    notifier: Option<Notifier>,
    size: TermSize,
    window_size: Arc<FairMutex<WindowSize>>,
    pub profile: Profile,
    /// How to start the process, until it has started.
    pending: Option<tty::Options>,
    listener: Listener,
    /// Input sent before the process started, delivered when it does.
    early_input: std::sync::Mutex<Vec<Vec<u8>>>,
    /// A copy of all input sent, while recording (tests).
    recorded: std::sync::Mutex<Option<Vec<Vec<u8>>>>,
    /// The active search, if any.
    search: std::sync::Mutex<Option<RegexSearch>>,
}

impl Terminal {
    /// Starts `profile` in `cwd`. `on_event` is called from the terminal's I/O thread.
    pub fn spawn(
        profile: Profile,
        cwd: Option<PathBuf>,
        size: TermSize,
        scrollback: usize,
        on_event: impl Fn(TerminalEvent) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let mut t = Self::spawn_deferred(profile, cwd, size, scrollback, on_event);
        t.start()?;
        Ok(t)
    }

    /// Like [`Terminal::spawn`], but the process starts at the first
    /// [`Terminal::resize`] (or [`Terminal::start`]), so it begins at the size
    /// it is shown at. Resizing a Windows console right after a program
    /// started can lose the output of programs that end at once.
    pub fn spawn_deferred(
        profile: Profile,
        cwd: Option<PathBuf>,
        size: TermSize,
        scrollback: usize,
        on_event: impl Fn(TerminalEvent) + Send + Sync + 'static,
    ) -> Self {
        let mut env = HashMap::new();
        env.insert("TERM".to_string(), "xterm-256color".to_string());
        env.insert("COLORTERM".to_string(), "truecolor".to_string());
        env.insert("TERM_PROGRAM".to_string(), "ember-code".to_string());
        env.extend(profile.env.iter().cloned());
        let options = tty::Options {
            shell: Some(tty::Shell::new(profile.program.clone(), profile.args.clone())),
            working_directory: cwd.filter(|d| d.is_dir()),
            drain_on_exit: true,
            env,
            #[cfg(windows)]
            escape_args: true,
        };
        let window_size = Arc::new(FairMutex::new(size.window_size()));
        let listener =
            Listener { callback: Arc::new(on_event), pty: Arc::new(OnceLock::new()), size: window_size.clone() };
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));
        Self {
            term,
            notifier: None,
            size,
            window_size,
            profile,
            pending: Some(options),
            listener,
            early_input: Default::default(),
            recorded: Default::default(),
            search: Default::default(),
        }
    }

    /// Whether the process has started.
    pub fn started(&self) -> bool {
        self.notifier.is_some()
    }

    /// Starts the process at the current size (nothing if it already runs),
    /// then delivers any input sent before.
    pub fn start(&mut self) -> std::io::Result<()> {
        let Some(options) = self.pending.take() else { return Ok(()) };
        let pty = tty::new(&options, self.size.window_size(), 0)?;
        let event_loop = EventLoop::new(self.term.clone(), self.listener.clone(), pty, true, false)?;
        let sender = event_loop.channel();
        let _ = self.listener.pty.set(sender.clone());
        event_loop.spawn();
        let notifier = Notifier(sender);
        for bytes in std::mem::take(&mut *self.early_input.lock().unwrap_or_else(|e| e.into_inner())) {
            notifier.notify(bytes);
        }
        self.notifier = Some(notifier);
        Ok(())
    }

    pub fn size(&self) -> TermSize {
        self.size
    }

    /// Sends raw bytes (already encoded input) to the shell.
    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        // Typing jumps back to the live screen, like other terminals.
        self.term.lock().scroll_display(Scroll::Bottom);
        self.send(bytes.into().into_owned());
    }

    /// Delivers input to the process (queued until it starts).
    fn send(&self, bytes: Vec<u8>) {
        if let Some(log) = self.recorded.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            log.push(bytes.clone());
        }
        match &self.notifier {
            Some(n) => n.notify(bytes),
            None => self.early_input.lock().unwrap_or_else(|e| e.into_inner()).push(bytes),
        }
    }

    /// Starts keeping a copy of the input sent to the process (for tests).
    #[doc(hidden)]
    pub fn record_input_for_test(&self) {
        *self.recorded.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
    }

    /// The input sent since the last call (while recording).
    #[doc(hidden)]
    pub fn recorded_input_for_test(&self) -> Vec<Vec<u8>> {
        self.recorded.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Processes `bytes` as if the program had printed them (for tests).
    #[doc(hidden)]
    pub fn feed_for_test(&self, bytes: &[u8]) {
        let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
        parser.advance(&mut *self.term.lock(), bytes);
    }

    /// Sends typed text.
    pub fn type_text(&self, text: &str) {
        self.write(text.as_bytes().to_vec());
    }

    /// Encodes and sends a special key. Returns false if the key has no encoding.
    pub fn press(&self, key: Key, ctrl: bool, alt: bool, shift: bool) -> bool {
        let app_cursor = self.term.lock().mode().contains(TermMode::APP_CURSOR);
        match key_bytes(key, ctrl, alt, shift, app_cursor) {
            Some(bytes) => {
                self.write(bytes);
                true
            }
            None => false,
        }
    }

    /// Pastes text, wrapped in bracketed-paste markers if the program asked for them.
    pub fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            // Strip any markers inside the text so it can't break out of the paste.
            let clean = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
            self.write(format!("\x1b[200~{clean}\x1b[201~").into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    /// Resizes the screen; a deferred process starts here, at this size.
    pub fn resize(&mut self, size: TermSize) -> std::io::Result<()> {
        if size.cols == 0 || size.rows == 0 || (size == self.size && self.started()) {
            return Ok(());
        }
        if size != self.size {
            self.size = size;
            *self.window_size.lock() = size.window_size();
            self.term.lock().resize(size);
        }
        match &mut self.notifier {
            Some(n) => n.on_resize(size.window_size()),
            None => self.start()?,
        }
        Ok(())
    }

    /// True while a full-screen program (less, vim, htop…) uses the alternate screen.
    pub fn is_alt_screen(&self) -> bool {
        self.term.lock().mode().contains(TermMode::ALT_SCREEN)
    }

    /// Whether the running program has asked for the mouse (then clicks,
    /// and possibly motion, go to it instead of selecting text).
    pub fn wants_mouse(&self) -> bool {
        self.term.lock().mode().intersects(TermMode::MOUSE_MODE)
    }

    /// Sends a mouse event at a screen cell to the program, if it asked for
    /// the mouse. Returns whether the program owns the mouse (the event is
    /// then not for selecting, even if it was a kind the program didn't ask
    /// to be told about).
    pub fn report_mouse(
        &self,
        button: Option<MouseButton>,
        action: MouseAction,
        row: usize,
        col: usize,
        mods: MouseModifiers,
    ) -> bool {
        let mode = *self.term.lock().mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        let wanted = match action {
            MouseAction::Press | MouseAction::Release => true,
            MouseAction::Move if button.is_some() => mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
            MouseAction::Move => mode.contains(TermMode::MOUSE_MOTION),
        };
        let encoding =
            MouseEncoding { sgr: mode.contains(TermMode::SGR_MOUSE), utf8: mode.contains(TermMode::UTF8_MOUSE) };
        if wanted && let Some(bytes) = mouse_report(button, action, row, col, mods, encoding) {
            self.send(bytes);
        }
        true
    }

    /// Scrolls the view (positive = back into history).
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    fn grid_point(term: &Term<Listener>, row: usize, col: usize) -> Point {
        let offset = term.grid().display_offset() as i32;
        Point::new(Line(row as i32 - offset), Column(col.min(term.columns().saturating_sub(1))))
    }

    /// Starts a mouse selection at a screen cell (`words`: double-click selection).
    pub fn start_selection(&self, row: usize, col: usize, right_half: bool, words: bool) {
        let mut term = self.term.lock();
        let point = Self::grid_point(&term, row, col);
        let side = if right_half { Side::Right } else { Side::Left };
        let ty = if words { SelectionType::Semantic } else { SelectionType::Simple };
        term.selection = Some(Selection::new(ty, point, side));
    }

    pub fn update_selection(&self, row: usize, col: usize, right_half: bool) {
        let mut term = self.term.lock();
        let point = Self::grid_point(&term, row, col);
        let side = if right_half { Side::Right } else { Side::Left };
        if let Some(sel) = term.selection.as_mut() {
            sel.update(point, side);
        }
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|s| !s.is_empty())
    }

    /// Stops the shell (closing the terminal).
    pub fn shutdown(&mut self) {
        // A process that never started just doesn't start.
        self.pending = None;
        if let Some(n) = &self.notifier {
            let _ = n.0.send(Msg::Shutdown);
        }
    }

    /// The visible screen with colours resolved through `palette`.
    pub fn snapshot(&self, palette: &Palette) -> Snapshot {
        let term = self.term.lock();
        let content = term.renderable_content();
        let cols = term.columns();
        let rows = term.screen_lines();
        let offset = content.display_offset as i32;
        let blank = CellView {
            c: ' ',
            fg: palette.foreground,
            bg: palette.background,
            bold: false,
            italic: false,
            underline: false,
            strikeout: false,
            wide: false,
            spacer: false,
            selected: false,
            found: false,
        };
        let mut grid = vec![vec![blank; cols]; rows];
        let selection = content.selection;
        for indexed in content.display_iter {
            let row = indexed.point.line.0 + offset;
            if row < 0 || row as usize >= rows || indexed.point.column.0 >= cols {
                continue;
            }
            let cell = indexed.cell;
            let flags = cell.flags;
            let mut fg = palette.resolve(cell.fg, content.colors, true);
            let mut bg = palette.resolve(cell.bg, content.colors, false);
            if flags.contains(Flags::DIM) {
                fg = fg.dimmed();
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let selected = selection.is_some_and(|s| s.contains(indexed.point));
            grid[row as usize][indexed.point.column.0] = CellView {
                c: if cell.c == '\0' { ' ' } else { cell.c },
                fg,
                bg,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: flags.contains(Flags::STRIKEOUT),
                wide: flags.contains(Flags::WIDE_CHAR),
                spacer: flags.contains(Flags::WIDE_CHAR_SPACER),
                selected,
                found: false,
            };
        }
        // Matches of the active search on the visible rows.
        if let Some(search) = self.search.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && rows > 0
            && cols > 0
        {
            let top = Point::new(Line(-offset), Column(0));
            let bottom = Point::new(Line(rows as i32 - 1 - offset), Column(cols - 1));
            for m in RegexIter::new(top, bottom, Direction::Right, &term, search) {
                let mut p = *m.start();
                loop {
                    let row = p.line.0 + offset;
                    if row >= 0 && (row as usize) < rows && p.column.0 < cols {
                        grid[row as usize][p.column.0].found = true;
                    }
                    if p >= *m.end() {
                        break;
                    }
                    p = p.add(&*term, Boundary::None, 1);
                }
            }
        }
        let cursor_row = content.cursor.point.line.0 + offset;
        let cursor = match content.cursor.shape {
            AlacCursorShape::Hidden => None,
            _ if cursor_row < 0 || cursor_row as usize >= rows => None,
            shape => Some((
                cursor_row as usize,
                content.cursor.point.column.0.min(cols.saturating_sub(1)),
                match shape {
                    AlacCursorShape::Beam => CursorShape::Beam,
                    AlacCursorShape::Underline => CursorShape::Underline,
                    _ => CursorShape::Block,
                },
            )),
        };
        Snapshot { size: self.size, rows: grid, cursor, display_offset: content.display_offset }
    }

    /// Sets the text to search the output and scrollback for (an empty
    /// pattern ends the search). Errors describe an invalid regex.
    pub fn set_search(&self, pattern: &str, options: SearchOptions) -> Result<(), String> {
        let mut search = self.search.lock().unwrap_or_else(|e| e.into_inner());
        if pattern.is_empty() {
            *search = None;
            return Ok(());
        }
        let mut regex = if options.regex { pattern.to_string() } else { regex::escape(pattern) };
        if options.whole_word {
            regex = format!(r"(?-u:\b)(?:{regex})(?-u:\b)");
        }
        let regex = format!("{}{regex}", if options.case_sensitive { "(?-i)" } else { "(?i)" });
        match RegexSearch::new(&regex) {
            Ok(r) => {
                *search = Some(r);
                Ok(())
            }
            Err(e) => {
                *search = None;
                Err(e.to_string())
            }
        }
    }

    /// Ends the search (and its highlights).
    pub fn clear_search(&self) {
        *self.search.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Every match of the active search, top to bottom (at most
    /// [`MAX_FIND_MATCHES`]).
    fn all_matches(term: &Term<Listener>, search: &mut RegexSearch) -> Vec<Match> {
        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());
        RegexIter::new(start, end, Direction::Right, term, search).take(MAX_FIND_MATCHES).collect()
    }

    /// Moves to the next match of the active search: `down` towards newer
    /// output, otherwise towards older, wrapping around. With no current match
    /// it starts from the newest one. The match is selected and scrolled into
    /// view. `None` when nothing matches or no search is active.
    pub fn find(&self, down: bool) -> Option<FindStatus> {
        let mut guard = self.search.lock().unwrap_or_else(|e| e.into_inner());
        let search = guard.as_mut()?;
        let mut term = self.term.lock();
        let matches = Self::all_matches(&term, search);
        if matches.is_empty() {
            return None;
        }
        let current = term.selection.as_ref().and_then(|s| s.to_range(&term)).map(|r| r.start);
        let ix = match current {
            None => matches.len() - 1,
            Some(at) if down => matches.iter().position(|m| *m.start() > at).unwrap_or(0),
            Some(at) => matches.iter().rposition(|m| *m.start() < at).unwrap_or(matches.len() - 1),
        };
        let m = &matches[ix];
        let mut selection = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
        selection.update(*m.end(), Side::Right);
        term.selection = Some(selection);
        term.scroll_to_point(*m.start());
        Some(FindStatus { index: ix + 1, total: matches.len() })
    }

    /// The number of matches of the active search, and which one is selected.
    pub fn search_status(&self) -> Option<FindStatus> {
        let mut guard = self.search.lock().unwrap_or_else(|e| e.into_inner());
        let search = guard.as_mut()?;
        let term = self.term.lock();
        let matches = Self::all_matches(&term, search);
        let at = term.selection.as_ref().and_then(|s| s.to_range(&term)).map(|r| (r.start, r.end));
        let ix = at.and_then(|(s, e)| matches.iter().position(|m| *m.start() == s && *m.end() == e));
        Some(FindStatus { index: ix.map_or(0, |i| i + 1), total: matches.len() })
    }

    /// One visible row as text, one char per cell (for finding links).
    pub fn row_text(&self, row: usize) -> String {
        let term = self.term.lock();
        if row >= term.screen_lines() {
            return String::new();
        }
        let line = Line(row as i32 - term.grid().display_offset() as i32);
        let grid = term.grid();
        (0..term.columns())
            .map(|c| {
                let cell = &grid[line][Column(c)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) || cell.c == '\0' { ' ' } else { cell.c }
            })
            .collect()
    }

    /// All output, scrollback and screen, as lines of text: rows the terminal
    /// wrapped are joined back into one line, trailing spaces are trimmed and
    /// the empty rows below the last output are left out.
    pub fn logical_lines(&self) -> Vec<String> {
        let term = self.term.lock();
        let grid = term.grid();
        let cols = term.columns();
        let mut lines = Vec::new();
        let mut current = String::new();
        for l in grid.topmost_line().0..=grid.bottommost_line().0 {
            let row = &grid[Line(l)];
            for c in 0..cols {
                let cell = &row[Column(c)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                current.push(if cell.c == '\0' { ' ' } else { cell.c });
            }
            if !row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                lines.push(current.trim_end().to_string());
                current.clear();
            }
        }
        if !current.is_empty() {
            lines.push(current.trim_end().to_string());
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines
    }

    /// The visible screen as plain text (one line per row, trailing spaces trimmed).
    pub fn screen_text(&self) -> String {
        let snap = self.snapshot(&Palette::dark());
        snap.rows
            .iter()
            .map(|r| r.iter().filter(|c| !c.spacer).map(|c| c.c).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_lines_join_wrapped_rows_and_keep_scrollback() {
        let term = Terminal::spawn_deferred(Profile::new("none", "none", &[]), None, size(), 100, |_| {});
        let long = format!("src/main.rs:1:1: error: {}", "x".repeat(100));
        let mut out = String::new();
        for i in 0..30 {
            out.push_str(&format!("line {i}\r\n"));
        }
        out.push_str(&long);
        out.push_str("\r\nwide 日本 end\r\n");
        term.feed_for_test(out.as_bytes());
        let lines = term.logical_lines();
        assert_eq!(lines[0], "line 0", "scrolled-off output is included");
        assert_eq!(lines[30], long, "a row the terminal wrapped is one line again");
        assert_eq!(lines[31], "wide 日本 end");
        assert_eq!(lines.len(), 32);
    }

    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    fn size() -> TermSize {
        TermSize { cols: 80, rows: 24, cell_width: 8, cell_height: 16 }
    }

    fn wait_for(term: &Terminal, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let text = term.screen_text();
            if text.contains(needle) {
                return text;
            }
            assert!(Instant::now() < deadline, "'{needle}' never appeared. Screen:\n{text}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn mouse_reports_follow_the_modes_the_program_set() {
        let profile = Profile::new("none", "none", &[]);
        let term = Terminal::spawn_deferred(profile, None, size(), 100, |_| {});
        let left = Some(MouseButton::Left);
        let none = MouseModifiers::default();
        let report = |button, action, row, col| term.report_mouse(button, action, row, col, none);
        term.record_input_for_test();

        // No mouse mode: nothing is sent and the caller selects text.
        assert!(!term.wants_mouse());
        assert!(!report(left, MouseAction::Press, 0, 0));
        assert!(term.recorded_input_for_test().is_empty());

        // Clicks only (?1000h), SGR coordinates (?1006h).
        term.feed_for_test(b"\x1b[?1000h\x1b[?1006h");
        assert!(term.wants_mouse());
        assert!(report(left, MouseAction::Press, 2, 4));
        assert!(report(left, MouseAction::Move, 2, 5), "a drag still belongs to the program");
        assert!(report(left, MouseAction::Release, 2, 5));
        assert_eq!(term.recorded_input_for_test(), vec![b"\x1b[<0;5;3M".to_vec(), b"\x1b[<0;6;3m".to_vec()]);

        // Drags too (?1002h); plain motion only with ?1003h.
        term.feed_for_test(b"\x1b[?1002h");
        assert!(report(left, MouseAction::Move, 0, 1));
        assert!(report(None, MouseAction::Move, 0, 2));
        assert_eq!(term.recorded_input_for_test(), vec![b"\x1b[<32;2;1M".to_vec()]);
        term.feed_for_test(b"\x1b[?1003h");
        assert!(report(None, MouseAction::Move, 0, 2));
        assert_eq!(term.recorded_input_for_test(), vec![b"\x1b[<35;3;1M".to_vec()]);

        // Without SGR, the classic encoding.
        term.feed_for_test(b"\x1b[?1006l");
        assert!(report(Some(MouseButton::WheelUp), MouseAction::Press, 0, 0));
        assert_eq!(term.recorded_input_for_test(), vec![b"\x1b[M`!!".to_vec()]);

        // The program lets go of the mouse.
        term.feed_for_test(b"\x1b[?1003l");
        assert!(!term.wants_mouse());
        assert!(!report(left, MouseAction::Press, 0, 0));
    }

    /// Spawns a real shell through the platform PTY and checks output and exit.
    #[test]
    fn runs_a_real_shell_command() {
        #[cfg(windows)]
        let profile = Profile::new("cmd", "cmd.exe", &["/d", "/c", "echo ember-terminal-ok & exit 3"]);
        #[cfg(not(windows))]
        let profile = Profile::new("sh", "/bin/sh", &["-c", "echo ember-terminal-ok; exit 3"]);
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let term = Terminal::spawn(profile, None, size(), 1000, move |e| sink.lock().unwrap().push(e)).unwrap();
        wait_for(&term, "ember-terminal-ok");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !events.lock().unwrap().iter().any(|e| matches!(e, TerminalEvent::Exited(_))) {
            assert!(Instant::now() < deadline, "no exit event: {:?}", events.lock().unwrap());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(events.lock().unwrap().contains(&TerminalEvent::Wakeup));
    }

    #[test]
    fn interactive_input_reaches_the_shell() {
        #[cfg(windows)]
        let profile = Profile::new("cmd", "cmd.exe", &["/d", "/q", "/k", "prompt $G"]);
        #[cfg(not(windows))]
        let profile = Profile::new("sh", "/bin/sh", &[]);
        let term = Terminal::spawn(profile, None, size(), 1000, |_| {}).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        term.type_text("echo typed-");
        term.type_text("input");
        assert!(term.press(Key::Enter, false, false, false));
        let text = wait_for(&term, "\ntyped-input");
        assert!(text.matches("typed-input").count() >= 2, "echoed command and its output:\n{text}");
        term.type_text("exit");
        term.press(Key::Enter, false, false, false);
    }

    /// A program that prints several lines and exits at once keeps all of them
    /// (ConPTY delivered all but the first after the exit was reported).
    #[test]
    fn output_printed_just_before_exit_is_kept() {
        #[cfg(windows)]
        let profile = Profile::new("cmd", "cmd.exe", &["/d", "/c", "echo first & echo second & echo third"]);
        #[cfg(not(windows))]
        let profile = Profile::new("sh", "/bin/sh", &["-c", "echo first; echo second; echo third"]);
        let exited = Arc::new(Mutex::new(false));
        let flag = exited.clone();
        let term = Terminal::spawn(profile, None, size(), 1000, move |e| {
            if matches!(e, TerminalEvent::Exited(_)) {
                *flag.lock().unwrap() = true;
            }
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !*exited.lock().unwrap() {
            assert!(Instant::now() < deadline, "no exit");
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = term.screen_text();
        assert!(text.contains("first") && text.contains("second") && text.contains("third"), "{text:?}");
    }

    /// Output read while the screen is busy (the UI holds the terminal lock to
    /// draw) is kept when the program exits before the screen is free: the
    /// read that fails after the exit (EIO on Linux) used to drop it.
    #[test]
    fn output_read_while_the_screen_is_busy_is_kept_after_exit() {
        #[cfg(windows)]
        let profile = Profile::new("cmd", "cmd.exe", &["/d", "/c", "echo busy one & echo busy two"]);
        #[cfg(not(windows))]
        let profile = Profile::new("sh", "/bin/sh", &["-c", "echo busy one; echo busy two"]);
        let exited = Arc::new(Mutex::new(false));
        let flag = exited.clone();
        let term = Terminal::spawn(profile, None, size(), 1000, move |e| {
            if matches!(e, TerminalEvent::Exited(_)) {
                *flag.lock().unwrap() = true;
            }
        })
        .unwrap();
        // Hold the screen while the program prints and exits.
        {
            let _busy = term.term.lock();
            std::thread::sleep(Duration::from_millis(1500));
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while !*exited.lock().unwrap() {
            assert!(Instant::now() < deadline, "no exit");
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = term.screen_text();
        assert!(text.contains("busy one") && text.contains("busy two"), "{text:?}");
    }

    /// Searches real output, part of it scrolled off into the scrollback.
    #[test]
    fn searches_output_and_scrollback() {
        // 40 rows on a 24-row screen: "needle early" ends up in the scrollback.
        #[cfg(windows)]
        let profile = Profile::new(
            "cmd",
            "cmd.exe",
            &[
                "/d",
                "/c",
                "(for /L %i in (1,1,40) do @(if %i==3 (echo needle early) else if %i==39 (echo NEEDLE late) else echo row %i)) & echo needles end",
            ],
        );
        #[cfg(not(windows))]
        let profile = Profile::new(
            "sh",
            "/bin/sh",
            &[
                "-c",
                "for i in $(seq 1 40); do if [ $i = 3 ]; then echo needle early; elif [ $i = 39 ]; then echo NEEDLE late; else echo row $i; fi; done; echo needles end",
            ],
        );
        let term = Terminal::spawn(profile, None, size(), 1000, |_| {}).unwrap();
        wait_for(&term, "needles end");
        let plain = SearchOptions::default();

        assert_eq!(term.find(false), None, "no search yet");
        term.set_search("needle", plain).unwrap();
        // The newest match first, then older ones, wrapping around.
        assert_eq!(term.find(false), Some(FindStatus { index: 3, total: 3 }));
        assert_eq!(term.selected_text().as_deref(), Some("needle"));
        assert_eq!(term.find(false), Some(FindStatus { index: 2, total: 3 }));
        assert_eq!(term.selected_text().as_deref(), Some("NEEDLE"), "case-insensitive by default");
        assert_eq!(term.find(false), Some(FindStatus { index: 1, total: 3 }));
        let snap = term.snapshot(&Palette::dark());
        assert!(snap.display_offset > 0, "scrolled back to the match in the scrollback");
        let row = snap.rows.iter().position(|r| r.iter().any(|c| c.selected)).expect("the match is on screen");
        let text: String = snap.rows[row].iter().map(|c| c.c).collect();
        assert!(text.starts_with("needle early"), "{text:?}");
        assert!(snap.rows[row][..6].iter().all(|c| c.found && c.selected));
        assert!(!snap.rows[row][6].found);
        assert_eq!(term.find(false), Some(FindStatus { index: 3, total: 3 }), "wraps to the newest");
        assert_eq!(term.find(true), Some(FindStatus { index: 1, total: 3 }), "and down wraps to the oldest");
        assert_eq!(term.search_status(), Some(FindStatus { index: 1, total: 3 }));

        term.set_search("NEEDLE", SearchOptions { case_sensitive: true, ..plain }).unwrap();
        assert_eq!(term.find(false).map(|f| f.total), Some(1));
        term.set_search("needle", SearchOptions { whole_word: true, ..plain }).unwrap();
        assert_eq!(term.find(false).map(|f| f.total), Some(2), "not 'needles'");
        term.set_search(r"row 1\d ", SearchOptions { regex: true, ..plain }).unwrap();
        assert_eq!(term.find(false).map(|f| f.total), Some(10));
        term.set_search("a.c", plain).unwrap();
        assert_eq!(term.find(false), None, "plain text: the dot is literal");
        assert!(term.set_search("(", SearchOptions { regex: true, ..plain }).is_err());
        assert_eq!(term.find(false), None, "an invalid pattern ends the search");

        term.set_search("needles", plain).unwrap();
        term.scroll(-10_000); // back to the live screen
        let snap = term.snapshot(&Palette::dark());
        assert_eq!(snap.rows.iter().flatten().filter(|c| c.found).count(), 7, "highlights on the visible rows");
        term.clear_search();
        assert!(!term.snapshot(&Palette::dark()).rows.iter().flatten().any(|c| c.found));
    }
}
