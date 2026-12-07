//! Problem matchers: errors and warnings found in a task's output (compilers,
//! linters), for the Problems list. Built in: `$rustc` (also Clippy),
//! `$tsc`, `$gcc` (also Clang), `$go`, `$eslint-stylish`, `$eslint-compact`;
//! or a regular expression with the numbers of its groups.

use crate::editor::Severity;
use regex::Regex;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// The most problems taken from one task's output.
const MAX_PROBLEMS: usize = 5_000;

/// A problem found in task output; line and column are 0-based (column in chars).
#[derive(Clone, Debug, PartialEq)]
pub struct TaskProblem {
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
    pub severity: Severity,
    pub message: String,
    /// The tool's rule or error code (`E0308`, `TS2322`, `no-var`).
    pub code: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Matcher {
    Rustc,
    Tsc,
    Gcc,
    Go,
    EslintStylish,
    EslintCompact,
    Custom(Arc<Custom>),
}

/// A user's pattern: one line per problem, with the group numbers of its parts.
#[derive(Debug)]
pub struct Custom {
    pub regex: Regex,
    pub file: usize,
    pub line: usize,
    pub column: Option<usize>,
    pub severity: Option<usize>,
    pub message: usize,
    pub code: Option<usize>,
    /// What the problems are when the pattern has no severity group.
    pub default_severity: Severity,
    /// The tool's name, shown after each message.
    pub owner: String,
}

/// How a task's matcher is written in `tasks.toml`: a built-in name, or a table.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum MatcherSpec {
    Named(String),
    Pattern(PatternSpec),
}

#[derive(Clone, Debug, Deserialize)]
pub struct PatternSpec {
    pub regexp: String,
    pub file: usize,
    pub line: usize,
    pub column: Option<usize>,
    pub severity: Option<usize>,
    pub message: usize,
    pub code: Option<usize>,
    /// "error" (default), "warning" or "info", for patterns without a severity group.
    pub default_severity: Option<String>,
    pub owner: Option<String>,
}

/// A task that keeps running (a watcher): problems are taken from the output
/// between the last line matching `begins` and the next matching `ends`.
#[derive(Clone, Debug)]
pub struct Background {
    pub begins: Regex,
    pub ends: Regex,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BackgroundSpec {
    pub begins: String,
    pub ends: String,
}

impl Matcher {
    /// A built-in matcher by name (with or without the `$`); for `$tsc-watch`
    /// the background patterns come with it.
    pub fn named(name: &str) -> Option<(Matcher, Option<Background>)> {
        Some(match name.trim_start_matches('$') {
            "rustc" | "rust" | "cargo" => (Matcher::Rustc, None),
            "tsc" => (Matcher::Tsc, None),
            "tsc-watch" => (Matcher::Tsc, Some(tsc_watch())),
            "gcc" | "clang" => (Matcher::Gcc, None),
            "go" => (Matcher::Go, None),
            "eslint-stylish" | "eslint" => (Matcher::EslintStylish, None),
            "eslint-compact" => (Matcher::EslintCompact, None),
            _ => return None,
        })
    }

    /// The matcher a `tasks.toml` entry describes.
    pub fn from_spec(spec: &MatcherSpec) -> Result<(Matcher, Option<Background>), String> {
        match spec {
            MatcherSpec::Named(name) => Matcher::named(name).ok_or_else(|| format!("unknown problem matcher {name}")),
            MatcherSpec::Pattern(p) => {
                let regex = Regex::new(&p.regexp).map_err(|e| e.to_string())?;
                let groups = regex.captures_len();
                for g in
                    [Some(p.file), Some(p.line), p.column, p.severity, Some(p.message), p.code].into_iter().flatten()
                {
                    if g == 0 || g >= groups {
                        return Err(format!("the pattern has no group {g}"));
                    }
                }
                let default_severity = match p.default_severity.as_deref() {
                    None => Severity::Error,
                    Some(s) => severity(s).ok_or_else(|| format!("unknown severity {s}"))?,
                };
                Ok((
                    Matcher::Custom(Arc::new(Custom {
                        regex,
                        file: p.file,
                        line: p.line,
                        column: p.column,
                        severity: p.severity,
                        message: p.message,
                        code: p.code,
                        default_severity,
                        owner: p.owner.clone().unwrap_or_default(),
                    })),
                    None,
                ))
            }
        }
    }

    /// The tool's name, shown after each problem's message.
    pub fn owner(&self) -> &str {
        match self {
            Matcher::Rustc => "rustc",
            Matcher::Tsc => "ts",
            Matcher::Gcc => "gcc",
            Matcher::Go => "go",
            Matcher::EslintStylish | Matcher::EslintCompact => "eslint",
            Matcher::Custom(c) => &c.owner,
        }
    }
}

impl Background {
    pub fn from_spec(spec: &BackgroundSpec) -> Result<Background, String> {
        Ok(Background {
            begins: Regex::new(&spec.begins).map_err(|e| e.to_string())?,
            ends: Regex::new(&spec.ends).map_err(|e| e.to_string())?,
        })
    }

    /// The output of the last finished run: None while one is still going
    /// (or none has finished), so the previous problems stay shown.
    pub fn last_run<'a>(&self, lines: &'a [String]) -> Option<&'a [String]> {
        let start = lines.iter().rposition(|l| self.begins.is_match(l)).unwrap_or(0);
        let end = start + lines[start..].iter().position(|l| self.ends.is_match(l))?;
        Some(&lines[start..=end])
    }
}

fn tsc_watch() -> Background {
    Background {
        begins: Regex::new(
            r"Starting compilation in watch mode|File change detected\. Starting incremental compilation",
        )
        .unwrap(),
        ends: Regex::new(r"Found \d+ errors?\. Watching for file changes|Watching for file changes\.").unwrap(),
    }
}

fn severity(s: &str) -> Option<Severity> {
    match s.to_ascii_lowercase().as_str() {
        "error" | "fatal error" | "err" | "e" => Some(Severity::Error),
        "warning" | "warn" | "w" => Some(Severity::Warning),
        "info" | "information" | "note" | "hint" | "i" => Some(Severity::Info),
        _ => None,
    }
}

macro_rules! re {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}

re!(RUSTC_HEADER, r"^(error|warning)(?:\[([\w:-]+)\])?: (.+)$");
re!(RUSTC_ARROW, r"^\s*--> (.+?):(\d+):(\d+)$");
re!(TSC, r"^(.+?)\((\d+),(\d+)\): (error|warning|info) (TS\d+)\s*: (.*)$");
re!(TSC_PRETTY, r"^(.+?):(\d+):(\d+) - (error|warning|info) (TS\d+): (.*)$");
re!(GCC, r"^(.+?):(\d+):(\d+):\s+(fatal error|error|warning):\s+(.*?)(?:\s+\[([\w=+-]+)\])?$");
re!(GO, r"^(?:\.[/\\])?([^:\s][^:]*\.go):(\d+):(\d+): (.*)$");
re!(ESLINT_ITEM, r"^\s+(\d+):(\d+)\s+(error|warning|info)\s+(.+?)(?:\s{2,}([\w@/-]+))?$");
re!(ESLINT_COMPACT, r"^(.+?): line (\d+), col (\d+), (Error|Warning|Info) - (.+?)(?: \(([\w@/-]+)\))?$");

/// The problems in `lines` (a task's output), with relative paths taken from `root`.
pub fn find_problems(matcher: &Matcher, lines: &[String], root: &Path) -> Vec<TaskProblem> {
    let mut out = Vec::new();
    let num = |s: &str| s.parse::<u32>().unwrap_or(1).saturating_sub(1);
    let path = |p: &str| {
        let p = Path::new(p.trim());
        if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
    };
    match matcher {
        Matcher::Rustc => {
            // `error[E0308]: mismatched types` then, a line or two later, `  --> src/main.rs:4:18`.
            let mut header: Option<(Severity, Option<String>, String, usize)> = None;
            for (i, l) in lines.iter().enumerate() {
                if let Some(c) = RUSTC_HEADER.captures(l) {
                    let sev = if &c[1] == "error" { Severity::Error } else { Severity::Warning };
                    header = Some((sev, c.get(2).map(|m| m.as_str().to_string()), c[3].to_string(), i));
                } else if let Some(c) = RUSTC_ARROW.captures(l)
                    && let Some((severity, code, message, at)) = header.take()
                    && i - at <= 3
                {
                    out.push(TaskProblem {
                        path: path(&c[1]),
                        line: num(&c[2]),
                        column: num(&c[3]),
                        severity,
                        message,
                        code,
                    });
                }
            }
        }
        Matcher::Tsc => {
            for l in lines {
                if let Some(c) = TSC.captures(l).or_else(|| TSC_PRETTY.captures(l)) {
                    out.push(TaskProblem {
                        path: path(&c[1]),
                        line: num(&c[2]),
                        column: num(&c[3]),
                        severity: severity(&c[4]).unwrap_or(Severity::Error),
                        message: c[6].to_string(),
                        code: Some(c[5].to_string()),
                    });
                }
            }
        }
        Matcher::Gcc => {
            for l in lines {
                if let Some(c) = GCC.captures(l) {
                    out.push(TaskProblem {
                        path: path(&c[1]),
                        line: num(&c[2]),
                        column: num(&c[3]),
                        severity: severity(&c[4]).unwrap_or(Severity::Error),
                        message: c[5].to_string(),
                        code: c.get(6).map(|m| m.as_str().to_string()),
                    });
                }
            }
        }
        Matcher::Go => {
            for l in lines {
                if let Some(c) = GO.captures(l) {
                    out.push(TaskProblem {
                        path: path(&c[1]),
                        line: num(&c[2]),
                        column: num(&c[3]),
                        severity: Severity::Error,
                        message: c[4].to_string(),
                        code: None,
                    });
                }
            }
        }
        Matcher::EslintStylish => {
            // A file's path on its own line, then its problems indented below it.
            let mut file: Option<PathBuf> = None;
            for l in lines {
                if l.trim().is_empty() {
                    file = None;
                } else if !l.starts_with(char::is_whitespace) {
                    file = (!l.starts_with('✖')).then(|| path(l));
                } else if let (Some(f), Some(c)) = (&file, ESLINT_ITEM.captures(l)) {
                    out.push(TaskProblem {
                        path: f.clone(),
                        line: num(&c[1]),
                        column: num(&c[2]),
                        severity: severity(&c[3]).unwrap_or(Severity::Error),
                        message: c[4].trim().to_string(),
                        code: c.get(5).map(|m| m.as_str().to_string()),
                    });
                }
            }
        }
        Matcher::EslintCompact => {
            for l in lines {
                if let Some(c) = ESLINT_COMPACT.captures(l) {
                    out.push(TaskProblem {
                        path: path(&c[1]),
                        line: num(&c[2]),
                        column: num(&c[3]),
                        severity: severity(&c[4]).unwrap_or(Severity::Error),
                        message: c[5].to_string(),
                        code: c.get(6).map(|m| m.as_str().to_string()),
                    });
                }
            }
        }
        Matcher::Custom(m) => {
            for l in lines {
                let Some(c) = m.regex.captures(l) else { continue };
                let group = |g: usize| c.get(g).map(|x| x.as_str()).unwrap_or("");
                out.push(TaskProblem {
                    path: path(group(m.file)),
                    line: num(group(m.line)),
                    column: m.column.map_or(0, |g| num(group(g))),
                    severity: m.severity.and_then(|g| severity(group(g))).unwrap_or(m.default_severity),
                    message: group(m.message).trim().to_string(),
                    code: m.code.map(|g| group(g).to_string()).filter(|s| !s.is_empty()),
                });
            }
        }
    }
    // The same problem printed twice (a rebuild in one terminal) is listed once.
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert((p.path.clone(), p.line, p.column, p.message.clone())));
    out.truncate(MAX_PROBLEMS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    fn short(ps: &[TaskProblem], root: &Path) -> Vec<(String, u32, u32, Severity, String, Option<String>)> {
        ps.iter()
            .map(|p| {
                let rel = p.path.strip_prefix(root).unwrap_or(&p.path).to_string_lossy().replace('\\', "/");
                (rel, p.line, p.column, p.severity, p.message.clone(), p.code.clone())
            })
            .collect()
    }

    #[test]
    fn rustc_and_clippy_output() {
        let root = Path::new("/proj");
        let out = lines(
            "   Compiling demo v0.1.0 (/proj)
warning: unused variable: `x`
 --> src/main.rs:2:9
  |
2 |     let x = 5;
  |         ^ help: if this is intentional, prefix it with an underscore: `_x`
  |
  = note: `#[warn(unused_variables)]` on by default

error[E0308]: mismatched types
  --> src/lib.rs:10:18
   |
note: function defined here
  --> src/lib.rs:3:4
warning: this `if` has identical blocks
 --> src/main.rs:7:5
  |
  = help: for further information visit https://rust-lang.github.io/rust-clippy/
warning: `demo` (bin \"demo\") generated 2 warnings
error: could not compile `demo` (lib) due to 1 previous error",
        );
        let found = find_problems(&Matcher::Rustc, &out, root);
        assert_eq!(
            short(&found, root),
            [
                ("src/main.rs".into(), 1, 8, Severity::Warning, "unused variable: `x`".into(), None),
                ("src/lib.rs".into(), 9, 17, Severity::Error, "mismatched types".into(), Some("E0308".into())),
                ("src/main.rs".into(), 6, 4, Severity::Warning, "this `if` has identical blocks".into(), None),
            ]
        );
    }

    #[test]
    fn tsc_gcc_go_and_eslint_output() {
        let root = Path::new("/proj");
        let tsc = lines(
            "src/app.ts(3,7): error TS2322: Type 'string' is not assignable to type 'number'.
src/util.ts:12:1 - warning TS6133: 'x' is declared but its value is never read.",
        );
        assert_eq!(
            short(&find_problems(&Matcher::Tsc, &tsc, root), root),
            [
                (
                    "src/app.ts".into(),
                    2,
                    6,
                    Severity::Error,
                    "Type 'string' is not assignable to type 'number'.".into(),
                    Some("TS2322".into())
                ),
                (
                    "src/util.ts".into(),
                    11,
                    0,
                    Severity::Warning,
                    "'x' is declared but its value is never read.".into(),
                    Some("TS6133".into())
                ),
            ]
        );

        let gcc = lines(
            "main.cpp:5:10: fatal error: missing.h: No such file or directory
src/a.c:3:5: warning: unused variable 'y' [-Wunused-variable]
src/a.c:3:5: note: declared here
In file included from main.cpp:1:",
        );
        assert_eq!(
            short(&find_problems(&Matcher::Gcc, &gcc, root), root),
            [
                ("main.cpp".into(), 4, 9, Severity::Error, "missing.h: No such file or directory".into(), None),
                (
                    "src/a.c".into(),
                    2,
                    4,
                    Severity::Warning,
                    "unused variable 'y'".into(),
                    Some("-Wunused-variable".into())
                ),
            ]
        );

        let go = lines("# demo\n./main.go:8:2: undefined: fmt.Printn");
        assert_eq!(
            short(&find_problems(&Matcher::Go, &go, root), root),
            [("main.go".into(), 7, 1, Severity::Error, "undefined: fmt.Printn".into(), None)]
        );

        let stylish = lines(
            "
/proj/src/index.js
  1:1   error    Unexpected var, use let or const instead  no-var
  4:10  warning  'unused' is defined but never used        no-unused-vars

✖ 2 problems (1 error, 1 warning)",
        );
        assert_eq!(
            short(&find_problems(&Matcher::EslintStylish, &stylish, root), root),
            [
                (
                    "src/index.js".into(),
                    0,
                    0,
                    Severity::Error,
                    "Unexpected var, use let or const instead".into(),
                    Some("no-var".into())
                ),
                (
                    "src/index.js".into(),
                    3,
                    9,
                    Severity::Warning,
                    "'unused' is defined but never used".into(),
                    Some("no-unused-vars".into())
                ),
            ]
        );

        let compact = lines("/proj/a.js: line 2, col 5, Error - Missing semicolon. (semi)");
        assert_eq!(
            short(&find_problems(&Matcher::EslintCompact, &compact, root), root),
            [("a.js".into(), 1, 4, Severity::Error, "Missing semicolon.".into(), Some("semi".into()))]
        );
    }

    #[test]
    fn custom_patterns_and_their_mistakes() {
        let root = Path::new("/proj");
        let spec: MatcherSpec = toml::from_str::<toml::Table>(
            r#"m = { regexp = '^(\S+)@(\d+): (\w+) (.*)$', file = 1, line = 2, severity = 3, message = 4, owner = "mylint" }"#,
        )
        .unwrap()["m"]
            .clone()
            .try_into()
            .unwrap();
        let (m, bg) = Matcher::from_spec(&spec).unwrap();
        assert!(bg.is_none());
        assert_eq!(m.owner(), "mylint");
        let found = find_problems(&m, &lines("lib/x.py@4: warning too long\nok"), root);
        assert_eq!(short(&found, root), [("lib/x.py".into(), 3, 0, Severity::Warning, "too long".into(), None)]);

        let bad: MatcherSpec = MatcherSpec::Pattern(PatternSpec {
            regexp: "(a)".into(),
            file: 1,
            line: 2,
            column: None,
            severity: None,
            message: 1,
            code: None,
            default_severity: None,
            owner: None,
        });
        assert_eq!(Matcher::from_spec(&bad).unwrap_err(), "the pattern has no group 2");
        assert!(Matcher::from_spec(&MatcherSpec::Named("$nope".into())).is_err());
        assert!(matches!(Matcher::named("$tsc-watch"), Some((Matcher::Tsc, Some(_)))));
    }

    #[test]
    fn background_tasks_use_the_last_finished_run() {
        let (_, bg) = Matcher::named("$tsc-watch").unwrap();
        let bg = bg.unwrap();
        let first = lines(
            "[10:00:00] Starting compilation in watch mode...
a.ts(1,1): error TS1: one
[10:00:01] Found 1 error. Watching for file changes.",
        );
        assert_eq!(bg.last_run(&first).unwrap().len(), 3);

        // A new run started: the last finished one stays until it ends.
        let mut running = first.clone();
        running.push("[10:00:05] File change detected. Starting incremental compilation...".into());
        assert_eq!(bg.last_run(&running), None);

        running.push("[10:00:06] Found 0 errors. Watching for file changes.".into());
        let run = bg.last_run(&running).unwrap();
        assert_eq!(run.len(), 2);
        assert!(find_problems(&Matcher::Tsc, run, Path::new("/")).is_empty());
    }
}
