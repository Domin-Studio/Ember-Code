//! Tasks: commands for the open folder, found automatically (Cargo, npm
//! scripts) or defined in `.ember/tasks.toml`, run in a terminal tab.
//!
//! ```toml
//! [[task]]
//! name = "Serve docs"
//! command = "mdbook serve docs"
//!
//! [[task]]
//! name = "Build"
//! command = "make"
//! problem_matcher = "$gcc"   # errors in its output go to the Problems list
//!
//! [[task]]
//! name = "Watch"
//! command = "npx tsc --watch"
//! problem_matcher = "$tsc"
//! background = { begins = "Starting (incremental )?compilation", ends = "Watching for file changes" }
//! ```

use crate::problem_matchers::{Background, BackgroundSpec, Matcher, MatcherSpec};
use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Task {
    pub name: String,
    pub command: String,
    /// Finds errors in the task's output for the Problems list.
    pub matcher: Option<Matcher>,
    /// For a task that keeps running: which part of its output is the last run.
    pub background: Option<Background>,
}

#[derive(Deserialize)]
struct TasksFile {
    #[serde(default)]
    task: Vec<TaskEntry>,
}

#[derive(Deserialize)]
struct TaskEntry {
    name: String,
    command: String,
    problem_matcher: Option<MatcherSpec>,
    background: Option<BackgroundSpec>,
}

/// The matcher a script's command suggests (`tsc`, `eslint`).
fn guess_matcher(script: &str) -> Option<(Matcher, Option<Background>)> {
    let words: Vec<&str> = script.split_whitespace().collect();
    let has = |w: &str| words.iter().any(|x| *x == w || x.ends_with(&format!("/{w}")));
    if has("tsc") {
        let watch = words.iter().any(|w| *w == "--watch" || *w == "-w");
        return Matcher::named(if watch { "$tsc-watch" } else { "$tsc" });
    }
    if has("eslint") {
        let compact = script.contains("compact");
        return Matcher::named(if compact { "$eslint-compact" } else { "$eslint-stylish" });
    }
    None
}

/// Tasks for `root`: the user's own first, then detected ones. An invalid
/// tasks file is reported as the error, with the detected tasks still listed.
pub fn detect(root: &Path) -> (Vec<Task>, Option<String>) {
    let mut tasks = Vec::new();
    let mut error = None;
    let file = root.join(".ember").join("tasks.toml");
    if let Ok(text) = std::fs::read_to_string(&file) {
        match toml::from_str::<TasksFile>(&text) {
            Ok(f) => {
                for t in f.task {
                    let mut matcher = None;
                    let mut background = None;
                    if let Some(spec) = &t.problem_matcher {
                        match Matcher::from_spec(spec) {
                            Ok((m, bg)) => (matcher, background) = (Some(m), bg),
                            Err(e) => error = Some(format!("{}: {}: {e}", file.display(), t.name)),
                        }
                    }
                    if let Some(spec) = &t.background {
                        match Background::from_spec(spec) {
                            Ok(bg) => background = Some(bg),
                            Err(e) => error = Some(format!("{}: {}: {e}", file.display(), t.name)),
                        }
                    }
                    tasks.push(Task { name: t.name, command: t.command, matcher, background });
                }
            }
            Err(e) => error = Some(format!("{}: {}", file.display(), e.message())),
        }
    }
    if root.join("Cargo.toml").is_file() {
        for (name, command) in [
            ("cargo build", "cargo build"),
            ("cargo run", "cargo run"),
            ("cargo test", "cargo test"),
            ("cargo check", "cargo check"),
            ("cargo clippy", "cargo clippy"),
        ] {
            tasks.push(Task {
                name: name.into(),
                command: command.into(),
                matcher: Some(Matcher::Rustc),
                background: None,
            });
        }
    }
    if let Some(scripts) = std::fs::read(root.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("scripts").and_then(|s| s.as_object()).cloned())
    {
        // pnpm / yarn when their lockfile is there.
        let runner = if root.join("pnpm-lock.yaml").is_file() {
            "pnpm"
        } else if root.join("yarn.lock").is_file() {
            "yarn"
        } else {
            "npm"
        };
        for (name, script) in &scripts {
            let command = if runner == "npm" { format!("npm run {name}") } else { format!("{runner} {name}") };
            let (matcher, background) = guess_matcher(script.as_str().unwrap_or("")).unzip();
            tasks.push(Task { name: format!("{runner}: {name}"), command, matcher, background: background.flatten() });
        }
    }
    (tasks, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_user_cargo_and_npm_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(detect(root).0.is_empty());

        std::fs::create_dir(root.join(".ember")).unwrap();
        std::fs::write(root.join(".ember/tasks.toml"), "[[task]]\nname = \"Serve\"\ncommand = \"mdbook serve\"\n")
            .unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        std::fs::write(root.join("package.json"), r#"{"scripts": {"dev": "vite", "build": "vite build"}}"#).unwrap();
        let (tasks, error) = detect(root);
        assert_eq!(error, None);
        let names: Vec<&str> = tasks.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names[0], "Serve", "the user's own tasks come first");
        assert!(names.contains(&"cargo test"));
        assert!(names.contains(&"npm: dev") && names.contains(&"npm: build"));
        assert_eq!(tasks.iter().find(|t| t.name == "npm: build").unwrap().command, "npm run build");

        std::fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
        assert!(detect(root).0.iter().any(|t| t.command == "pnpm dev"), "pnpm projects use pnpm");
    }

    #[test]
    fn tasks_get_problem_matchers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join(".ember")).unwrap();
        std::fs::write(
            root.join(".ember/tasks.toml"),
            r#"
[[task]]
name = "make"
command = "make"
problem_matcher = "$gcc"

[[task]]
name = "watch"
command = "node watch.js"
problem_matcher = { regexp = '^(.+):(\d+) (.*)$', file = 1, line = 2, message = 3 }
background = { begins = "start", ends = "done" }

[[task]]
name = "plain"
command = "ls"
"#,
        )
        .unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts": {"types": "tsc --noEmit", "dev": "tsc -w -p .", "lint": "eslint src", "start": "node ."}}"#,
        )
        .unwrap();
        let (tasks, error) = detect(root);
        assert_eq!(error, None);
        let get = |n: &str| tasks.iter().find(|t| t.name == n).unwrap();
        assert!(matches!(get("make").matcher, Some(Matcher::Gcc)));
        assert!(matches!(get("watch").matcher, Some(Matcher::Custom(_))) && get("watch").background.is_some());
        assert!(get("plain").matcher.is_none());
        assert!(matches!(get("cargo build").matcher, Some(Matcher::Rustc)));
        assert!(matches!(get("npm: types").matcher, Some(Matcher::Tsc)) && get("npm: types").background.is_none());
        assert!(get("npm: dev").background.is_some(), "tsc -w keeps running");
        assert!(matches!(get("npm: lint").matcher, Some(Matcher::EslintStylish)));
        assert!(get("npm: start").matcher.is_none());

        // A mistake in a matcher is reported; the task is still offered.
        std::fs::write(
            root.join(".ember/tasks.toml"),
            "[[task]]\nname = \"x\"\ncommand = \"x\"\nproblem_matcher = \"$nope\"\n",
        )
        .unwrap();
        let (tasks, error) = detect(root);
        assert!(error.is_some_and(|e| e.contains("unknown problem matcher $nope")));
        assert!(tasks.iter().any(|t| t.name == "x" && t.matcher.is_none()));
    }

    #[test]
    fn a_broken_tasks_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".ember")).unwrap();
        std::fs::write(dir.path().join(".ember/tasks.toml"), "[[task]]\nname = 1\n").unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        let (tasks, error) = detect(dir.path());
        assert!(error.is_some_and(|e| e.contains("tasks.toml")));
        assert!(!tasks.is_empty(), "detected tasks are still offered");
    }
}
