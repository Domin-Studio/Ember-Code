//! Test fixture: a panel of tasks. Clicking "run:<name>" marks it done;
//! "hide" hides the panel.

wit_bindgen::generate!({
    world: "extension",
    path: "../../../../../sdk/wit",
});

use ember::plugin::{host, integrations};
use exports::ember::plugin::plugin::{Command, Guest};
use std::cell::RefCell;

thread_local! {
    static DONE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn show() {
    let row = |label: &str, depth: u32, command: &str| {
        let done = DONE.with(|d| d.borrow().iter().any(|n| command == format!("run:{n}")));
        integrations::PanelItem {
            label: label.into(),
            description: if done { "done".into() } else { String::new() },
            depth,
            command: command.into(),
        }
    };
    integrations::set_panel(
        "Tasks",
        &[row("Build", 0, "run:build"), row("Unit tests", 1, "run:test"), row("Notes\nline two", 0, "")],
    );
}

struct Fixture;

impl Guest for Fixture {
    fn activate() -> Vec<Command> {
        show();
        vec![Command { id: "hide".into(), title: "Hide the panel".into() }]
    }

    fn run_command(id: String) -> Result<(), String> {
        if id == "hide" {
            integrations::set_panel("", &[]);
        } else if let Some(name) = id.strip_prefix("run:") {
            host::log(&format!("ran {name}"));
            DONE.with(|d| d.borrow_mut().push(name.to_string()));
            show();
        }
        Ok(())
    }

    fn active_file_changed(_path: Option<String>) {}
}

export!(Fixture);
