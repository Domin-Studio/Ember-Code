//! Talking to Claude Code (the `claude` program) over its stream-json
//! protocol, as the Claude panel does: one process per conversation, user
//! messages written to stdin as JSON lines, events read from stdout. Tool
//! permission requests come as `control_request`s that the panel answers.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// How much Claude may do without asking (Claude Code's permission modes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Ask before edits and commands.
    Ask,
    /// Edit files without asking; still ask before other actions.
    AcceptEdits,
    /// Plan only, change nothing.
    Plan,
}

impl Mode {
    pub fn flag(self) -> &'static str {
        match self {
            Mode::Ask => "manual",
            Mode::AcceptEdits => "acceptEdits",
            Mode::Plan => "plan",
        }
    }
}

/// The arguments for a conversation in `mode`, continuing `resume` if given.
pub fn args(mode: Mode, resume: Option<&str>, model: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-prompts",
        "host",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        mode.flag(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(id) = resume {
        a.extend(["--resume".into(), id.into()]);
    }
    if let Some(m) = model.filter(|m| !m.is_empty()) {
        a.extend(["--model".into(), m.into()]);
    }
    a
}

/// Where Claude Code is installed: `claude` on PATH, the native installer's
/// folder, or the copy the VS Code extension brings (newest first).
pub fn find_executable() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "claude.exe" } else { "claude" };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in [exe, "claude.cmd"] {
                let p = dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)?;
    let local = home.join(".local").join("bin").join(exe);
    if local.is_file() {
        return Some(local);
    }
    bundled_in(&home.join(".vscode").join("extensions"), exe)
}

/// The newest `anthropic.claude-code-*` extension's bundled program in `extensions`.
fn bundled_in(extensions: &Path, exe: &str) -> Option<PathBuf> {
    let mut found: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(extensions)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let rest = name.strip_prefix("anthropic.claude-code-")?;
            let version: Vec<u32> = rest.split(['-', '.']).map_while(|p| p.parse().ok()).collect();
            let bin = e.path().join("resources").join("native-binary").join(exe);
            bin.is_file().then_some((version, bin))
        })
        .collect();
    found.sort();
    found.pop().map(|(_, p)| p)
}

/// Who Claude Code is signed in as (from `claude auth status --json`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub logged_in: bool,
    pub email: String,
    /// "pro", "max", "team"… or the login method when there is no plan.
    pub plan: String,
}

pub fn parse_account(json: &str) -> Option<Account> {
    let v: Value = serde_json::from_str(json).ok()?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let plan = Some(s("subscriptionType")).filter(|p| !p.is_empty()).unwrap_or_else(|| s("authMethod"));
    Some(Account { logged_in: v.get("loggedIn").and_then(Value::as_bool).unwrap_or(false), email: s("email"), plan })
}

/// Asks Claude Code who is signed in. Ember only reads this; the sign-in
/// itself stays with Claude Code.
pub fn account_status(exe: &Path) -> Option<Account> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["auth", "status", "--json"]).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    parse_account(&String::from_utf8_lossy(&out.stdout))
}

/// One thing that happened in the conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The session started (or was resumed).
    Init { session_id: String, model: String },
    /// Text from Claude.
    Text(String),
    /// Claude wants to use a tool.
    ToolUse { id: String, name: String, input: Value },
    /// What a tool returned.
    ToolResult { id: String, content: String, is_error: bool },
    /// Claude asks permission to use a tool; answer with [`allow`] or [`deny`].
    Permission { request_id: String, tool: String, description: String, input: Value, suggestions: Value },
    /// The turn ended.
    Done { text: String, is_error: bool, cost_usd: Option<f64>, duration_ms: Option<u64> },
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str).map(str::to_string))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The events in one line of Claude Code's output (none for lines the panel ignores).
pub fn parse_line(line: &str) -> Vec<Event> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else { return Vec::new() };
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    match msg.get("type").and_then(Value::as_str) {
        Some("system") if msg.get("subtype").and_then(Value::as_str) == Some("init") => {
            vec![Event::Init { session_id: str_of(&msg, "session_id"), model: str_of(&msg, "model") }]
        }
        Some("assistant") => msg["message"]["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|b| match b.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            Some(Event::Text(str_of(b, "text"))).filter(|e| *e != Event::Text(String::new()))
                        }
                        Some("tool_use") => Some(Event::ToolUse {
                            id: str_of(b, "id"),
                            name: str_of(b, "name"),
                            input: b.get("input").cloned().unwrap_or(Value::Null),
                        }),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Some("user") => msg["message"]["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
                    .map(|b| Event::ToolResult {
                        id: str_of(b, "tool_use_id"),
                        content: text_of(b.get("content").unwrap_or(&Value::Null)),
                        is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Some("control_request") if msg["request"]["subtype"] == "can_use_tool" => {
            let r = &msg["request"];
            vec![Event::Permission {
                request_id: str_of(&msg, "request_id"),
                tool: str_of(r, "tool_name"),
                description: str_of(r, "description"),
                input: r.get("input").cloned().unwrap_or(Value::Null),
                suggestions: r.get("permission_suggestions").cloned().unwrap_or(Value::Null),
            }]
        }
        Some("result") => vec![Event::Done {
            text: str_of(&msg, "result"),
            is_error: msg.get("is_error").and_then(Value::as_bool).unwrap_or(false),
            cost_usd: msg.get("total_cost_usd").and_then(Value::as_f64),
            duration_ms: msg.get("duration_ms").and_then(Value::as_u64),
        }],
        _ => Vec::new(),
    }
}

/// A user message line.
pub fn user_message(text: &str) -> String {
    json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]}}).to_string()
}

/// Allows a tool use (unchanged input); `remember` adds the suggested rules
/// Claude offered (such as accepting edits for the rest of the session).
pub fn allow(request_id: &str, input: &Value, remember: Option<&Value>) -> String {
    let mut response = json!({"behavior": "allow", "updatedInput": input});
    if let Some(rules) = remember.filter(|r| r.is_array()) {
        response["updatedPermissions"] = rules.clone();
    }
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}})
        .to_string()
}

pub fn deny(request_id: &str, message: &str) -> String {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id,
        "response": {"behavior": "deny", "message": message}}})
    .to_string()
}

/// Stops what Claude is doing (the conversation stays).
pub fn interrupt(request_id: &str) -> String {
    json!({"type": "control_request", "request_id": request_id, "request": {"subtype": "interrupt"}}).to_string()
}

/// A short line describing a tool use, e.g. `Edit src/main.rs` or `Bash: npm test`.
pub fn tool_summary(name: &str, input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or_default();
    let short = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string();
    match name {
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => format!("{name} {}", short(s("file_path"))),
        "Bash" => format!("Bash: {}", s("command").lines().next().unwrap_or_default()),
        "Grep" => format!("Grep \"{}\"", s("pattern")),
        "Glob" => format!("Glob {}", s("pattern")),
        "WebFetch" => format!("WebFetch {}", s("url")),
        "WebSearch" => format!("WebSearch \"{}\"", s("query")),
        "Task" | "Agent" => format!("Agent: {}", s("description")),
        "TodoWrite" => "Update the to-do list".into(),
        other => other.to_string(),
    }
}

/// Lines to preview a change before it is allowed: `-` removed, `+` added,
/// for Edit, MultiEdit and Write; the command for Bash. None for other tools.
pub fn change_preview(name: &str, input: &Value, max_lines: usize) -> Option<Vec<(char, String)>> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let mut lines: Vec<(char, String)> = Vec::new();
    let edit = |old: &str, new: &str, lines: &mut Vec<(char, String)>| {
        lines.extend(old.lines().map(|l| ('-', l.to_string())));
        lines.extend(new.lines().map(|l| ('+', l.to_string())));
    };
    match name {
        "Edit" => edit(&s(input, "old_string"), &s(input, "new_string"), &mut lines),
        "MultiEdit" => {
            for e in input.get("edits").and_then(Value::as_array).into_iter().flatten() {
                if !lines.is_empty() {
                    lines.push((' ', "⋯".into()));
                }
                edit(&s(e, "old_string"), &s(e, "new_string"), &mut lines);
            }
        }
        "Write" => lines.extend(s(input, "content").lines().map(|l| ('+', l.to_string()))),
        "Bash" => lines.extend(s(input, "command").lines().map(|l| ('$', l.to_string()))),
        _ => return None,
    }
    if lines.len() > max_lines {
        let more = lines.len() - max_lines;
        lines.truncate(max_lines);
        lines.push((' ', format!("… {more} more lines")));
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lines as the real Claude Code 2.1.337 prints them (trimmed).
    const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"D:\\p","session_id":"5f1c","model":"claude-opus-5-5","tools":["Write"]}"#;
    const TOOL: &str = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"Write","input":{"file_path":"D:\\p\\note.txt","content":"written by ember"}}]},"session_id":"5f1c"}"#;
    const ASK: &str = r#"{"type":"control_request","request_id":"83670f2c","request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","input":{"file_path":"D:\\p\\note.txt","content":"written by ember"},"description":"note.txt","permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}],"tool_use_id":"toolu_1"}}"#;
    const RESULT_BLOCK: &str = r#"{"type":"user","message":{"content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"File created successfully","is_error":false}]}}"#;
    const DONE: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","total_cost_usd":0.0123,"duration_ms":4210,"session_id":"5f1c"}"#;

    #[test]
    fn parses_the_real_event_lines() {
        assert_eq!(parse_line(INIT), [Event::Init { session_id: "5f1c".into(), model: "claude-opus-5-5".into() }]);
        let tool = parse_line(TOOL);
        let [Event::ToolUse { id, name, input }] = tool.as_slice() else { panic!("{tool:?}") };
        assert_eq!(
            (id.as_str(), name.as_str(), input["content"].as_str()),
            ("toolu_1", "Write", Some("written by ember"))
        );
        let ask = parse_line(ASK);
        let [Event::Permission { request_id, tool, description, suggestions, .. }] = ask.as_slice() else {
            panic!("{ask:?}")
        };
        assert_eq!((request_id.as_str(), tool.as_str(), description.as_str()), ("83670f2c", "Write", "note.txt"));
        assert_eq!(suggestions[0]["mode"], "acceptEdits");
        assert_eq!(
            parse_line(RESULT_BLOCK),
            [Event::ToolResult { id: "toolu_1".into(), content: "File created successfully".into(), is_error: false }]
        );
        assert_eq!(
            parse_line(DONE),
            [Event::Done { text: "done".into(), is_error: false, cost_usd: Some(0.0123), duration_ms: Some(4210) }]
        );
        assert!(parse_line(r#"{"type":"rate_limit_event"}"#).is_empty());
        assert!(parse_line("not json").is_empty());
        let mixed = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""},{"type":"text","text":"Hi"}]}}"#;
        assert_eq!(parse_line(mixed), [Event::Text("Hi".into())]);
    }

    #[test]
    fn replies_have_the_shape_claude_code_accepts() {
        let input = json!({"file_path": "a.txt", "content": "x"});
        // The same shape the real CLI accepted when probing.
        let a: Value = serde_json::from_str(&allow("83670f2c", &input, None)).unwrap();
        assert_eq!(a["type"], "control_response");
        assert_eq!(a["response"]["request_id"], "83670f2c");
        assert_eq!(a["response"]["response"], json!({"behavior": "allow", "updatedInput": input}));
        let rules = json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]);
        let a: Value = serde_json::from_str(&allow("r", &input, Some(&rules))).unwrap();
        assert_eq!(a["response"]["response"]["updatedPermissions"], rules);
        let d: Value = serde_json::from_str(&deny("r", "No thanks")).unwrap();
        assert_eq!(d["response"]["response"], json!({"behavior": "deny", "message": "No thanks"}));
        let u: Value = serde_json::from_str(&user_message("hi")).unwrap();
        assert_eq!(u["message"]["content"][0]["text"], "hi");
        assert_eq!(serde_json::from_str::<Value>(&interrupt("i1")).unwrap()["request"]["subtype"], "interrupt");
    }

    #[test]
    fn arguments_and_summaries() {
        let a = args(Mode::AcceptEdits, Some("5f1c"), Some("sonnet"));
        assert!(a.windows(2).any(|w| w == ["--permission-mode", "acceptEdits"]));
        assert!(a.windows(2).any(|w| w == ["--permission-prompt-tool", "stdio"]));
        assert!(a.windows(2).any(|w| w == ["--resume", "5f1c"]));
        assert!(a.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(!args(Mode::Ask, None, None).contains(&"--resume".to_string()));
        assert_eq!(tool_summary("Edit", &json!({"file_path": "D:\\p\\src\\main.rs"})), "Edit main.rs");
        assert_eq!(tool_summary("Bash", &json!({"command": "npm test\nnpm run lint"})), "Bash: npm test");
        let p = change_preview("Edit", &json!({"old_string": "a\nb", "new_string": "c"}), 10).unwrap();
        assert_eq!(p, [('-', "a".into()), ('-', "b".into()), ('+', "c".into())]);
        let long = change_preview("Write", &json!({"content": "1\n2\n3\n4"}), 2).unwrap();
        assert_eq!(long.last().unwrap().1, "… 2 more lines");
        assert!(change_preview("Read", &json!({}), 5).is_none());
    }

    #[test]
    fn reads_the_account_status() {
        let json = r#"{"loggedIn":true,"authMethod":"claude.ai","email":"dev@example.com","subscriptionType":"max"}"#;
        assert_eq!(
            parse_account(json),
            Some(Account { logged_in: true, email: "dev@example.com".into(), plan: "max".into() })
        );
        let console = r#"{"loggedIn":true,"authMethod":"console","email":"a@b.c"}"#;
        assert_eq!(parse_account(console).unwrap().plan, "console");
        assert!(!parse_account(r#"{"loggedIn":false}"#).unwrap().logged_in);
        assert_eq!(parse_account("not json"), None);
    }

    #[test]
    fn finds_the_newest_bundled_claude() {
        let dir = tempfile::tempdir().unwrap();
        let exe = if cfg!(windows) { "claude.exe" } else { "claude" };
        for v in ["2.1.9-win32-x64", "2.1.337-win32-x64", "2.1.40"] {
            let bin = dir.path().join(format!("anthropic.claude-code-{v}")).join("resources").join("native-binary");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(exe), "").unwrap();
        }
        std::fs::create_dir_all(dir.path().join("other.ext-9.9.9")).unwrap();
        let found = bundled_in(dir.path(), exe).unwrap();
        assert!(found.to_string_lossy().contains("2.1.337"), "{}", found.display());
    }
}
