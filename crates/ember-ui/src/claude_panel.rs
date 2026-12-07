//! The Claude panel: a conversation with Claude Code about the open folder.
//! Claude's text, the tools it uses and their results appear as they happen;
//! edits and commands wait for Allow or Deny (with a preview of the change),
//! unless the mode lets them through. Sign-in happens in Claude Code itself.

use crate::claude::{self, Event, Mode};
use crate::input::TextInput;
use crate::theme::{ActiveTheme, c};
use ember_i18n::{t, tf};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, ScrollHandle, SharedString,
    Task, Window, actions, div, prelude::*, px, svg,
};
use serde_json::Value;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

actions!(claude, [SendToClaude, StopClaude]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", SendToClaude, Some("ClaudePanel")),
        KeyBinding::new("escape", StopClaude, Some("ClaudePanel")),
    ]);
}

/// A running Claude Code: where to write, where to read, and the process.
pub struct Transport {
    pub writer: Box<dyn Write + Send>,
    pub reader: Box<dyn BufRead + Send>,
    pub stderr: Option<Box<dyn BufRead + Send>>,
    pub child: Option<std::process::Child>,
}

/// Starts Claude Code in a folder with arguments (tests use a fake one).
pub type Launcher = Arc<dyn Fn(&Path, Vec<String>) -> std::io::Result<Transport> + Send + Sync>;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_LAUNCHER: std::cell::RefCell<Option<Launcher>> = const { std::cell::RefCell::new(None) };
}

/// The real program: Claude Code found by [`claude::find_executable`].
fn real_launcher(exe: PathBuf) -> Launcher {
    Arc::new(move |cwd, args| {
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn()?;
        let writer = Box::new(child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?);
        let reader =
            Box::new(std::io::BufReader::new(child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?));
        let stderr = child.stderr.take().map(|e| Box::new(std::io::BufReader::new(e)) as Box<dyn BufRead + Send>);
        Ok(Transport { writer, reader, stderr, child: Some(child) })
    })
}

/// What the panel asks the workspace to do.
pub enum ClaudePanelEvent {
    /// Run Claude Code in a terminal with these arguments (sign in, switch
    /// account, or its full interface).
    OpenInTerminal(PathBuf, Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Allowed,
    AllowedEdits,
    Denied,
}

enum Item {
    User(String),
    Text(String),
    Tool {
        id: String,
        summary: String,
        result: Option<(String, bool)>,
        open: bool,
    },
    Ask {
        request_id: String,
        tool: String,
        description: String,
        input: Value,
        suggestions: Value,
        answer: Option<Answer>,
    },
    Done {
        is_error: bool,
        text: String,
        duration_ms: Option<u64>,
    },
    Error(String),
}

/// A running conversation's process.
struct Process {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Option<std::process::Child>,
    _reader: Task<()>,
    stderr: Arc<Mutex<Vec<String>>>,
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
        }
    }
}

pub struct ClaudePanel {
    root: Option<PathBuf>,
    active_file: Option<String>,
    attach_file: bool,
    input: Entity<TextInput>,
    items: Vec<Item>,
    session_id: Option<String>,
    model: Option<String>,
    mode: Mode,
    running: bool,
    process: Option<Process>,
    next_request: usize,
    scroll: ScrollHandle,
    focus_handle: FocusHandle,
    /// Who Claude Code is signed in as, when known.
    account: Option<claude::Account>,
    account_task: Option<Task<()>>,
}

impl EventEmitter<ClaudePanelEvent> for ClaudePanel {}

impl Focusable for ClaudePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ClaudePanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(t("claude.placeholder"), cx));
        Self {
            root: None,
            active_file: None,
            attach_file: true,
            input,
            items: Vec::new(),
            session_id: None,
            model: None,
            mode: Mode::Ask,
            running: false,
            process: None,
            next_request: 0,
            scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            account: None,
            account_task: None,
        }
    }

    /// Reads who is signed in (in the background). Called when the panel is shown.
    pub fn refresh_account(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        if TEST_LAUNCHER.with(|t| t.borrow().is_some()) {
            return;
        }
        let Some(exe) = claude::find_executable() else { return };
        let task = cx.background_spawn(async move { claude::account_status(&exe) });
        self.account_task = Some(cx.spawn(async move |this, cx| {
            let account = task.await;
            this.update(cx, |this, cx| {
                this.account = account;
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn focus_input(&self, window: &mut Window, cx: &App) {
        window.focus(&self.input.focus_handle(cx));
    }

    /// The open folder; a different one starts a new conversation.
    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.root != root {
            self.root = root;
            self.new_conversation(cx);
        }
    }

    /// The active file (relative to the folder), attached to messages as context.
    pub fn set_active_file(&mut self, rel: Option<String>, cx: &mut Context<Self>) {
        if self.active_file != rel {
            self.active_file = rel;
            self.attach_file = true;
            cx.notify();
        }
    }

    pub fn new_conversation(&mut self, cx: &mut Context<Self>) {
        self.process = None;
        self.items.clear();
        self.session_id = None;
        self.running = false;
        cx.notify();
    }

    fn launcher(&self) -> Option<Launcher> {
        #[cfg(test)]
        if let Some(l) = TEST_LAUNCHER.with(|t| t.borrow().clone()) {
            return Some(l);
        }
        claude::find_executable().map(real_launcher)
    }

    /// Starts Claude Code for this conversation (continuing it after a restart).
    fn start(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let root = self.root.clone().ok_or_else(|| t("claude.open_folder").to_string())?;
        let launcher = self.launcher().ok_or_else(|| t("claude.not_installed").to_string())?;
        let args = claude::args(self.mode, self.session_id.as_deref(), None);
        let transport = launcher(&root, args).map_err(|e| tf("claude.start_failed", &[("error", &e)]))?;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Option<Event>>();
        let reader = transport.reader;
        std::thread::spawn(move || {
            for line in reader.lines() {
                let Ok(line) = line else { break };
                for e in claude::parse_line(&line) {
                    if tx.unbounded_send(Some(e)).is_err() {
                        return;
                    }
                }
            }
            let _ = tx.unbounded_send(None);
        });
        let stderr = Arc::new(Mutex::new(Vec::new()));
        if let Some(err) = transport.stderr {
            let lines = stderr.clone();
            std::thread::spawn(move || {
                for line in err.lines().map_while(Result::ok) {
                    let mut l = lines.lock().unwrap_or_else(|e| e.into_inner());
                    l.push(line);
                    if l.len() > 20 {
                        l.remove(0);
                    }
                }
            });
        }
        let task = cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(event) = rx.next().await {
                let ended = event.is_none();
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() || ended {
                    break;
                }
            }
        });
        self.process = Some(Process {
            writer: Arc::new(Mutex::new(transport.writer)),
            child: transport.child,
            _reader: task,
            stderr,
        });
        Ok(())
    }

    fn write(&mut self, line: String) -> bool {
        let Some(p) = &self.process else { return false };
        let mut w = p.writer.lock().unwrap_or_else(|e| e.into_inner());
        writeln!(w, "{line}").and_then(|_| w.flush()).is_ok()
    }

    fn on_event(&mut self, event: Option<Event>, cx: &mut Context<Self>) {
        match event {
            Some(Event::Init { session_id, model }) => {
                self.session_id = Some(session_id);
                self.model = Some(model).filter(|m| !m.is_empty());
            }
            Some(Event::Text(text)) => self.items.push(Item::Text(text)),
            Some(Event::ToolUse { id, name, input }) => {
                let summary = claude::tool_summary(&name, &input);
                self.items.push(Item::Tool { id, summary, result: None, open: false });
            }
            Some(Event::ToolResult { id, content, is_error }) => {
                for item in self.items.iter_mut().rev() {
                    if let Item::Tool { id: tid, result, .. } = item
                        && *tid == id
                    {
                        *result = Some((content, is_error));
                        break;
                    }
                }
            }
            Some(Event::Permission { request_id, tool, description, input, suggestions }) => {
                self.items.push(Item::Ask { request_id, tool, description, input, suggestions, answer: None });
            }
            Some(Event::Done { text, is_error, duration_ms, .. }) => {
                self.running = false;
                // Claude Code can report the end of a turn more than once; show it once.
                if !matches!(self.items.last(), Some(Item::Done { .. })) {
                    self.items.push(Item::Done { is_error, text, duration_ms });
                }
            }
            None => {
                // The process ended. Mid-turn, say so with what it printed.
                let stderr =
                    self.process.as_ref().map(|p| p.stderr.lock().unwrap_or_else(|e| e.into_inner()).join("\n"));
                if self.running {
                    let detail = stderr.filter(|s| !s.trim().is_empty()).unwrap_or_default();
                    self.items.push(Item::Error(format!("{}\n{detail}", t("claude.stopped")).trim().to_string()));
                }
                self.running = false;
                self.process = None;
            }
        }
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Sends the typed message, with the active file as context.
    fn send(&mut self, _: &SendToClaude, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() || self.running {
            return;
        }
        if self.process.is_none()
            && let Err(e) = self.start(cx)
        {
            self.items.push(Item::Error(e));
            cx.notify();
            return;
        }
        let message = match self.active_file.as_ref().filter(|_| self.attach_file) {
            Some(file) => format!("{text}\n\n(The user has `{file}` open in the editor.)"),
            None => text.clone(),
        };
        if !self.write(claude::user_message(&message)) {
            self.process = None;
            self.items.push(Item::Error(t("claude.stopped").into()));
            cx.notify();
            return;
        }
        self.items.push(Item::User(text));
        self.running = true;
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.focus_input(window, cx);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn stop(&mut self, _: &StopClaude, _: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            self.next_request += 1;
            let id = format!("ember-interrupt-{}", self.next_request);
            self.write(claude::interrupt(&id));
            cx.notify();
        }
    }

    fn answer(&mut self, ix: usize, answer: Answer, cx: &mut Context<Self>) {
        let Some(Item::Ask { request_id, input, suggestions, answer: slot, .. }) = self.items.get_mut(ix) else {
            return;
        };
        if slot.is_some() {
            return;
        }
        let line = match answer {
            Answer::Allowed => claude::allow(request_id, input, None),
            Answer::AllowedEdits => claude::allow(request_id, input, Some(suggestions)),
            Answer::Denied => claude::deny(request_id, t("claude.denied_message")),
        };
        *slot = Some(answer);
        if answer == Answer::AllowedEdits {
            self.mode = Mode::AcceptEdits;
        }
        self.write(line);
        cx.notify();
    }

    /// Takes effect for the next conversation (Claude Code fixes the mode when it starts).
    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            // A running conversation restarts in the new mode at the next message, keeping its history.
            if !self.running {
                self.process = None;
            }
            cx.notify();
        }
    }

    fn open_in_terminal(&mut self, args: &[&str], cx: &mut Context<Self>) {
        if let Some(exe) = claude::find_executable() {
            cx.emit(ClaudePanelEvent::OpenInTerminal(exe, args.iter().map(|a| a.to_string()).collect()));
            // The account may change there; read it again when the panel is next used.
            self.account = None;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn transcript_for_test(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|i| match i {
                Item::User(t) => format!("you: {t}"),
                Item::Text(t) => format!("claude: {t}"),
                Item::Tool { summary, result, .. } => {
                    format!(
                        "tool: {summary}{}",
                        result
                            .as_ref()
                            .map_or(String::new(), |(r, e)| format!(" -> {}{r}", if *e { "error: " } else { "" }))
                    )
                }
                Item::Ask { tool, answer, .. } => format!("ask: {tool} {answer:?}"),
                Item::Done { is_error, .. } => format!("done{}", if *is_error { " (error)" } else { "" }),
                Item::Error(e) => format!("error: {e}"),
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn answer_for_test(&mut self, ix: usize, allow: bool, cx: &mut Context<Self>) {
        self.answer(ix, if allow { Answer::Allowed } else { Answer::Denied }, cx);
    }

    #[cfg(test)]
    pub(crate) fn running_for_test(&self) -> bool {
        self.running
    }

    // ------------------------------------------------------------- rendering

    fn render_item(&self, ix: usize, item: &Item, cx: &Context<Self>) -> gpui::AnyElement {
        let ui = cx.theme().ui.clone();
        let mono = cx.settings().editor.font_family.clone();
        match item {
            Item::User(text) => div()
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(px(320.))
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(c(ui.surface_raised))
                        .border_1()
                        .border_color(c(ui.border))
                        .text_sm()
                        .child(text.clone()),
                )
                .into_any_element(),
            Item::Text(text) => {
                // Code fences in monospace on a darker band; the rest as paragraphs.
                let mut parts = Vec::new();
                for (i, chunk) in text.split("```").enumerate() {
                    if i % 2 == 1 {
                        let code = chunk.split_once('\n').map_or(chunk, |(_, rest)| rest).trim_end();
                        parts.push(
                            div()
                                .p_2()
                                .rounded_md()
                                .bg(c(ui.surface))
                                .border_1()
                                .border_color(c(ui.border))
                                .text_xs()
                                .font_family(mono.clone())
                                .overflow_x_hidden()
                                .children(code.lines().map(|l| div().whitespace_nowrap().child(l.to_string())))
                                .into_any_element(),
                        );
                    } else if !chunk.trim().is_empty() {
                        parts.push(div().text_sm().child(chunk.trim().to_string()).into_any_element());
                    }
                }
                div().flex().flex_col().gap_2().children(parts).into_any_element()
            }
            Item::Tool { summary, result, open, .. } => {
                let (mark, color) = match result {
                    None => ("…", ui.text_muted),
                    Some((_, false)) => ("✓", ui.success),
                    Some((_, true)) => ("✗", ui.error),
                };
                let open = *open;
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(("claude-tool", ix))
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|d| d.bg(c(ui.hover)))
                            .text_xs()
                            .font_family(mono.clone())
                            .child(div().text_color(c(color)).child(mark))
                            .child(
                                div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(summary.clone()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Item::Tool { open, .. }) = this.items.get_mut(ix) {
                                    *open = !*open;
                                }
                                cx.notify();
                            })),
                    )
                    .when_some(result.as_ref().filter(|_| open), |d, (text, _)| {
                        d.child(
                            div()
                                .ml_5()
                                .p_2()
                                .rounded_md()
                                .bg(c(ui.surface))
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(c(ui.text_muted))
                                .children(
                                    text.lines().take(30).map(|l| div().whitespace_nowrap().child(l.to_string())),
                                ),
                        )
                    })
                    .into_any_element()
            }
            Item::Ask { tool, description, input, suggestions, answer, .. } => {
                let preview = claude::change_preview(tool, input, 24);
                let offers_edits = suggestions
                    .as_array()
                    .is_some_and(|s| s.iter().any(|r| r["type"] == "setMode" && r["mode"] == "acceptEdits"));
                let button = |id: &str, label: &'static str, primary: bool| {
                    div()
                        .id(SharedString::from(format!("{id}-{ix}")))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .text_xs()
                        .cursor_pointer()
                        .when(primary, |d| d.bg(c(ui.accent)).text_color(c(ui.accent_text)))
                        .when(!primary, |d| d.border_1().border_color(c(ui.border)).hover(|d| d.bg(c(ui.hover))))
                        .child(label)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(c(if answer.is_none() { ui.warning } else { ui.border }))
                    .bg(c(ui.surface_raised))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(tf("claude.wants", &[("action", &claude::tool_summary(tool, input))])),
                    )
                    .when(!description.is_empty(), |d| {
                        d.child(div().text_xs().text_color(c(ui.text_muted)).child(description.clone()))
                    })
                    .when_some(preview, |d, lines| {
                        d.child(
                            div()
                                .p_2()
                                .rounded_md()
                                .bg(c(ui.surface))
                                .text_xs()
                                .font_family(mono.clone())
                                .overflow_x_hidden()
                                .children(lines.into_iter().map(|(sign, line)| {
                                    let color = match sign {
                                        '-' => ui.error,
                                        '+' => ui.success,
                                        _ => ui.text_muted,
                                    };
                                    div().whitespace_nowrap().text_color(c(color)).child(format!("{sign} {line}"))
                                })),
                        )
                    })
                    .child(match answer {
                        None => div()
                            .flex()
                            .gap_2()
                            .child(
                                button("claude-allow", t("claude.allow"), true)
                                    .on_click(cx.listener(move |this, _, _, cx| this.answer(ix, Answer::Allowed, cx))),
                            )
                            .when(offers_edits, |d| {
                                d.child(button("claude-allow-edits", t("claude.allow_edits"), false).on_click(
                                    cx.listener(move |this, _, _, cx| this.answer(ix, Answer::AllowedEdits, cx)),
                                ))
                            })
                            .child(
                                button("claude-deny", t("claude.deny"), false)
                                    .on_click(cx.listener(move |this, _, _, cx| this.answer(ix, Answer::Denied, cx))),
                            )
                            .into_any_element(),
                        Some(a) => div()
                            .text_xs()
                            .text_color(c(if *a == Answer::Denied { ui.error } else { ui.success }))
                            .child(match a {
                                Answer::Allowed => t("claude.allowed"),
                                Answer::AllowedEdits => t("claude.allowed_edits"),
                                Answer::Denied => t("claude.denied"),
                            })
                            .into_any_element(),
                    })
                    .into_any_element()
            }
            Item::Done { is_error, text, duration_ms } => {
                let needs_login = *is_error
                    && ["login", "log in", "authenticate", "api key"].iter().any(|w| text.to_lowercase().contains(w));
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .text_color(c(if *is_error { ui.error } else { ui.text_disabled }))
                    .child(match (is_error, duration_ms) {
                        (true, _) => text.clone(),
                        (false, Some(ms)) => {
                            tf("claude.done_in", &[("seconds", &format!("{:.1}", *ms as f64 / 1000.))])
                        }
                        (false, None) => t("claude.done").to_string(),
                    })
                    .when(needs_login, |d| {
                        d.child(
                            div()
                                .id(("claude-login", ix))
                                .text_color(c(ui.accent))
                                .cursor_pointer()
                                .hover(|d| d.underline())
                                .child(t("claude.sign_in"))
                                .on_click(cx.listener(|this, _, _, cx| this.open_in_terminal(&["auth", "login"], cx))),
                        )
                    })
                    .into_any_element()
            }
            Item::Error(text) => div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(c(ui.error))
                .text_xs()
                .text_color(c(ui.error))
                .child(text.clone())
                .into_any_element(),
        }
    }
}

impl Render for ClaudePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let installed = self.launcher().is_some();
        let items: Vec<gpui::AnyElement> =
            self.items.iter().enumerate().map(|(ix, item)| self.render_item(ix, item, cx)).collect();
        let empty = items.is_empty();
        let mode_button = |mode: Mode, label: &'static str, this: &Self| {
            let on = this.mode == mode;
            div()
                .id(SharedString::from(format!("claude-mode-{}", mode.flag())))
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(on, |d| d.bg(c(ui.active)).text_color(c(ui.text)))
                .when(!on, |d| d.text_color(c(ui.text_muted)).hover(|d| d.bg(c(ui.hover))))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx)))
        };
        div()
            .key_context("ClaudePanel")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::send))
            .on_action(cx.listener(Self::stop))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(32.))
                    .flex_none()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(ui.text_muted))
                    .child(svg().path("icons/sparkle.svg").size(px(14.)).text_color(c(ui.accent)))
                    .child(t("claude.title"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_weight(gpui::FontWeight::NORMAL)
                            .text_color(c(ui.text_disabled))
                            .child(self.model.clone().unwrap_or_default()),
                    )
                    .child(
                        div()
                            .id("claude-new")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|d| d.bg(c(ui.hover)))
                            .tooltip(crate::ui_kit::tooltip(t("claude.new"), None))
                            .child("+")
                            .on_click(cx.listener(|this, _, _, cx| this.new_conversation(cx))),
                    ),
            )
            .when(installed, |d| {
                let link = |id: &'static str, label: &'static str| {
                    div().id(id).text_color(c(ui.accent)).cursor_pointer().hover(|d| d.underline()).child(label)
                };
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .pb_1()
                        .flex_none()
                        .text_xs()
                        .text_color(c(ui.text_muted))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(
                            match &self.account {
                                Some(a) if a.logged_in => format!("{} · {}", a.email, a.plan),
                                Some(_) => t("claude.signed_out").to_string(),
                                None => String::new(),
                            },
                        ))
                        .child(
                            link("claude-switch", t("claude.switch_account"))
                                .on_click(cx.listener(|this, _, _, cx| this.open_in_terminal(&["auth", "login"], cx))),
                        )
                        .when(self.account.as_ref().is_some_and(|a| a.logged_in), |d| {
                            d.child(
                                link("claude-logout", t("claude.sign_out")).on_click(
                                    cx.listener(|this, _, _, cx| this.open_in_terminal(&["auth", "logout"], cx)),
                                ),
                            )
                        }),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .px_3()
                    .pb_2()
                    .flex_none()
                    .child(mode_button(Mode::Ask, t("claude.mode_ask"), self))
                    .child(mode_button(Mode::AcceptEdits, t("claude.mode_edits"), self))
                    .child(mode_button(Mode::Plan, t("claude.mode_plan"), self)),
            )
            .child(
                div()
                    .id("claude-transcript")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(empty, |d| {
                        d.child(
                            div()
                                .pt_6()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .text_sm()
                                .text_color(c(ui.text_muted))
                                .child(if installed { t("claude.intro") } else { t("claude.not_installed") })
                                .when(installed, |d| {
                                    d.child(
                                        div()
                                            .id("claude-terminal")
                                            .text_xs()
                                            .text_color(c(ui.accent))
                                            .cursor_pointer()
                                            .hover(|d| d.underline())
                                            .child(t("claude.open_terminal"))
                                            .on_click(cx.listener(|this, _, _, cx| this.open_in_terminal(&[], cx))),
                                    )
                                }),
                        )
                    })
                    .children(items)
                    .when(self.running, |d| {
                        d.child(div().text_xs().text_color(c(ui.text_muted)).child(t("claude.working")))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .flex_none()
                    .border_t_1()
                    .border_color(c(ui.border))
                    .when_some(self.active_file.clone().filter(|_| self.attach_file), |d, file| {
                        let name = file.rsplit('/').next().unwrap_or(&file).to_string();
                        d.child(
                            div()
                                .id("claude-attachment")
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_xs()
                                .text_color(c(ui.text_muted))
                                .cursor_pointer()
                                .tooltip(crate::ui_kit::tooltip(t("claude.detach"), None))
                                .child(crate::ui_kit::file_icon(&name, 12.))
                                .child(name)
                                .child("×")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.attach_file = false;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(self.input.clone()))
                            .child(
                                div()
                                    .id("claude-send")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .text_xs()
                                    .cursor_pointer()
                                    .bg(c(if self.running { ui.surface_raised } else { ui.accent }))
                                    .text_color(c(if self.running { ui.text } else { ui.accent_text }))
                                    .child(if self.running { t("claude.stop") } else { t("claude.send") })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.running {
                                            this.stop(&StopClaude, window, cx)
                                        } else {
                                            this.send(&SendToClaude, window, cx)
                                        }
                                    })),
                            ),
                    ),
            )
    }
}
