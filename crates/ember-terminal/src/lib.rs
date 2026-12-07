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
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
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
}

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
            };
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
}
