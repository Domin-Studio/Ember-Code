//! Test fixture: calls every `integrations` function.

wit_bindgen::generate!({
    world: "extension",
    path: "../../../../../sdk/wit",
});

use ember::plugin::{host, integrations};
use exports::ember::plugin::plugin::{Command, Guest};

struct Fixture;

impl Guest for Fixture {
    fn activate() -> Vec<Command> {
        vec![Command { id: "all".into(), title: "All".into() }]
    }

    fn run_command(_id: String) -> Result<(), String> {
        let client = integrations::get_config("client_id").unwrap_or_default();
        let name = integrations::workspace_name().unwrap_or_else(|| "-".into());
        host::log(&format!("config={client} workspace={name}"));
        integrations::discord_set_activity(&client, "Editing", &format!("in {name}"))?;
        integrations::discord_clear();
        host::log(&format!("platform={}", integrations::platform()));
        let found = |line| integrations::Found { path: "src/a.rs".into(), line, column: 3, text: "TODO: tidy".into() };
        integrations::show_locations("TODOs", &[found(4), found(9)]);
        integrations::open_terminal("Tool", "tool", &["--flag".to_string()])
    }

    fn active_file_changed(_path: Option<String>) {}
}

export!(Fixture);
