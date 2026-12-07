//! Debug Adapter Protocol client. Debug adapters (debugpy, lldb-dap,
//! CodeLLDB, gdb, …) are programs already installed on the user's machine;
//! Ember Code speaks DAP to them over stdio with the same `Content-Length`
//! framing as LSP.

mod config;

pub use config::{Configuration, LaunchFile, adapter_command, default_configurations};

use ember_lsp::{read_message, write_message};
use futures::channel::oneshot;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DapError {
    /// The adapter answered `success: false`.
    Failed(String),
    Disconnected(String),
}

impl std::fmt::Display for DapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DapError::Failed(m) => write!(f, "{m}"),
            DapError::Disconnected(m) => write!(f, "the debug adapter stopped: {m}"),
        }
    }
}

impl std::error::Error for DapError {}

/// Events from the adapter (and the end of the connection).
#[derive(Debug, Clone)]
pub enum AdapterEvent {
    Event {
        event: String,
        body: Value,
    },
    /// The adapter asks the IDE to start the program in a terminal; answer
    /// with [`Client::respond`].
    RunInTerminal {
        request_seq: i64,
        arguments: Value,
    },
    Exited,
}

/// What a `runInTerminal` request asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInTerminal {
    pub title: String,
    pub cwd: Option<String>,
    pub args: Vec<String>,
    /// Variables to set; `None` asks for one to be removed (not supported:
    /// the terminal can only add variables).
    pub env: Vec<(String, Option<String>)>,
}

impl RunInTerminal {
    pub fn parse(arguments: &Value) -> Result<RunInTerminal, String> {
        let args: Vec<String> = arguments
            .get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        if args.is_empty() {
            return Err("runInTerminal without a program".into());
        }
        let env = arguments
            .get("env")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().map(str::to_string))).collect())
            .unwrap_or_default();
        Ok(RunInTerminal {
            title: arguments.get("title").and_then(Value::as_str).unwrap_or("Debug").to_string(),
            cwd: arguments.get("cwd").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_string),
            args,
            env,
        })
    }
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, DapError>>>>>;
type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

/// A connection to one debug adapter.
pub struct Client {
    writer: Writer,
    seq: AtomicI64,
    pending: Pending,
    child: Option<Mutex<Child>>,
}

impl Client {
    /// Starts `command` (program and arguments) in `cwd` and connects over stdio.
    pub fn spawn(
        command: &[String],
        cwd: &Path,
        on_event: impl Fn(AdapterEvent) + Send + Sync + 'static,
    ) -> std::io::Result<Client> {
        let (program, args) = command.split_first().ok_or_else(|| std::io::Error::other("empty adapter command"))?;
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let mut client = Self::connect(stdout, stdin, on_event);
        client.child = Some(Mutex::new(child));
        Ok(client)
    }

    /// Talks DAP over any reader/writer pair (tests use in-process pipes).
    pub fn connect(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        on_event: impl Fn(AdapterEvent) + Send + Sync + 'static,
    ) -> Client {
        let writer: Writer = Arc::new(Mutex::new(Box::new(writer)));
        let pending: Pending = Arc::default();
        {
            let (writer, pending) = (writer.clone(), pending.clone());
            std::thread::Builder::new()
                .name("dap-reader".into())
                .spawn(move || {
                    let mut reader = BufReader::new(reader);
                    while let Ok(Some(msg)) = read_message(&mut reader) {
                        match msg.get("type").and_then(Value::as_str) {
                            Some("response") => {
                                let Some(seq) = msg.get("request_seq").and_then(Value::as_i64) else { continue };
                                let tx = pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&seq);
                                if let Some(tx) = tx {
                                    let ok = msg.get("success").and_then(Value::as_bool).unwrap_or(false);
                                    let result = if ok {
                                        Ok(msg.get("body").cloned().unwrap_or(Value::Null))
                                    } else {
                                        let text = msg
                                            .pointer("/body/error/format")
                                            .or_else(|| msg.get("message"))
                                            .and_then(Value::as_str)
                                            .unwrap_or("request failed");
                                        Err(DapError::Failed(text.to_string()))
                                    };
                                    let _ = tx.send(result);
                                }
                            }
                            Some("event") => on_event(AdapterEvent::Event {
                                event: msg.get("event").and_then(Value::as_str).unwrap_or_default().to_string(),
                                body: msg.get("body").cloned().unwrap_or(Value::Null),
                            }),
                            Some("request") if msg.get("command").and_then(Value::as_str) == Some("runInTerminal") => {
                                on_event(AdapterEvent::RunInTerminal {
                                    request_seq: msg.get("seq").and_then(Value::as_i64).unwrap_or(0),
                                    arguments: msg.get("arguments").cloned().unwrap_or(Value::Null),
                                })
                            }
                            // Other reverse requests (startDebugging…) aren't supported.
                            Some("request") => {
                                let reply = json!({
                                    "type": "response", "seq": 0,
                                    "request_seq": msg.get("seq").cloned().unwrap_or(Value::Null),
                                    "command": msg.get("command").cloned().unwrap_or(Value::Null),
                                    "success": false, "message": "not supported by Ember Code"
                                });
                                let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
                                let _ = write_message(&mut *w, &reply);
                            }
                            _ => {}
                        }
                    }
                    for (_, tx) in pending.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                        let _ = tx.send(Err(DapError::Disconnected("connection closed".into())));
                    }
                    on_event(AdapterEvent::Exited);
                })
                .expect("spawn dap reader");
        }
        Client { writer, seq: AtomicI64::new(1), pending, child: None }
    }

    /// Sends a request; the future resolves with the response body.
    pub fn request(
        &self,
        command: &str,
        arguments: Value,
    ) -> impl std::future::Future<Output = Result<Value, DapError>> + use<> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(seq, tx);
        let msg = json!({"seq": seq, "type": "request", "command": command, "arguments": arguments});
        let sent = {
            let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            write_message(&mut *w, &msg)
        };
        if sent.is_err() {
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&seq);
        }
        async move {
            sent.map_err(|e| DapError::Disconnected(e.to_string()))?;
            rx.await.map_err(|_| DapError::Disconnected("connection closed".into()))?
        }
    }

    /// Answers a reverse request from the adapter.
    pub fn respond(&self, request_seq: i64, command: &str, result: Result<Value, String>) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let msg = match result {
            Ok(body) => json!({
                "seq": seq, "type": "response", "request_seq": request_seq,
                "command": command, "success": true, "body": body
            }),
            Err(message) => json!({
                "seq": seq, "type": "response", "request_seq": request_seq,
                "command": command, "success": false, "message": message
            }),
        };
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let _ = write_message(&mut *w, &msg);
    }

    /// The `initialize` arguments Ember Code sends.
    pub fn initialize_arguments(adapter_id: &str) -> Value {
        json!({
            "clientID": "ember-code",
            "clientName": "Ember Code",
            "adapterID": adapter_id,
            "locale": "en",
            "linesStartAt1": true,
            "columnsStartAt1": true,
            "pathFormat": "path",
            "supportsVariableType": true,
            "supportsRunInTerminalRequest": true,
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(child) = &self.child {
            let mut c = child.lock().unwrap_or_else(|e| e.into_inner());
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// A fake adapter for tests (here and in the UI crate): a tiny "program"
/// with two lines, a breakpoint stop and one local variable.
pub mod fake {
    use super::*;
    use std::io::{PipeReader, PipeWriter};

    pub fn pipes() -> std::io::Result<((PipeReader, PipeWriter), (PipeReader, PipeWriter))> {
        let (client_read, server_write) = std::io::pipe()?;
        let (server_read, client_write) = std::io::pipe()?;
        Ok(((client_read, client_write), (server_read, server_write)))
    }

    /// Serves DAP on the given pipe ends until the client disconnects. It
    /// stops at the first breakpoint line it was given (or line 1), or on
    /// an exception when the "raised" exception filter is on. It has two
    /// threads, "main" and "worker", with different stacks.
    pub fn serve(server_read: PipeReader, mut out: PipeWriter) {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server_read);
            let mut seq = 1000;
            let mut next = |out: &mut PipeWriter, mut v: Value| {
                seq += 1;
                v["seq"] = json!(seq);
                let _ = write_message(out, &v);
            };
            let mut breakpoint = (String::new(), 1);
            let mut stopped_at = 1;
            let mut raised = false;
            while let Ok(Some(msg)) = read_message(&mut reader) {
                let cmd = msg["command"].as_str().unwrap_or("").to_string();
                let reply = |body: Value| json!({"type": "response", "request_seq": msg["seq"], "success": true, "command": cmd, "body": body});
                match cmd.as_str() {
                    "initialize" => {
                        next(
                            &mut out,
                            reply(json!({
                                "supportsConfigurationDoneRequest": true,
                                "supportsEvaluateForHovers": true,
                                "supportsExceptionInfoRequest": true,
                                "exceptionBreakpointFilters": [
                                    {"filter": "raised", "label": "Raised Exceptions", "default": false},
                                    {"filter": "uncaught", "label": "Uncaught Exceptions", "default": true}
                                ]
                            })),
                        );
                        next(&mut out, json!({"type": "event", "event": "initialized"}));
                    }
                    "setBreakpoints" => {
                        let path = msg["arguments"]["source"]["path"].as_str().unwrap_or("").to_string();
                        let lines: Vec<i64> = msg["arguments"]["breakpoints"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|b| b["line"].as_i64()).collect())
                            .unwrap_or_default();
                        if let Some(first) = lines.first() {
                            breakpoint = (path, *first);
                        }
                        let verified: Vec<Value> = lines.iter().map(|l| json!({"verified": true, "line": l})).collect();
                        next(&mut out, reply(json!({"breakpoints": verified})));
                        // Echo conditions and log messages so tests can see what arrived.
                        for b in msg["arguments"]["breakpoints"].as_array().into_iter().flatten() {
                            let mut text = String::new();
                            for (key, label) in [("condition", "if"), ("hitCondition", "hits"), ("logMessage", "log")] {
                                if let Some(v) = b[key].as_str() {
                                    text.push_str(&format!(" {label} {v}"));
                                }
                            }
                            if !text.is_empty() {
                                let output = format!("bp {}{text}\n", b["line"]);
                                next(
                                    &mut out,
                                    json!({"type": "event", "event": "output", "body": {"category": "console", "output": output}}),
                                );
                            }
                        }
                    }
                    "setExceptionBreakpoints" => {
                        let filters: Vec<&str> = msg["arguments"]["filters"]
                            .as_array()
                            .map(|a| a.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        raised = filters.contains(&"raised");
                        let output = format!("exceptions [{}]\n", filters.join(","));
                        next(&mut out, reply(Value::Null));
                        next(
                            &mut out,
                            json!({"type": "event", "event": "output", "body": {"category": "console", "output": output}}),
                        );
                    }
                    "exceptionInfo" => next(
                        &mut out,
                        reply(json!({"exceptionId": "ValueError", "description": "bad value", "breakMode": "always"})),
                    ),
                    "configurationDone" => {
                        next(&mut out, reply(Value::Null));
                        stopped_at = breakpoint.1;
                        next(
                            &mut out,
                            json!({"type": "event", "event": "output", "body": {"category": "stdout", "output": "program started\n"}}),
                        );
                        let stop = if raised {
                            json!({"reason": "exception", "description": "Paused on exception", "threadId": 1})
                        } else {
                            json!({"reason": "breakpoint", "threadId": 1})
                        };
                        next(&mut out, json!({"type": "event", "event": "stopped", "body": stop}));
                    }
                    "launch" => {
                        next(&mut out, reply(Value::Null));
                        let a = &msg["arguments"];
                        if a["console"] == "integratedTerminal" {
                            next(
                                &mut out,
                                json!({"type": "request", "command": "runInTerminal", "arguments": {
                                    "kind": "integrated", "title": "Fake program", "cwd": a["cwd"],
                                    "args": a["terminalArgs"], "env": {"EMBER_FAKE": "from-the-adapter", "UNSET_ME": null}
                                }}),
                            );
                        }
                    }
                    // The answer to runInTerminal.
                    "runInTerminal" if msg["type"] == "response" => {
                        let output = if msg["success"] == true {
                            "runInTerminal ok\n".to_string()
                        } else {
                            format!("runInTerminal failed: {}\n", msg["message"].as_str().unwrap_or(""))
                        };
                        next(
                            &mut out,
                            json!({"type": "event", "event": "output", "body": {"category": "console", "output": output}}),
                        );
                    }
                    "threads" => next(
                        &mut out,
                        reply(json!({"threads": [{"id": 1, "name": "main"}, {"id": 2, "name": "worker"}]})),
                    ),
                    "stackTrace" if msg["arguments"]["threadId"] == 2 => next(
                        &mut out,
                        reply(json!({"stackFrames": [
                        {"id": 9, "name": "worker_loop", "line": 2, "column": 1, "source": {"name": "prog", "path": breakpoint.0}}
                    ], "totalFrames": 1})),
                    ),
                    "stackTrace" => next(
                        &mut out,
                        reply(json!({"stackFrames": [
                        {"id": 7, "name": "main", "line": stopped_at, "column": 1, "source": {"name": "prog", "path": breakpoint.0}},
                        {"id": 8, "name": "start", "line": 1, "column": 1, "source": {"name": "prog", "path": breakpoint.0}}
                    ], "totalFrames": 2})),
                    ),
                    "scopes" => next(
                        &mut out,
                        reply(json!({"scopes": [{"name": "Locals", "variablesReference": 11, "expensive": false}]})),
                    ),
                    "variables" => {
                        let r = msg["arguments"]["variablesReference"].as_i64();
                        let vars = if r == Some(11) {
                            json!([{"name": "answer", "value": "42", "type": "int", "variablesReference": 0},
                                   {"name": "items", "value": "[2 items]", "variablesReference": 12}])
                        } else {
                            json!([{"name": "[0]", "value": "\"a\"", "variablesReference": 0}, {"name": "[1]", "value": "\"b\"", "variablesReference": 0}])
                        };
                        next(&mut out, reply(json!({"variables": vars})));
                    }
                    "evaluate" => {
                        let e = msg["arguments"]["expression"].as_str().unwrap_or("");
                        next(
                            &mut out,
                            reply(
                                json!({"result": if e == "answer * 2" { "84" } else { "?" }, "variablesReference": 0}),
                            ),
                        );
                    }
                    "next" | "stepIn" | "stepOut" => {
                        next(&mut out, reply(Value::Null));
                        stopped_at += 1;
                        next(
                            &mut out,
                            json!({"type": "event", "event": "stopped", "body": {"reason": "step", "threadId": 1}}),
                        );
                    }
                    "continue" => {
                        next(&mut out, reply(json!({"allThreadsContinued": true})));
                        next(&mut out, json!({"type": "event", "event": "exited", "body": {"exitCode": 0}}));
                        next(&mut out, json!({"type": "event", "event": "terminated"}));
                    }
                    "disconnect" => {
                        next(&mut out, reply(Value::Null));
                        break;
                    }
                    _ => next(
                        &mut out,
                        json!({"type": "response", "request_seq": msg["seq"], "success": false, "command": cmd, "message": "unknown"}),
                    ),
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_against_the_fake_adapter() {
        let ((client_read, client_write), (server_read, server_write)) = fake::pipes().unwrap();
        fake::serve(server_read, server_write);
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = events.clone();
        let client = Client::connect(client_read, client_write, move |e| {
            if let AdapterEvent::Event { event, .. } = e {
                seen.lock().unwrap().push(event);
            }
        });
        let block = futures::executor::block_on;
        let caps = block(client.request("initialize", Client::initialize_arguments("fake"))).unwrap();
        assert_eq!(caps["supportsConfigurationDoneRequest"], true);
        let bps = block(
            client.request("setBreakpoints", json!({"source": {"path": "/p/main.py"}, "breakpoints": [{"line": 3}]})),
        )
        .unwrap();
        assert_eq!(bps["breakpoints"][0]["verified"], true);
        block(client.request("configurationDone", Value::Null)).unwrap();
        let frames = block(client.request("stackTrace", json!({"threadId": 1}))).unwrap();
        assert_eq!(frames["stackFrames"][0]["line"], 3, "stopped at the breakpoint");
        let vars = block(client.request("variables", json!({"variablesReference": 11}))).unwrap();
        assert_eq!(vars["variables"][0]["value"], "42");
        let err = block(client.request("nonsense", Value::Null)).unwrap_err();
        assert_eq!(err, DapError::Failed("unknown".into()));
        block(client.request("disconnect", json!({"terminateDebuggee": true}))).unwrap();
        // Events arrive on the reader thread.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !events.lock().unwrap().contains(&"stopped".to_string()) {
            assert!(std::time::Instant::now() < deadline, "no stopped event");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let got = events.lock().unwrap().clone();
        assert!(got.starts_with(&["initialized".to_string()]), "{got:?}");
    }
}

/// A real session with debugpy, in the order the IDE uses. Run with
/// `EMBER_TEST_PYTHON=<python with debugpy> cargo test -p ember-dap -- --ignored`.
#[cfg(test)]
mod real_adapter {
    use super::*;

    #[test]
    #[ignore]
    fn debugpy_stops_at_a_breakpoint_and_shows_locals() {
        let python = std::env::var("EMBER_TEST_PYTHON").expect("set EMBER_TEST_PYTHON");
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("prog.py");
        std::fs::write(&script, "a = 1\nanswer = 40 + 2\nprint(answer)\n").unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<(String, Value)>();
        let client = Client::spawn(&[python, "-m".into(), "debugpy.adapter".into()], dir.path(), move |e| {
            if let AdapterEvent::Event { event, body } = e {
                let _ = tx.send((event, body));
            }
        })
        .unwrap();
        let wait = |name: &str| loop {
            let (event, body) = rx.recv_timeout(std::time::Duration::from_secs(30)).expect(name);
            if event == name {
                return body;
            }
        };
        let block = futures::executor::block_on;
        block(client.request("initialize", Client::initialize_arguments("debugpy"))).unwrap();
        let config: Configuration =
            toml::from_str(&format!("name = \"t\"\ntype = \"debugpy\"\nprogram = '{}'\n", script.display())).unwrap();
        let launch = client.request("launch", config.arguments(dir.path(), None));
        wait("initialized");
        let bps =
            block(client.request("setBreakpoints", json!({"source": {"path": script}, "breakpoints": [{"line": 3}]})))
                .unwrap();
        assert_eq!(bps["breakpoints"][0]["verified"], true, "{bps}");
        block(client.request("configurationDone", Value::Null)).unwrap();
        block(launch).unwrap();
        let stopped = wait("stopped");
        let thread = stopped["threadId"].as_i64().unwrap();
        let stack = block(client.request("stackTrace", json!({"threadId": thread}))).unwrap();
        assert_eq!(stack["stackFrames"][0]["line"], 3, "{stack}");
        let frame = stack["stackFrames"][0]["id"].as_i64().unwrap();
        let scopes = block(client.request("scopes", json!({"frameId": frame}))).unwrap();
        let locals = scopes["scopes"][0]["variablesReference"].as_i64().unwrap();
        let vars = block(client.request("variables", json!({"variablesReference": locals}))).unwrap();
        let answer = vars["variables"].as_array().unwrap().iter().find(|v| v["name"] == "answer").cloned().unwrap();
        assert_eq!(answer["value"], "42");
        let eval =
            block(client.request("evaluate", json!({"expression": "answer * 2", "frameId": frame, "context": "repl"})))
                .unwrap();
        assert_eq!(eval["result"], "84");
        block(client.request("continue", json!({"threadId": thread}))).unwrap();
        wait("terminated");
    }

    #[test]
    #[ignore]
    fn debugpy_honours_conditions_and_logpoints() {
        let python = std::env::var("EMBER_TEST_PYTHON").expect("set EMBER_TEST_PYTHON");
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("loop.py");
        std::fs::write(&script, "total = 0\nfor i in range(5):\n    total += i\n    print(total)\n").unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<(String, Value)>();
        let client = Client::spawn(&[python, "-m".into(), "debugpy.adapter".into()], dir.path(), move |e| {
            if let AdapterEvent::Event { event, body } = e {
                let _ = tx.send((event, body));
            }
        })
        .unwrap();
        let mut logged = Vec::new();
        let mut wait = |name: &str| loop {
            let (event, body) = rx.recv_timeout(std::time::Duration::from_secs(30)).expect(name);
            if event == "output" && body["category"] != "telemetry" {
                logged.push(body["output"].as_str().unwrap_or("").trim().to_string());
            }
            if event == name {
                return body;
            }
        };
        let block = futures::executor::block_on;
        block(client.request("initialize", Client::initialize_arguments("debugpy"))).unwrap();
        let config: Configuration =
            toml::from_str(&format!("name = \"t\"\ntype = \"debugpy\"\nprogram = '{}'\n", script.display())).unwrap();
        let launch = client.request("launch", config.arguments(dir.path(), None));
        wait("initialized");
        // Line 3 logs instead of stopping; line 4 stops only when i == 3.
        let bps = json!([{"line": 3, "logMessage": "i is {i}"}, {"line": 4, "condition": "i == 3"}]);
        let set =
            block(client.request("setBreakpoints", json!({"source": {"path": script}, "breakpoints": bps}))).unwrap();
        assert_eq!(set["breakpoints"][1]["verified"], true, "{set}");
        block(client.request("configurationDone", Value::Null)).unwrap();
        block(launch).unwrap();
        let stopped = wait("stopped");
        let thread = stopped["threadId"].as_i64().unwrap();
        let stack = block(client.request("stackTrace", json!({"threadId": thread}))).unwrap();
        assert_eq!(stack["stackFrames"][0]["line"], 4, "{stack}");
        let frame = stack["stackFrames"][0]["id"].as_i64().unwrap();
        let eval =
            block(client.request("evaluate", json!({"expression": "i", "frameId": frame, "context": "repl"}))).unwrap();
        assert_eq!(eval["result"], "3", "stopped only when the condition held");
        block(client.request("continue", json!({"threadId": thread}))).unwrap();
        wait("terminated");
        for i in 0..5 {
            assert!(logged.iter().any(|l| *l == format!("i is {i}")), "logpoint for {i}: {logged:?}");
        }
    }

    #[test]
    #[ignore]
    fn debugpy_stops_on_a_raised_exception_and_describes_it() {
        let python = std::env::var("EMBER_TEST_PYTHON").expect("set EMBER_TEST_PYTHON");
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("boom.py");
        std::fs::write(&script, "try:\n    raise ValueError('bad value')\nexcept ValueError:\n    pass\n").unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<(String, Value)>();
        let client = Client::spawn(&[python, "-m".into(), "debugpy.adapter".into()], dir.path(), move |e| {
            if let AdapterEvent::Event { event, body } = e {
                let _ = tx.send((event, body));
            }
        })
        .unwrap();
        let wait = |name: &str| loop {
            let (event, body) = rx.recv_timeout(std::time::Duration::from_secs(30)).expect(name);
            if event == name {
                return body;
            }
        };
        let block = futures::executor::block_on;
        let caps = block(client.request("initialize", Client::initialize_arguments("debugpy"))).unwrap();
        let filters: Vec<&str> = caps["exceptionBreakpointFilters"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["filter"].as_str())
            .collect();
        assert!(filters.contains(&"raised") && filters.contains(&"uncaught"), "{caps}");
        assert_eq!(caps["supportsExceptionInfoRequest"], true);
        let config: Configuration =
            toml::from_str(&format!("name = \"t\"\ntype = \"debugpy\"\nprogram = '{}'\n", script.display())).unwrap();
        let launch = client.request("launch", config.arguments(dir.path(), None));
        wait("initialized");
        block(client.request("setExceptionBreakpoints", json!({"filters": ["raised"]}))).unwrap();
        block(client.request("configurationDone", Value::Null)).unwrap();
        block(launch).unwrap();
        // A caught exception stops only because "raised" is on.
        let stopped = wait("stopped");
        assert_eq!(stopped["reason"], "exception", "{stopped}");
        let thread = stopped["threadId"].as_i64().unwrap();
        let threads = block(client.request("threads", Value::Null)).unwrap();
        assert!(threads["threads"].as_array().unwrap().iter().any(|t| t["id"] == thread), "{threads}");
        let info = block(client.request("exceptionInfo", json!({"threadId": thread}))).unwrap();
        assert!(info["exceptionId"].as_str().unwrap().contains("ValueError"), "{info}");
        assert_eq!(info["description"], "bad value", "{info}");
        block(client.request("continue", json!({"threadId": thread}))).unwrap();
        wait("terminated");
    }

    /// `console = "terminal"`: debugpy asks for a terminal with
    /// runInTerminal; starting what it asks for (as the IDE does in a
    /// terminal tab) gives a working session.
    #[test]
    #[ignore]
    fn debugpy_runs_the_program_in_a_terminal() {
        let python = std::env::var("EMBER_TEST_PYTHON").expect("set EMBER_TEST_PYTHON");
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("prog.py");
        std::fs::write(&script, "import os\nanswer = os.environ.get('EMBER_FROM_TEST', '?')\nprint(answer)\n").unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<AdapterEvent>();
        let client = Client::spawn(&[python, "-m".into(), "debugpy.adapter".into()], dir.path(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        let block = futures::executor::block_on;
        block(client.request("initialize", Client::initialize_arguments("debugpy"))).unwrap();
        let config: Configuration = toml::from_str(&format!(
            "name = \"t\"\ntype = \"debugpy\"\nconsole = \"terminal\"\nprogram = '{}'\nenv = {{ EMBER_FROM_TEST = \"yes\" }}\n",
            script.display()
        ))
        .unwrap();
        let args = config.arguments(dir.path(), None);
        assert_eq!(args["console"], "integratedTerminal");
        let launch = client.request("launch", args);
        let mut program = None;
        let mut stopped = None;
        let mut configured = false;
        while stopped.is_none() {
            match rx.recv_timeout(std::time::Duration::from_secs(30)).expect("events") {
                AdapterEvent::Event { event, .. } if event == "initialized" && !configured => {
                    configured = true;
                    let bps = json!({"source": {"path": script}, "breakpoints": [{"line": 3}]});
                    block(client.request("setBreakpoints", bps)).unwrap();
                    block(client.request("configurationDone", Value::Null)).unwrap();
                }
                AdapterEvent::RunInTerminal { request_seq, arguments } => {
                    let req = RunInTerminal::parse(&arguments).unwrap();
                    let mut cmd = Command::new(&req.args[0]);
                    cmd.args(&req.args[1..]).stdout(Stdio::null()).stderr(Stdio::null());
                    if let Some(cwd) = &req.cwd {
                        cmd.current_dir(cwd);
                    }
                    for (k, v) in &req.env {
                        match v {
                            Some(v) => cmd.env(k, v),
                            None => cmd.env_remove(k),
                        };
                    }
                    program = Some(cmd.spawn().unwrap());
                    client.respond(request_seq, "runInTerminal", Ok(json!({})));
                }
                AdapterEvent::Event { event, body } if event == "stopped" => stopped = Some(body),
                AdapterEvent::Exited => panic!("the adapter ended"),
                _ => {}
            }
        }
        block(launch).unwrap();
        assert!(program.is_some(), "debugpy asked for a terminal");
        let thread = stopped.unwrap()["threadId"].as_i64().unwrap();
        let stack = block(client.request("stackTrace", json!({"threadId": thread}))).unwrap();
        assert_eq!(stack["stackFrames"][0]["line"], 3, "{stack}");
        let frame = stack["stackFrames"][0]["id"].as_i64().unwrap();
        let eval =
            block(client.request("evaluate", json!({"expression": "answer", "frameId": frame, "context": "repl"})))
                .unwrap();
        assert_eq!(eval["result"], "'yes'", "the program got the configuration's environment");
        block(client.request("continue", json!({"threadId": thread}))).unwrap();
        let _ = program.unwrap().wait();
    }
}
