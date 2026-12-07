//! Debugging: the session with a debug adapter (DAP), breakpoints, and the
//! Run and Debug panel (toolbar, variables, watch, call stack, breakpoints,
//! debug console).

use crate::input::{InputEvent, TextInput};
use crate::theme::{ActiveTheme, c};
use ember_dap::{AdapterEvent, Client, Configuration};
use ember_i18n::{t, tf};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, SharedString, Subscription,
    Task, Window, actions, div, prelude::*, px, svg,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

actions!(debug_panel, [EvaluateInConsole, AddWatch, SaveBreakpointEdit, CancelBreakpointEdit]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", EvaluateInConsole, Some("DebugConsoleInput")),
        KeyBinding::new("enter", AddWatch, Some("DebugWatchInput")),
        KeyBinding::new("enter", SaveBreakpointEdit, Some("DebugBreakpointInput")),
        KeyBinding::new("escape", CancelBreakpointEdit, Some("DebugBreakpointInput")),
    ]);
}

/// Connects to an adapter: tests replace this with an in-process fake.
pub type Launcher =
    Arc<dyn Fn(&Configuration, &Path, Box<dyn Fn(AdapterEvent) + Send + Sync>) -> Result<Client, String> + Send + Sync>;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_DAP_LAUNCHER: std::cell::RefCell<Option<Launcher>> = const { std::cell::RefCell::new(None) };
}

fn launcher() -> Launcher {
    #[cfg(test)]
    if let Some(l) = TEST_DAP_LAUNCHER.with(|l| l.borrow().clone()) {
        return l;
    }
    Arc::new(|config: &Configuration, root: &Path, on_event| {
        let cmd = ember_dap::adapter_command(config, ember_lsp::find_executable)?;
        Client::spawn(&cmd, root, on_event).map_err(|e| format!("{}: {e}", cmd[0]))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Starting,
    Running,
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// 1-based.
    pub line: usize,
}

#[derive(Clone, Debug)]
pub struct Var {
    pub name: String,
    pub value: String,
    pub reference: i64,
    pub children: Option<Vec<Var>>,
    pub expanded: bool,
}

pub enum DebugEvent {
    /// Execution stopped here (1-based line): show it.
    Stopped {
        path: PathBuf,
        line: usize,
    },
    /// The session ended (or the stop location went away).
    Ended,
    /// Breakpoints changed (editors redraw their gutter dots).
    Breakpoints,
    Notice(String, bool),
    /// The adapter asks to start the program in a terminal; answer with
    /// [`DebugModel::respond_run_in_terminal`].
    RunInTerminal(i64, ember_dap::RunInTerminal),
}

/// What a breakpoint does besides stopping. Empty strings mean "not set".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Breakpoint {
    /// Stop only when this expression is true.
    pub condition: String,
    /// Stop only when the hit count matches, e.g. `5` or `>= 3` (adapter syntax).
    pub hit_condition: String,
    /// A logpoint: print this instead of stopping; `{expr}` is interpolated.
    pub log_message: String,
}

impl Breakpoint {
    /// The `SourceBreakpoint` sent to the adapter.
    pub fn to_dap(&self, line: usize) -> Value {
        let mut bp = json!({"line": line});
        for (key, value) in
            [("condition", &self.condition), ("hitCondition", &self.hit_condition), ("logMessage", &self.log_message)]
        {
            if !value.trim().is_empty() {
                bp[key] = json!(value.trim());
            }
        }
        bp
    }

    /// How the gutter draws it.
    pub fn mark(&self) -> BreakpointMark {
        if !self.log_message.trim().is_empty() {
            BreakpointMark::Log
        } else if !self.condition.trim().is_empty() || !self.hit_condition.trim().is_empty() {
            BreakpointMark::Conditional
        } else {
            BreakpointMark::Plain
        }
    }

    /// One line for the Breakpoints list, if it's more than a plain breakpoint.
    pub fn summary(&self) -> Option<String> {
        let (c, h, l) = (self.condition.trim(), self.hit_condition.trim(), self.log_message.trim());
        let mut parts = Vec::new();
        if !c.is_empty() {
            parts.push(tf("debug.bp_when", &[("expr", &c)]));
        }
        if !h.is_empty() {
            parts.push(tf("debug.bp_hits", &[("count", &h)]));
        }
        if !l.is_empty() {
            parts.push(tf("debug.bp_log", &[("message", &l)]));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

pub use crate::editor::BreakpointMark;

/// An exception filter an adapter offers (`exceptionBreakpointFilters`),
/// such as "Raised Exceptions" or "Uncaught Exceptions".
#[derive(Clone, Debug, PartialEq)]
pub struct ExceptionFilter {
    pub id: String,
    pub label: String,
    pub default: bool,
}

pub struct DebugModel {
    client: Option<Arc<Client>>,
    /// The adapter's answer to `initialize`, once it has come.
    capabilities: Option<Value>,
    /// `initialized` arrived before the capabilities; configure when they do.
    initialized_pending: bool,
    /// The exception filters each adapter type offers. Kept after a session
    /// ends so they can be set before the next one.
    pub exception_filters: BTreeMap<String, Vec<ExceptionFilter>>,
    /// The user's choices by adapter type and filter; the rest use the
    /// adapter's default.
    exception_choices: BTreeMap<(String, String), bool>,
    /// Why the program is paused, when it stopped on an exception.
    pub exception: Option<String>,
    /// The program's threads at the last stop.
    pub threads: Vec<(i64, String)>,
    pub config: Option<Configuration>,
    pub state: State,
    /// Breakpoints by file and 1-based line.
    pub breakpoints: BTreeMap<PathBuf, BTreeMap<usize, Breakpoint>>,
    thread: Option<i64>,
    /// The adapter has had the initial breakpoints (after its `initialized` event).
    breakpoints_sent: bool,
    pub frames: Vec<Frame>,
    pub selected_frame: usize,
    /// Top-level scopes with their variables.
    pub scopes: Vec<Var>,
    pub watches: Vec<(String, Option<String>)>,
    pub console: Vec<(String, String)>,
    root: Option<PathBuf>,
    _events: Option<Task<()>>,
}

impl EventEmitter<DebugEvent> for DebugModel {}

const MAX_CONSOLE: usize = 2000;

impl DebugModel {
    pub fn new() -> Self {
        Self {
            client: None,
            capabilities: None,
            initialized_pending: false,
            exception_filters: BTreeMap::new(),
            exception_choices: BTreeMap::new(),
            exception: None,
            threads: Vec::new(),
            config: None,
            state: State::Idle,
            breakpoints: BTreeMap::new(),
            thread: None,
            breakpoints_sent: false,
            frames: Vec::new(),
            selected_frame: 0,
            scopes: Vec::new(),
            watches: Vec::new(),
            console: Vec::new(),
            root: None,
            _events: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.state != State::Idle
    }

    fn log(&mut self, category: &str, text: impl Into<String>) {
        self.console.push((category.to_string(), text.into()));
        if self.console.len() > MAX_CONSOLE {
            let extra = self.console.len() - MAX_CONSOLE;
            self.console.drain(..extra);
        }
    }

    /// Breakpoint lines (0-based) and how to draw them, for an editor.
    pub fn lines_for(&self, path: &Path) -> Vec<(usize, BreakpointMark)> {
        self.breakpoints.get(path).map(|s| s.iter().map(|(l, bp)| (l - 1, bp.mark())).collect()).unwrap_or_default()
    }

    pub fn breakpoint(&self, path: &Path, line: usize) -> Option<&Breakpoint> {
        self.breakpoints.get(path).and_then(|s| s.get(&line))
    }

    /// Adds or removes a breakpoint (1-based line), live in a running session.
    pub fn toggle_breakpoint(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        let set = self.breakpoints.entry(path.clone()).or_default();
        if set.remove(&line).is_none() {
            set.insert(line, Breakpoint::default());
        }
        if set.is_empty() {
            self.breakpoints.remove(&path);
        }
        self.breakpoints_changed(&path, cx);
    }

    /// Adds a breakpoint or changes its condition, hit count or log message.
    pub fn set_breakpoint(&mut self, path: PathBuf, line: usize, bp: Breakpoint, cx: &mut Context<Self>) {
        self.breakpoints.entry(path.clone()).or_default().insert(line, bp);
        self.breakpoints_changed(&path, cx);
    }

    pub fn remove_breakpoint(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        if self.breakpoint(&path, line).is_some() {
            self.toggle_breakpoint(path, line, cx);
        }
    }

    /// Moves breakpoints after an edit: `moves` are (old line, new line),
    /// 1-based, all applied at once. Two that meet keep the first.
    pub fn move_breakpoints(&mut self, path: &Path, moves: &[(usize, usize)], cx: &mut Context<Self>) {
        let Some(old) = self.breakpoints.get(path) else { return };
        let mut new = BTreeMap::new();
        for (line, bp) in old {
            let to = moves.iter().find(|(from, _)| from == line).map_or(*line, |m| m.1);
            new.entry(to).or_insert_with(|| bp.clone());
        }
        if new != *old {
            self.breakpoints.insert(path.to_path_buf(), new);
            self.breakpoints_changed(path, cx);
        }
    }

    fn breakpoints_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.send_breakpoints(path, cx);
        cx.emit(DebugEvent::Breakpoints);
        cx.notify();
    }

    fn dap_breakpoints(&self, path: &Path) -> Vec<Value> {
        self.breakpoints.get(path).map(|s| s.iter().map(|(l, bp)| bp.to_dap(*l)).collect()).unwrap_or_default()
    }

    fn send_breakpoints(&self, path: &Path, cx: &mut Context<Self>) {
        // Before `initialized` the adapter gets every breakpoint at once; after
        // it, each change is sent as it happens (even while still starting).
        let Some(client) = self.client.clone().filter(|_| self.breakpoints_sent) else { return };
        let lines = self.dap_breakpoints(path);
        let req = client.request("setBreakpoints", json!({"source": {"path": path}, "breakpoints": lines}));
        cx.background_spawn(async move {
            let _ = req.await;
        })
        .detach();
    }

    /// Starts a session with `config` in `root`.
    pub fn start(&mut self, config: Configuration, root: PathBuf, file: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.is_active() {
            return;
        }
        self.state = State::Starting;
        self.console.clear();
        self.config = Some(config.clone());
        self.root = Some(root.clone());
        self.log("info", tf("debug.starting", &[("name", &config.name)]));
        cx.notify();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<AdapterEvent>();
        let launch = launcher();
        cx.spawn(async move |this, cx| {
            // The configuration's build step first (e.g. cargo build).
            if let Some(cmd) = config.pre_launch.clone() {
                let r = root.clone();
                let out = cx.background_spawn(async move { run_shell(&cmd, &r) }).await;
                let ok = this
                    .update(cx, |this, cx| match out {
                        Ok(text) => {
                            this.log("info", text);
                            true
                        }
                        Err(text) => {
                            this.log("stderr", text);
                            this.end(Some(t("debug.prelaunch_failed").into()), cx);
                            false
                        }
                    })
                    .unwrap_or(false);
                if !ok {
                    return;
                }
            }
            let cfg = config.clone();
            let r = root.clone();
            let client = cx
                .background_spawn(async move {
                    launch(
                        &cfg,
                        &r,
                        Box::new(move |e| {
                            let _ = tx.unbounded_send(e);
                        }),
                    )
                })
                .await;
            let client = match client {
                Ok(c) => Arc::new(c),
                Err(e) => {
                    this.update(cx, |this, cx| this.end(Some(tf("debug.couldnt_start", &[("error", &e)])), cx)).ok();
                    return;
                }
            };
            let init = client.request("initialize", Client::initialize_arguments(&config.kind));
            let ok = this
                .update(cx, |this, cx| {
                    this.client = Some(client.clone());
                    // Adapter events, processed in order on the UI thread.
                    this._events = Some(cx.spawn(async move |this, cx| {
                        use futures::StreamExt as _;
                        while let Some(e) = rx.next().await {
                            if this.update(cx, |this, cx| this.on_event(e, cx)).is_err() {
                                return;
                            }
                        }
                    }));
                })
                .is_ok();
            if !ok {
                return;
            }
            let caps = match init.await {
                Ok(caps) => caps,
                Err(e) => {
                    // The usual cause: the adapter itself isn't installed.
                    let hint = match config.kind.as_str() {
                        "debugpy" => " (pip install debugpy)",
                        "lldb-dap" => " (lldb-dap comes with LLVM)",
                        "codelldb" => " (codelldb comes with the CodeLLDB extension)",
                        "gdb" => " (gdb 14 or newer)",
                        _ => "",
                    };
                    let error = format!("{e}{hint}");
                    this.update(cx, |this, cx| this.end(Some(tf("debug.couldnt_start", &[("error", &error)])), cx))
                        .ok();
                    return;
                }
            };
            this.update(cx, |this, cx| this.set_capabilities(caps, cx)).ok();
            // Many adapters answer `launch` only after configurationDone, so
            // don't wait for it here: the `initialized` event continues.
            let file = file.clone();
            let args = config.arguments(&root, file.as_deref());
            let launch_req = client.request(&config.request, args);
            let result = launch_req.await;
            if let Err(e) = result {
                this.update(cx, |this, cx| this.end(Some(tf("debug.couldnt_start", &[("error", &e)])), cx)).ok();
            }
        })
        .detach();
    }

    fn on_event(&mut self, event: AdapterEvent, cx: &mut Context<Self>) {
        let (name, body) = match event {
            AdapterEvent::Exited => {
                self.end(None, cx);
                return;
            }
            AdapterEvent::Event { event, body } => (event, body),
            AdapterEvent::RunInTerminal { request_seq, arguments } => {
                match ember_dap::RunInTerminal::parse(&arguments) {
                    Ok(request) => cx.emit(DebugEvent::RunInTerminal(request_seq, request)),
                    Err(e) => self.respond_run_in_terminal(request_seq, Err(e)),
                }
                return;
            }
        };
        match name.as_str() {
            "initialized" => {
                if self.capabilities.is_some() {
                    self.configure(cx);
                } else {
                    self.initialized_pending = true;
                }
            }
            "stopped" => {
                self.state = State::Stopped;
                self.thread = body.get("threadId").and_then(Value::as_i64).or(self.thread);
                self.exception = None;
                if body.get("reason").and_then(Value::as_str) == Some("exception") {
                    self.stopped_on_exception(&body, cx);
                }
                self.refresh_stack(cx);
            }
            "continued" => {
                self.state = State::Running;
                self.frames.clear();
                self.scopes.clear();
                self.exception = None;
                cx.emit(DebugEvent::Ended);
            }
            "output" => {
                let category = body.get("category").and_then(Value::as_str).unwrap_or("console").to_string();
                if category != "telemetry"
                    && let Some(text) = body.get("output").and_then(Value::as_str)
                {
                    self.log(&category, text.trim_end_matches(['\r', '\n']));
                }
            }
            "exited" => {
                let code = body.get("exitCode").and_then(Value::as_i64).unwrap_or(0);
                self.log("info", tf("debug.exited", &[("code", &code)]));
            }
            "terminated" => self.end(None, cx),
            _ => {}
        }
        cx.notify();
    }

    fn set_capabilities(&mut self, caps: Value, cx: &mut Context<Self>) {
        let filters: Vec<ExceptionFilter> = caps
            .get("exceptionBreakpointFilters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|f| {
                let id = f.get("filter")?.as_str()?.to_string();
                Some(ExceptionFilter {
                    label: f.get("label").and_then(Value::as_str).unwrap_or(&id).to_string(),
                    default: f.get("default").and_then(Value::as_bool).unwrap_or(false),
                    id,
                })
            })
            .collect();
        if let Some(kind) = self.config.as_ref().map(|c| c.kind.clone()) {
            self.exception_filters.insert(kind, filters);
        }
        self.capabilities = Some(caps);
        if std::mem::take(&mut self.initialized_pending) {
            self.configure(cx);
        }
        cx.notify();
    }

    fn supports(&self, capability: &str) -> bool {
        self.capabilities.as_ref().and_then(|c| c.get(capability)).and_then(Value::as_bool).unwrap_or(false)
    }

    /// The exception filters of the current (or last) session's adapter,
    /// with whether each is on.
    pub fn exception_filters(&self) -> Vec<(ExceptionFilter, bool)> {
        let Some(kind) = self.config.as_ref().map(|c| c.kind.as_str()) else { return Vec::new() };
        self.exception_filters
            .get(kind)
            .into_iter()
            .flatten()
            .map(|f| {
                let on = self.exception_choices.get(&(kind.to_string(), f.id.clone())).copied().unwrap_or(f.default);
                (f.clone(), on)
            })
            .collect()
    }

    fn exception_arguments(&self) -> Option<Value> {
        let filters = self.exception_filters();
        if filters.is_empty() {
            return None;
        }
        let on: Vec<String> = filters.into_iter().filter(|(_, on)| *on).map(|(f, _)| f.id).collect();
        Some(json!({ "filters": on }))
    }

    /// Turns an exception filter on or off; a running session hears at once.
    pub fn toggle_exception_filter(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(kind) = self.config.as_ref().map(|c| c.kind.clone()) else { return };
        let Some(on) = self.exception_filters().into_iter().find(|(f, _)| f.id == id).map(|(_, on)| on) else {
            return;
        };
        self.exception_choices.insert((kind, id.to_string()), !on);
        if let (Some(client), true, Some(args)) =
            (self.client.clone(), self.breakpoints_sent, self.exception_arguments())
        {
            let req = client.request("setExceptionBreakpoints", args);
            cx.spawn(async move |this, cx| {
                if let Err(e) = req.await {
                    this.update(cx, |_, cx| cx.emit(DebugEvent::Notice(e.to_string(), true))).ok();
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// After `initialized`: breakpoints, exception filters, then configurationDone.
    fn configure(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else { return };
        let mut requests: Vec<_> = self
            .breakpoints
            .keys()
            .map(|path| {
                let bps = self.dap_breakpoints(path);
                client.request("setBreakpoints", json!({"source": {"path": path}, "breakpoints": bps}))
            })
            .collect();
        if let Some(args) = self.exception_arguments() {
            requests.push(client.request("setExceptionBreakpoints", args));
        }
        self.breakpoints_sent = true;
        let done = client.clone();
        cx.spawn(async move |this, cx| {
            for r in requests {
                let _ = r.await;
            }
            let _ = done.request("configurationDone", Value::Null).await;
            this.update(cx, |this, cx| {
                if this.state == State::Starting {
                    this.state = State::Running;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A stop on an exception: say what it was (with `exceptionInfo` when the
    /// adapter has it) in the panel and the console.
    fn stopped_on_exception(&mut self, body: &Value, cx: &mut Context<Self>) {
        let text = ["description", "text"]
            .iter()
            .find_map(|k| body.get(*k).and_then(Value::as_str))
            .unwrap_or_default()
            .to_string();
        self.exception = Some(text.clone());
        let (Some(client), Some(thread), true) =
            (self.client.clone(), self.thread, self.supports("supportsExceptionInfoRequest"))
        else {
            self.log("stderr", tf("debug.paused_on_exception", &[("text", &text)]));
            return;
        };
        let req = client.request("exceptionInfo", json!({ "threadId": thread }));
        cx.spawn(async move |this, cx| {
            let info = req.await.ok();
            this.update(cx, |this, cx| {
                let detail = info.and_then(|b| {
                    let id = b.get("exceptionId").and_then(Value::as_str).unwrap_or_default();
                    let description = b.get("description").and_then(Value::as_str).unwrap_or_default();
                    match (id.is_empty(), description.is_empty()) {
                        (true, true) => None,
                        (false, true) => Some(id.to_string()),
                        (true, false) => Some(description.to_string()),
                        (false, false) => Some(format!("{id}: {description}")),
                    }
                });
                let text = detail.unwrap_or(text);
                this.log("stderr", tf("debug.paused_on_exception", &[("text", &text)]));
                // Only if still paused on that exception.
                if this.exception.is_some() {
                    this.exception = Some(text);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Tells the adapter whether the program's terminal started.
    pub fn respond_run_in_terminal(&mut self, request_seq: i64, result: Result<(), String>) {
        if let Err(e) = &result {
            self.log("stderr", e.clone());
        }
        if let Some(client) = &self.client {
            client.respond(request_seq, "runInTerminal", result.map(|()| json!({})));
        }
    }

    /// The thread whose stack is shown.
    pub fn thread(&self) -> Option<i64> {
        self.thread
    }

    /// Shows another thread's stack (while paused).
    pub fn select_thread(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.state != State::Stopped || self.thread == Some(id) {
            return;
        }
        self.thread = Some(id);
        self.refresh_stack(cx);
        cx.notify();
    }

    /// After a stop: the threads, the stack, then the top frame's variables.
    fn refresh_stack(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else { return };
        let thread = self.thread;
        cx.spawn(async move |this, cx| {
            let threads: Vec<(i64, String)> = client
                .request("threads", Value::Null)
                .await
                .ok()
                .and_then(|b| b.get("threads").and_then(Value::as_array).cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|t| Some((t.get("id")?.as_i64()?, t.get("name").and_then(Value::as_str)?.to_string())))
                .collect();
            // Keep the thread that stopped (or was picked) if it's still there.
            let thread = thread
                .filter(|t| threads.is_empty() || threads.iter().any(|(id, _)| id == t))
                .or(threads.first().map(|t| t.0))
                .unwrap_or(1);
            let body = client.request("stackTrace", json!({"threadId": thread, "startFrame": 0, "levels": 50})).await;
            let frames: Vec<Frame> = body
                .ok()
                .and_then(|b| b.get("stackFrames").and_then(Value::as_array).cloned())
                .unwrap_or_default()
                .iter()
                .map(|f| Frame {
                    id: f["id"].as_i64().unwrap_or(0),
                    name: f["name"].as_str().unwrap_or("?").to_string(),
                    path: f.pointer("/source/path").and_then(Value::as_str).map(PathBuf::from),
                    line: f["line"].as_u64().unwrap_or(1) as usize,
                })
                .collect();
            this.update(cx, |this, cx| {
                // A newer stop or pick has superseded this one.
                if this.thread.is_some_and(|t| t != thread) {
                    return;
                }
                this.thread = Some(thread);
                this.threads = threads;
                this.frames = frames;
                this.select_frame(0, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows a frame: its location, scopes and watches.
    pub fn select_frame(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(frame) = self.frames.get(ix).cloned() else { return };
        self.selected_frame = ix;
        if let Some(path) = frame.path.clone() {
            cx.emit(DebugEvent::Stopped { path, line: frame.line });
        }
        let Some(client) = self.client.clone() else { return };
        let watches: Vec<String> = self.watches.iter().map(|(e, _)| e.clone()).collect();
        cx.spawn(async move |this, cx| {
            let scopes = client.request("scopes", json!({"frameId": frame.id})).await.ok();
            let mut out = Vec::new();
            for (i, s) in scopes.and_then(|b| b["scopes"].as_array().cloned()).unwrap_or_default().iter().enumerate() {
                let reference = s["variablesReference"].as_i64().unwrap_or(0);
                let expensive = s["expensive"].as_bool().unwrap_or(false);
                // The first (local) scope starts open.
                let children = if i == 0 && !expensive { fetch_vars(&client, reference).await } else { None };
                out.push(Var {
                    name: s["name"].as_str().unwrap_or("?").to_string(),
                    value: String::new(),
                    reference,
                    expanded: children.is_some(),
                    children,
                });
            }
            let mut values = Vec::new();
            for w in watches {
                values.push((w.clone(), evaluate(&client, &w, frame.id, "watch").await));
            }
            this.update(cx, |this, cx| {
                this.scopes = out;
                this.watches = values;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens or closes a variable (path of indexes from the scope list).
    pub fn toggle_var(&mut self, path: Vec<usize>, cx: &mut Context<Self>) {
        let Some(var) = var_at(&mut self.scopes, &path) else { return };
        if var.expanded {
            var.expanded = false;
            cx.notify();
            return;
        }
        var.expanded = true;
        if var.children.is_some() || var.reference == 0 {
            cx.notify();
            return;
        }
        let (Some(client), reference) = (self.client.clone(), var.reference) else { return };
        cx.spawn(async move |this, cx| {
            let children = fetch_vars(&client, reference).await;
            this.update(cx, |this, cx| {
                if let Some(v) = var_at(&mut this.scopes, &path) {
                    v.children = children;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn frame_id(&self) -> Option<i64> {
        self.frames.get(self.selected_frame).map(|f| f.id)
    }

    pub fn add_watch(&mut self, expr: String, cx: &mut Context<Self>) {
        if expr.trim().is_empty() {
            return;
        }
        self.watches.push((expr.clone(), None));
        if let (Some(client), Some(frame)) = (self.client.clone(), self.frame_id()) {
            cx.spawn(async move |this, cx| {
                let value = evaluate(&client, &expr, frame, "watch").await;
                this.update(cx, |this, cx| {
                    if let Some(w) = this.watches.iter_mut().rev().find(|(e, _)| *e == expr) {
                        w.1 = value;
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    pub fn remove_watch(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.watches.len() {
            self.watches.remove(ix);
            cx.notify();
        }
    }

    /// The debug console: evaluates in the selected frame.
    pub fn evaluate_in_console(&mut self, expr: String, cx: &mut Context<Self>) {
        if expr.trim().is_empty() {
            return;
        }
        self.log("input", format!("> {expr}"));
        let Some(client) = self.client.clone() else { return };
        let frame = self.frame_id().unwrap_or(0);
        cx.spawn(async move |this, cx| {
            let value = evaluate(&client, &expr, frame, "repl").await;
            this.update(cx, |this, cx| {
                this.log("result", value.unwrap_or_else(|| t("debug.no_value").to_string()));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn thread_request(&mut self, command: &str, cx: &mut Context<Self>) {
        let (Some(client), Some(thread)) = (self.client.clone(), self.thread) else { return };
        if command != "pause" {
            self.state = State::Running;
            self.frames.clear();
            self.scopes.clear();
            self.exception = None;
            cx.emit(DebugEvent::Ended);
        }
        let req = client.request(command, json!({"threadId": thread}));
        cx.spawn(async move |this, cx| {
            if let Err(e) = req.await {
                this.update(cx, |_, cx| cx.emit(DebugEvent::Notice(e.to_string(), true))).ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub fn continue_(&mut self, cx: &mut Context<Self>) {
        self.thread_request("continue", cx);
    }
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.thread_request("pause", cx);
    }
    pub fn step_over(&mut self, cx: &mut Context<Self>) {
        self.thread_request("next", cx);
    }
    pub fn step_into(&mut self, cx: &mut Context<Self>) {
        self.thread_request("stepIn", cx);
    }
    pub fn step_out(&mut self, cx: &mut Context<Self>) {
        self.thread_request("stepOut", cx);
    }

    /// Ends the session (and the program).
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(client) = self.client.clone() {
            let req = client.request("disconnect", json!({"terminateDebuggee": true}));
            cx.background_spawn(async move {
                let _ = req.await;
            })
            .detach();
        }
        self.end(None, cx);
    }

    /// Stops and starts the same configuration again.
    pub fn restart(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        let (Some(config), Some(root)) = (self.config.clone(), self.root.clone()) else { return };
        self.stop(cx);
        self.start(config, root, file, cx);
    }

    fn end(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if let Some(e) = &error {
            self.log("stderr", e.clone());
            cx.emit(DebugEvent::Notice(e.clone(), true));
        }
        if self.state != State::Idle {
            self.log("info", t("debug.ended"));
        }
        self.client = None;
        self.capabilities = None;
        self.initialized_pending = false;
        self.exception = None;
        self.threads.clear();
        self.state = State::Idle;
        self.breakpoints_sent = false;
        self.thread = None;
        self.frames.clear();
        self.scopes.clear();
        self._events = None;
        cx.emit(DebugEvent::Ended);
        cx.notify();
    }
}

fn var_at<'a>(vars: &'a mut [Var], path: &[usize]) -> Option<&'a mut Var> {
    let (first, rest) = path.split_first()?;
    let v = vars.get_mut(*first)?;
    if rest.is_empty() { Some(v) } else { var_at(v.children.as_mut()?, rest) }
}

async fn fetch_vars(client: &Client, reference: i64) -> Option<Vec<Var>> {
    let body = client.request("variables", json!({"variablesReference": reference})).await.ok()?;
    Some(
        body["variables"]
            .as_array()?
            .iter()
            .map(|v| Var {
                name: v["name"].as_str().unwrap_or("?").to_string(),
                value: v["value"].as_str().unwrap_or("").to_string(),
                reference: v["variablesReference"].as_i64().unwrap_or(0),
                children: None,
                expanded: false,
            })
            .collect(),
    )
}

async fn evaluate(client: &Client, expr: &str, frame: i64, context: &str) -> Option<String> {
    let body = client.request("evaluate", json!({"expression": expr, "frameId": frame, "context": context})).await;
    match body {
        Ok(b) => b["result"].as_str().map(str::to_string),
        Err(e) => Some(e.to_string()),
    }
}

/// Runs a configuration's pre-launch command; the output either way.
fn run_shell(cmd: &str, cwd: &Path) -> Result<String, String> {
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/d", "/c", cmd]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", cmd]);
        c
    };
    command.current_dir(cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let out = command.output().map_err(|e| format!("{cmd}: {e}"))?;
    let text = format!("$ {cmd}\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text.trim_end().to_string()) } else { Err(text.trim_end().to_string()) }
}

// ------------------------------------------------------------------ panel

pub enum DebugPanelEvent {
    /// Start a configuration (the workspace supplies the folder and file).
    Start(usize),
    /// Open a file at a 1-based line.
    Open(PathBuf, usize),
    CreateLaunchFile,
}

/// Which part of a breakpoint the inline editor changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakpointField {
    Condition,
    HitCount,
    LogMessage,
}

impl BreakpointField {
    const ALL: [BreakpointField; 3] = [Self::Condition, Self::HitCount, Self::LogMessage];

    fn label(self) -> &'static str {
        match self {
            Self::Condition => t("debug.bp_condition"),
            Self::HitCount => t("debug.bp_hit_count"),
            Self::LogMessage => t("debug.bp_log_message"),
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Condition => t("debug.bp_condition_placeholder"),
            Self::HitCount => t("debug.bp_hit_count_placeholder"),
            Self::LogMessage => t("debug.bp_log_message_placeholder"),
        }
    }

    fn of(self, bp: &mut Breakpoint) -> &mut String {
        match self {
            Self::Condition => &mut bp.condition,
            Self::HitCount => &mut bp.hit_condition,
            Self::LogMessage => &mut bp.log_message,
        }
    }
}

/// A breakpoint being edited in the Breakpoints list.
struct BreakpointEdit {
    path: PathBuf,
    line: usize,
    field: BreakpointField,
    draft: Breakpoint,
}

pub struct DebugPanel {
    model: Entity<DebugModel>,
    /// Configurations to offer when idle.
    pub configs: Vec<Configuration>,
    pub config_error: Option<String>,
    console_input: Entity<TextInput>,
    watch_input: Entity<TextInput>,
    bp_input: Entity<TextInput>,
    editing: Option<BreakpointEdit>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DebugPanelEvent> for DebugPanel {}

impl Focusable for DebugPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DebugPanel {
    pub fn new(model: Entity<DebugModel>, cx: &mut Context<Self>) -> Self {
        let console_input = cx.new(|cx| TextInput::new(t("debug.console_placeholder"), cx));
        let watch_input = cx.new(|cx| TextInput::new(t("debug.watch_placeholder"), cx));
        let bp_input = cx.new(|cx| TextInput::new(t("debug.bp_condition_placeholder"), cx));
        let subs = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe(&console_input, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        Self {
            model,
            configs: Vec::new(),
            config_error: None,
            console_input,
            watch_input,
            bp_input,
            editing: None,
            focus_handle: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn evaluate(&mut self, _: &EvaluateInConsole, _: &mut Window, cx: &mut Context<Self>) {
        let expr = self.console_input.read(cx).text().to_string();
        self.console_input.update(cx, |i, cx| i.set_text("", cx));
        self.model.update(cx, |m, cx| m.evaluate_in_console(expr, cx));
    }

    /// Opens the inline editor for the breakpoint at `path`:`line` (1-based).
    pub fn begin_breakpoint_edit(&mut self, path: PathBuf, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.model.read(cx).breakpoint(&path, line).cloned().unwrap_or_default();
        let field = if !draft.log_message.is_empty() {
            BreakpointField::LogMessage
        } else if draft.condition.is_empty() && !draft.hit_condition.is_empty() {
            BreakpointField::HitCount
        } else {
            BreakpointField::Condition
        };
        self.editing = Some(BreakpointEdit { path, line, field, draft });
        self.show_field(field, cx);
        window.focus(&self.bp_input.focus_handle(cx));
        cx.notify();
    }

    /// Keeps what was typed for the current field and shows `field` instead.
    fn switch_breakpoint_field(&mut self, field: BreakpointField, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.bp_input.read(cx).text().to_string();
        let Some(edit) = self.editing.as_mut() else { return };
        *edit.field.of(&mut edit.draft) = text;
        edit.field = field;
        self.show_field(field, cx);
        window.focus(&self.bp_input.focus_handle(cx));
        cx.notify();
    }

    fn show_field(&mut self, field: BreakpointField, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.as_mut() else { return };
        let text = field.of(&mut edit.draft).clone();
        self.bp_input.update(cx, |i, cx| {
            i.set_placeholder(field.placeholder());
            i.set_text(&text, cx);
        });
    }

    fn save_breakpoint_edit(&mut self, _: &SaveBreakpointEdit, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.bp_input.read(cx).text().to_string();
        let Some(mut edit) = self.editing.take() else { return };
        *edit.field.of(&mut edit.draft) = text;
        self.model.update(cx, |m, cx| m.set_breakpoint(edit.path, edit.line, edit.draft, cx));
        cx.notify();
    }

    fn cancel_breakpoint_edit(&mut self, _: &CancelBreakpointEdit, _: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn breakpoint_edit_for_test(&self) -> Option<(PathBuf, usize, BreakpointField)> {
        self.editing.as_ref().map(|e| (e.path.clone(), e.line, e.field))
    }

    #[cfg(test)]
    pub(crate) fn switch_breakpoint_field_for_test(
        &mut self,
        field: BreakpointField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switch_breakpoint_field(field, window, cx);
    }

    #[cfg(test)]
    pub(crate) fn breakpoint_input_for_test(&self) -> Entity<TextInput> {
        self.bp_input.clone()
    }

    fn breakpoint_editor(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let edit = self.editing.as_ref()?;
        let ui = cx.theme().ui.clone();
        let tabs = BreakpointField::ALL.into_iter().map(|field| {
            let selected = field == edit.field;
            div()
                .id(SharedString::from(format!("bp-field-{field:?}")))
                .debug_selector(move || format!("bp-field-{field:?}"))
                .px_2()
                .py(px(1.))
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(selected, |d| d.bg(c(ui.accent)).text_color(c(ui.accent_text)))
                .when(!selected, |d| d.text_color(c(ui.text_muted)).hover(|s| s.bg(c(ui.hover))))
                .child(field.label())
                .on_click(cx.listener(move |this, _, window, cx| this.switch_breakpoint_field(field, window, cx)))
        });
        Some(
            div()
                .key_context("DebugBreakpointInput")
                .on_action(cx.listener(Self::save_breakpoint_edit))
                .on_action(cx.listener(Self::cancel_breakpoint_edit))
                .mx_2()
                .mb_1()
                .p_1()
                .flex()
                .flex_col()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(c(ui.accent))
                .bg(c(ui.surface))
                .child(div().flex().gap_1().children(tabs))
                .child(self.bp_input.clone())
                .child(div().text_xs().text_color(c(ui.text_muted)).child(t("debug.bp_edit_hint")))
                .into_any_element(),
        )
    }

    fn add_watch(&mut self, _: &AddWatch, _: &mut Window, cx: &mut Context<Self>) {
        let expr = self.watch_input.read(cx).text().to_string();
        self.watch_input.update(cx, |i, cx| i.set_text("", cx));
        self.model.update(cx, |m, cx| m.add_watch(expr, cx));
    }

    fn vars(
        &self,
        vars: &[Var],
        path: Vec<usize>,
        depth: usize,
        out: &mut Vec<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let ui = cx.theme().ui.clone();
        for (i, v) in vars.iter().enumerate() {
            let mut p = path.clone();
            p.push(i);
            let expandable = v.reference != 0;
            let id =
                SharedString::from(format!("var-{}", p.iter().map(|n| n.to_string()).collect::<Vec<_>>().join("-")));
            let key = p.clone();
            out.push(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(20.))
                    .pl(px(8. + depth as f32 * 12.))
                    .pr_2()
                    .text_sm()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .when(expandable, |d| d.cursor_pointer().hover(|s| s.bg(c(ui.hover))))
                    .child(div().w(px(12.)).flex_none().when(expandable, |d| {
                        d.child(
                            svg()
                                .path(if v.expanded { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" })
                                .size(px(10.))
                                .text_color(c(ui.text_muted)),
                        )
                    }))
                    .child(div().flex_none().text_color(c(ui.accent)).child(v.name.clone()))
                    .when(!v.value.is_empty(), |d| {
                        d.child(div().flex_none().text_color(c(ui.text_muted)).child(":"))
                            .child(div().min_w_0().overflow_hidden().text_color(c(ui.text)).child(v.value.clone()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let key = key.clone();
                        this.model.update(cx, |m, cx| m.toggle_var(key, cx))
                    }))
                    .into_any_element(),
            );
            if v.expanded
                && let Some(children) = &v.children
            {
                self.vars(children, p, depth + 1, out, cx);
            }
        }
    }
}

fn section_title(text: &str, ui: &ember_theme::UiColors) -> gpui::Div {
    div()
        .px_3()
        .pt_3()
        .pb_1()
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c(ui.text_muted))
        .child(text.to_string())
}

impl Render for DebugPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let m = self.model.read(cx);
        let state = m.state;
        let tool = |id: &'static str, icon: &'static str, tip: &'static str, keys: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(c(ui.hover)))
                .tooltip(crate::ui_kit::tooltip(t(tip), Some(keys)))
                .child(svg().path(icon).size(px(15.)).text_color(c(ui.text)))
        };
        let mut body = div().flex().flex_col();
        if state == State::Idle {
            // Choose a configuration and start.
            body = body.child(section_title(t("debug.configurations"), &ui));
            if let Some(e) = &self.config_error {
                body = body.child(div().px_3().text_xs().text_color(c(ui.error)).child(e.clone()));
            }
            if self.configs.is_empty() {
                body = body
                    .child(div().px_3().py_1().text_sm().text_color(c(ui.text_muted)).child(t("debug.no_configs")))
                    .child(
                        div()
                            .id("debug-create-launch")
                            .mx_3()
                            .mt_2()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(c(ui.border))
                            .text_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(ui.hover)))
                            .child(t("debug.create_launch"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DebugPanelEvent::CreateLaunchFile))),
                    );
            }
            for (i, conf) in self.configs.iter().enumerate() {
                body = body.child(
                    div()
                        .id(("debug-config", i))
                        .flex()
                        .items_center()
                        .gap_2()
                        .mx_2()
                        .px_2()
                        .h(px(26.))
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(c(ui.hover)))
                        .child(svg().path("icons/debug-continue.svg").size(px(12.)).text_color(c(ui.success)))
                        .child(div().text_sm().child(conf.name.clone()))
                        .child(div().text_xs().text_color(c(ui.text_muted)).child(conf.kind.clone()))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(DebugPanelEvent::Start(i)))),
                );
            }
        } else {
            let model = self.model.clone();
            let act = move |f: fn(&mut DebugModel, &mut Context<DebugModel>)| {
                let model = model.clone();
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| model.update(cx, f)
            };
            let stopped = state == State::Stopped;
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .px_2()
                    .py_1()
                    .child(if stopped {
                        tool("dbg-continue", "icons/debug-continue.svg", "debug.continue", "f5")
                            .on_click(act(DebugModel::continue_))
                    } else {
                        tool("dbg-pause", "icons/debug-pause.svg", "debug.pause", "f6").on_click(act(DebugModel::pause))
                    })
                    .child(
                        tool("dbg-over", "icons/debug-step-over.svg", "debug.step_over", "f10")
                            .on_click(act(DebugModel::step_over)),
                    )
                    .child(
                        tool("dbg-into", "icons/debug-step-into.svg", "debug.step_into", "f11")
                            .on_click(act(DebugModel::step_into)),
                    )
                    .child(
                        tool("dbg-out", "icons/debug-step-out.svg", "debug.step_out", "shift-f11")
                            .on_click(act(DebugModel::step_out)),
                    )
                    .child(
                        tool("dbg-restart", "icons/refresh.svg", "debug.restart", "ctrl-shift-f5")
                            .on_click(cx.listener(|this, _, _, cx| this.model.update(cx, |m, cx| m.restart(None, cx)))),
                    )
                    .child(
                        tool("dbg-stop", "icons/debug-stop.svg", "debug.stop", "shift-f5")
                            .on_click(act(DebugModel::stop)),
                    )
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(c(ui.text_muted)).child(match state {
                        State::Starting => t("debug.state_starting"),
                        State::Running => t("debug.state_running"),
                        _ => t("debug.state_paused"),
                    })),
            );
            if let Some(text) = self.model.read(cx).exception.clone() {
                body = body.child(
                    div()
                        .id("debug-exception")
                        .mx_2()
                        .mt_1()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_l_2()
                        .border_color(c(ui.error))
                        .bg(c(ui.surface))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(c(ui.error))
                                .child(t("debug.exception_title")),
                        )
                        .when(!text.is_empty(), |d| d.child(div().text_sm().child(text))),
                );
            }
            // Variables.
            body = body.child(section_title(t("debug.variables"), &ui));
            let scopes = self.model.read(cx).scopes.clone();
            let mut rows = Vec::new();
            self.vars(&scopes, Vec::new(), 0, &mut rows, cx);
            body = body.children(rows);
            // Threads, when there's more than one.
            let (threads, current) = {
                let m = self.model.read(cx);
                (m.threads.clone(), m.thread())
            };
            if threads.len() > 1 {
                body = body.child(section_title(t("debug.threads"), &ui));
                for (id, name) in threads {
                    body = body.child(
                        div()
                            .id(("thread", id as u64))
                            .debug_selector(move || format!("thread-{id}"))
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .h(px(20.))
                            .text_sm()
                            .cursor_pointer()
                            .when(current == Some(id), |d| d.bg(c(ui.list_selected)))
                            .hover(|s| s.bg(c(ui.hover)))
                            .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(name))
                            .child(div().text_xs().text_color(c(ui.text_muted)).child(format!("#{id}")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model.update(cx, |m, cx| m.select_thread(id, cx))
                            })),
                    );
                }
            }
            // Call stack.
            body = body.child(section_title(t("debug.call_stack"), &ui));
            let (frames, selected) = {
                let m = self.model.read(cx);
                (m.frames.clone(), m.selected_frame)
            };
            for (i, f) in frames.into_iter().enumerate() {
                let file = f
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                body = body.child(
                    div()
                        .id(("frame", i))
                        .flex()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .h(px(20.))
                        .text_sm()
                        .cursor_pointer()
                        .when(i == selected, |d| d.bg(c(ui.list_selected)))
                        .hover(|s| s.bg(c(ui.hover)))
                        .child(div().overflow_hidden().whitespace_nowrap().child(f.name.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(c(ui.text_muted))
                                .child(format!("{file}:{}", f.line)),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.model.update(cx, |m, cx| m.select_frame(i, cx))),
                        ),
                );
            }
        }
        // Watch (usable any time; evaluated while paused).
        let watches = self.model.read(cx).watches.clone();
        body = body.child(section_title(t("debug.watch"), &ui));
        for (i, (expr, value)) in watches.into_iter().enumerate() {
            body = body.child(
                div()
                    .id(("watch", i))
                    .group("watch-row")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .h(px(20.))
                    .text_sm()
                    .child(div().text_color(c(ui.accent)).child(expr))
                    .child(div().text_color(c(ui.text_muted)).child(":"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(value.unwrap_or_else(|| "—".into())),
                    )
                    .child(
                        div()
                            .id(("watch-remove", i))
                            .invisible()
                            .group_hover("watch-row", |s| s.visible())
                            .cursor_pointer()
                            .child(svg().path("icons/close.svg").size(px(12.)).text_color(c(ui.text_muted)))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.model.update(cx, |m, cx| m.remove_watch(i, cx))),
                            ),
                    ),
            );
        }
        body = body.child(
            div()
                .key_context("DebugWatchInput")
                .on_action(cx.listener(Self::add_watch))
                .px_2()
                .py_1()
                .child(self.watch_input.clone()),
        );
        // Breakpoints.
        let breakpoints: Vec<(PathBuf, usize, Breakpoint)> = self
            .model
            .read(cx)
            .breakpoints
            .iter()
            .flat_map(|(p, lines)| lines.iter().map(move |(l, bp)| (p.clone(), *l, bp.clone())))
            .collect();
        body = body.child(section_title(t("debug.breakpoints"), &ui));
        // The adapter's exception filters ("Raised Exceptions", ...).
        for (filter, on) in self.model.read(cx).exception_filters() {
            let id = filter.id.clone();
            body = body.child(
                div()
                    .id(SharedString::from(format!("exception-filter-{}", filter.id)))
                    .debug_selector({
                        let id = filter.id.clone();
                        move || format!("exception-filter-{id}")
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(20.))
                    .text_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(ui.hover)))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(12.))
                            .rounded_sm()
                            .border_1()
                            .border_color(c(if on { ui.accent } else { ui.border }))
                            .when(on, |d| d.bg(c(ui.accent)))
                            .text_color(c(ui.background))
                            .text_xs()
                            .when(on, |d| d.child("✓")),
                    )
                    .child(filter.label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.update(cx, |m, cx| m.toggle_exception_filter(&id, cx))
                    })),
            );
        }
        if breakpoints.is_empty() {
            body = body.child(div().px_3().text_xs().text_color(c(ui.text_muted)).child(t("debug.no_breakpoints")));
        }
        for (i, (path, line, bp)) in breakpoints.into_iter().enumerate() {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (open_path, remove_path, edit_path) = (path.clone(), path.clone(), path.clone());
            let is_editing = self.editing.as_ref().is_some_and(|e| e.path == path && e.line == line);
            let summary = bp.summary();
            let mark = bp.mark();
            body = body.child(
                div()
                    .id(("bp", i))
                    .group("bp-row")
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .min_h(px(20.))
                    .text_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(ui.hover)))
                    .when(is_editing, |d| d.bg(c(ui.hover)))
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded(if mark == BreakpointMark::Log { px(2.) } else { px(4.) })
                            .bg(c(ui.error)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(format!("{name}:{line}"))
                            .when_some(summary, |d, s| {
                                d.child(div().text_xs().text_color(c(ui.text_muted)).truncate().child(s))
                            }),
                    )
                    .child(
                        div()
                            .id(("bp-edit", i))
                            .debug_selector(move || format!("bp-edit-{i}"))
                            .invisible()
                            .group_hover("bp-row", |s| s.visible())
                            .child(svg().path("icons/edit.svg").size(px(12.)).text_color(c(ui.text_muted)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.begin_breakpoint_edit(edit_path.clone(), line, window, cx)
                            })),
                    )
                    .child(
                        div()
                            .id(("bp-remove", i))
                            .invisible()
                            .group_hover("bp-row", |s| s.visible())
                            .child(svg().path("icons/close.svg").size(px(12.)).text_color(c(ui.text_muted)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let p = remove_path.clone();
                                this.model.update(cx, |m, cx| m.remove_breakpoint(p, line, cx))
                            })),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(DebugPanelEvent::Open(open_path.clone(), line)))),
            );
            if is_editing && let Some(editor) = self.breakpoint_editor(cx) {
                body = body.child(editor);
            }
        }
        // Debug console.
        let console = self.model.read(cx).console.clone();
        let start = console.len().saturating_sub(200);
        body = body.child(section_title(t("debug.console"), &ui)).child(
            div()
                .mx_2()
                .p_1()
                .rounded_md()
                .bg(c(ui.surface))
                .text_xs()
                .font_family(SharedString::from(cx.settings().editor.font_family.clone()))
                .children(console[start..].iter().map(|(category, text)| {
                    let color = match category.as_str() {
                        "stderr" => ui.error,
                        "input" | "info" => ui.text_muted,
                        "result" => ui.accent,
                        _ => ui.text,
                    };
                    div().text_color(c(color)).child(text.clone())
                })),
        );
        if state != State::Idle {
            body = body.child(
                div()
                    .key_context("DebugConsoleInput")
                    .on_action(cx.listener(Self::evaluate))
                    .px_2()
                    .py_1()
                    .child(self.console_input.clone()),
            );
        }
        div()
            .key_context("DebugPanel")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .px_3()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(ui.text_muted))
                    .child(t("debug.title")),
            )
            .child(div().id("debug-scroll").flex_1().min_h_0().overflow_y_scroll().pb_4().child(body))
    }
}

#[cfg(test)]
pub(crate) fn fake_launcher() -> Launcher {
    Arc::new(|_config, _root, on_event| {
        let ((client_read, client_write), (server_read, server_write)) =
            ember_dap::fake::pipes().map_err(|e| e.to_string())?;
        ember_dap::fake::serve(server_read, server_write);
        Ok(Client::connect(client_read, client_write, on_event))
    })
}
