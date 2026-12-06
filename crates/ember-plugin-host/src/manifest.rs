//! `plugin.toml` (schema: Ember-Code-Plugins/schemas/plugin-manifest.schema.json).

use serde::Deserialize;

/// The newest plugin API this host implements (new plugins target it).
pub const PLUGIN_API: &str = "0.2";
/// Every API version this host can run: 0.2 only added the `integrations`
/// interface, so 0.1 plugins keep working.
pub const SUPPORTED_APIS: &[&str] = &["0.1", "0.2"];

/// Every permission a manifest may request (same list as the schema).
const PERMISSIONS: &[&str] = &[
    "workspace.read",
    "workspace.write",
    "ipc:discord",
    "secrets",
    "terminal.run",
    "ui.panel",
    "ui.statusbar",
    "ui.commands",
    "ui.modal",
];
const PREFIXED: &[&str] = &["fs.read:", "net:", "process:"];

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Engines {
    pub ember: String,
    pub plugin_api: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub manifest_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub publisher: String,
    pub license: String,
    pub engines: Engines,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let m: Manifest = toml::from_str(text).map_err(|e| format!("plugin.toml: {}", e.message()))?;
        m.validate()?;
        Ok(m)
    }

    fn validate(&self) -> Result<(), String> {
        if self.manifest_version != 1 {
            return Err(format!("unsupported manifest_version {}", self.manifest_version));
        }
        let valid_id = self.id.split_once('.').is_some_and(|(publisher, name)| {
            let part =
                |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            part(publisher) && part(name)
        });
        if !valid_id {
            return Err(format!("invalid id \"{}\" (expected publisher.name in lowercase)", self.id));
        }
        if !SUPPORTED_APIS.contains(&self.engines.plugin_api.as_str()) {
            return Err(format!(
                "{} needs plugin API {}, but this version of Ember Code provides {}",
                self.name,
                self.engines.plugin_api,
                SUPPORTED_APIS.join(" and ")
            ));
        }
        for p in &self.permissions {
            let known = PERMISSIONS.contains(&p.as_str())
                || PREFIXED.iter().any(|pre| p.strip_prefix(pre).is_some_and(|rest| !rest.is_empty()));
            if !known {
                return Err(format!("unknown permission \"{p}\""));
            }
        }
        if let Some(entry) = &self.entry
            && (!entry.ends_with(".wasm") || entry.contains("..") || entry.starts_with(['/', '\\']))
        {
            return Err(format!("invalid entry \"{entry}\""));
        }
        Ok(())
    }

    /// Human-readable description of each permission, for the approval prompt.
    pub fn permission_descriptions(&self) -> Vec<String> {
        self.permissions
            .iter()
            .map(|p| match p.as_str() {
                "workspace.read" => "Read files in the open folder".to_string(),
                "workspace.write" => "Change files in the open folder".to_string(),
                "ui.statusbar" => "Show text in the status bar".to_string(),
                "ui.commands" => "Add commands to the command palette".to_string(),
                "ui.panel" => "Show a panel".to_string(),
                "ui.modal" => "Show dialogs".to_string(),
                "ipc:discord" => "Talk to the Discord app on this computer".to_string(),
                "secrets" => "Store secrets in the system keychain".to_string(),
                "terminal.run" => "Run commands in a terminal".to_string(),
                other => match other.split_once(':') {
                    Some(("net", host)) => format!("Connect to {host}"),
                    Some(("process", prog)) => format!("Run the program {prog}"),
                    Some(("fs.read", path)) => format!("Read {path}"),
                    _ => other.to_string(),
                },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
manifest_version = 1
id = "ember.word-count"
name = "Word Count"
version = "0.1.0"
description = "x"
publisher = "ember"
license = "MIT"
entry = "plugin.wasm"
permissions = ["workspace.read", "net:api.example.com"]
categories = ["other"]
[engines]
ember = ">=0.1.0"
plugin_api = "0.1"
"#;

    #[test]
    fn parses_and_describes_permissions() {
        let m = Manifest::parse(GOOD).unwrap();
        assert_eq!(m.id, "ember.word-count");
        assert_eq!(m.permission_descriptions(), ["Read files in the open folder", "Connect to api.example.com"]);
    }

    #[test]
    fn rejects_bad_manifests() {
        let bad = |from: &str, to: &str| Manifest::parse(&GOOD.replace(from, to)).unwrap_err();
        assert!(bad("ember.word-count", "Word Count").contains("invalid id"));
        assert!(bad("plugin_api = \"0.1\"", "plugin_api = \"9.0\"").contains("plugin API"));
        assert!(bad("\"workspace.read\"", "\"root\"").contains("unknown permission"));
        assert!(bad("plugin.wasm", "../evil.wasm").contains("invalid entry"));
        assert!(Manifest::parse("not toml =").is_err());
    }
}
