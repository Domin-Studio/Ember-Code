//! Example Ember Code plugin. Build with:
//! `cargo build --release --target wasm32-unknown-unknown`
//! then copy `word_count.wasm` next to `plugin.toml` as `plugin.wasm`.

wit_bindgen::generate!({
    world: "extension",
    path: "../../wit",
});

use exports::ember::plugin::plugin::{Command, Guest};
use ember::plugin::host;

struct WordCount;

fn count(text: &str) -> (usize, usize) {
    (text.split_whitespace().count(), text.lines().count())
}

impl Guest for WordCount {
    fn activate() -> Vec<Command> {
        host::log("word-count activated");
        vec![Command { id: "count".into(), title: "Count Words in Active File".into() }]
    }

    fn run_command(id: String) -> Result<(), String> {
        if id != "count" {
            return Err(format!("unknown command {id}"));
        }
        let Some(path) = host::active_file() else {
            host::notify("No file is open.", false);
            return Ok(());
        };
        let text = host::read_file(&path)?;
        let (words, lines) = count(&text);
        host::notify(&format!("{path}: {words} words, {lines} lines"), false);
        Ok(())
    }

    fn active_file_changed(path: Option<String>) {
        let status = match path.map(|p| host::read_file(&p)) {
            Some(Ok(text)) => format!("{} words", count(&text).0),
            _ => String::new(),
        };
        host::set_status(&status);
    }
}

export!(WordCount);
