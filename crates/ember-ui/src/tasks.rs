//! Tasks: commands for the open folder, found automatically (Cargo, npm
//! scripts) or defined in `.ember/tasks.toml`, run in a terminal tab.
//!
//! ```toml
//! [[task]]
//! name = "Serve docs"
//! command = "mdbook serve docs"
//! ```

use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub name: String,
    pub command: String,
    /// Where it came from: "tasks.toml", "cargo" or "npm".
    pub source: &'static str,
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
}

/// Tasks for `root`: the user's own first, then detected ones. An invalid
/// tasks file is reported as the error, with the detected tasks still listed.
pub fn detect(root: &Path) -> (Vec<Task>, Option<String>) {
    let mut tasks = Vec::new();
    let mut error = None;
    let file = root.join(".ember").join("tasks.toml");
    if let Ok(text) = std::fs::read_to_string(&file) {
        match toml::from_str::<TasksFile>(&text) {
            Ok(f) => tasks.extend(f.task.into_iter().map(|t| Task {
                name: t.name,
                command: t.command,
                source: "tasks.toml",
            })),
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
            tasks.push(Task { name: name.into(), command: command.into(), source: "cargo" });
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
        for name in scripts.keys() {
            let command = if runner == "npm" { format!("npm run {name}") } else { format!("{runner} {name}") };
            tasks.push(Task { name: format!("{runner}: {name}"), command, source: "npm" });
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
