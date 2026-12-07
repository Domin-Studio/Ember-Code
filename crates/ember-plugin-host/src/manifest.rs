//! `plugin.toml` (schema: Ember-Code-Plugins/schemas/plugin-manifest.schema.json).

use serde::Deserialize;

/// The newest plugin API this host implements (new plugins target it).
pub const PLUGIN_API: &str = "0.7";
/// Every API version this host can run: each version only added interfaces,
/// so older plugins keep working.
pub const SUPPORTED_APIS: &[&str] = &["0.1", "0.2", "0.3", "0.4", "0.5", "0.6", "0.7"];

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

/// A `net:` permission's host: `api.example.com`, `*.example.com`, `localhost`, an IP address or `*`.
fn valid_net_pattern(host: &str) -> bool {
    let name = host.strip_prefix("*.").unwrap_or(host);
    host == "*"
        || (!name.is_empty()
            && !name.starts_with(['.', '-'])
            && !name.ends_with(['.', '-'])
            && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')))
}

/// At most this many settings per plugin.
const MAX_SETTINGS: usize = 32;

/// A setting the plugin declares in `[[settings]]`; Ember Code shows it in
/// Settings → Plugins and saves it under `[plugins."<id>"]`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingSpec {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: SettingKind,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default: Option<SettingValue>,
    /// The values a `choice` setting allows.
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    Boolean,
    String,
    Choice,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SettingValue {
    Bool(bool),
    Text(String),
}

impl SettingValue {
    /// As the plugin sees it through `get-config`.
    pub fn as_text(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Text(s) => s.clone(),
        }
    }
}

impl SettingSpec {
    /// The default, or the type's empty value.
    pub fn default_value(&self) -> SettingValue {
        match (&self.default, self.kind) {
            (Some(v), _) => v.clone(),
            (None, SettingKind::Boolean) => SettingValue::Bool(false),
            (None, SettingKind::Choice) => SettingValue::Text(self.options.first().cloned().unwrap_or_default()),
            (None, SettingKind::String) => SettingValue::Text(String::new()),
        }
    }

    fn validate(&self) -> Result<(), String> {
        let key_ok = !self.key.is_empty()
            && self.key.len() <= 40
            && self.key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !key_ok {
            return Err(format!("invalid setting key \"{}\" (lowercase letters, digits and _)", self.key));
        }
        if self.title.trim().is_empty() || self.title.chars().count() > 60 {
            return Err(format!("setting {}: title must be 1-60 characters", self.key));
        }
        if self.description.chars().count() > 300 {
            return Err(format!("setting {}: description is over 300 characters", self.key));
        }
        let default_ok = match (&self.default, self.kind) {
            (None, _) => true,
            (Some(SettingValue::Bool(_)), SettingKind::Boolean) => true,
            (Some(SettingValue::Text(_)), SettingKind::String) => true,
            (Some(SettingValue::Text(v)), SettingKind::Choice) => self.options.contains(v),
            _ => false,
        };
        if !default_ok {
            return Err(format!("setting {}: default doesn't match its type", self.key));
        }
        if (self.kind == SettingKind::Choice) == self.options.is_empty() {
            return Err(format!("setting {}: `options` is required for (and only for) choice", self.key));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Engines {
    pub ember: String,
    pub plugin_api: String,
}

/// A language server the plugin brings (`[[language_servers]]`). Ember Code
/// runs it; the plugin needs `process:<command>`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageServerSpec {
    pub name: String,
    /// A program name looked up in the project's node_modules/.bin, then PATH.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub languages: Vec<String>,
    /// Runs next to the language's main server (a linter) instead of replacing it.
    #[serde(default)]
    pub additional: bool,
    /// Answers to the server's `workspace/configuration` requests.
    #[serde(default)]
    pub configuration: Option<toml::Table>,
    /// How to install the program, shown when it's missing.
    #[serde(default)]
    pub install: String,
}

/// A formatter program the plugin brings (`[[formatters]]`): the document on
/// stdin, the formatted text on stdout. Needs `process:<command>`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormatterSpec {
    pub name: String,
    pub command: String,
    /// `${file}` is replaced with the document's path.
    #[serde(default)]
    pub args: Vec<String>,
    pub languages: Vec<String>,
    #[serde(default)]
    pub install: String,
}

/// Snippets for some languages (`[[snippets]]`): a JSON file in the plugin,
/// in VS Code's snippet format (`{"Name": {"prefix", "body", "description"}}`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnippetSpec {
    pub languages: Vec<String>,
    pub path: String,
}

/// At most this many snippet files per plugin.
const MAX_SNIPPET_FILES: usize = 32;

/// File and folder icons (`[icon_theme]`): SVG or PNG files in the package.
/// Users pick the theme in Settings -> Workbench -> File icon theme.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IconThemeSpec {
    pub name: String,
    /// Files that match nothing else.
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub folder_open: Option<String>,
    /// By extension without the dot; compound ones such as `d.ts` win over `ts`.
    #[serde(default)]
    pub extensions: std::collections::BTreeMap<String, String>,
    /// By exact file name (case-insensitive), e.g. `package.json`.
    #[serde(default)]
    pub file_names: std::collections::BTreeMap<String, String>,
    /// By folder name (case-insensitive), e.g. `src`.
    #[serde(default)]
    pub folder_names: std::collections::BTreeMap<String, String>,
    /// The same folders when expanded (falls back to `folder_names`).
    #[serde(default)]
    pub folder_names_open: std::collections::BTreeMap<String, String>,
}

/// At most this many icon mappings per theme.
/// Material Icon Theme, one of the largest, has about 13 000.
const MAX_ICON_MAPPINGS: usize = 20_000;

impl IconThemeSpec {
    /// Every icon file the theme uses (relative to the plugin folder).
    pub fn files(&self) -> std::collections::BTreeSet<&str> {
        [&self.file, &self.folder, &self.folder_open]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .chain(self.extensions.values().map(String::as_str))
            .chain(self.file_names.values().map(String::as_str))
            .chain(self.folder_names.values().map(String::as_str))
            .chain(self.folder_names_open.values().map(String::as_str))
            .collect()
    }

    fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() || self.name.chars().count() > 60 {
            return Err("icon_theme: name must be 1-60 characters".into());
        }
        let mappings =
            self.extensions.len() + self.file_names.len() + self.folder_names.len() + self.folder_names_open.len();
        if mappings > MAX_ICON_MAPPINGS {
            return Err(format!("icon_theme: more than {MAX_ICON_MAPPINGS} mappings"));
        }
        for f in self.files() {
            let safe = !f.contains("..")
                && !f.starts_with(['/', '\\'])
                && !f.contains(':')
                && (f.ends_with(".svg") || f.ends_with(".png"));
            if !safe {
                return Err(format!("icon_theme: \"{f}\" must be a relative .svg or .png path in the plugin"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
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
    #[serde(default)]
    pub settings: Vec<SettingSpec>,
    #[serde(default)]
    pub language_servers: Vec<LanguageServerSpec>,
    #[serde(default)]
    pub formatters: Vec<FormatterSpec>,
    #[serde(default)]
    pub icon_theme: Option<IconThemeSpec>,
    #[serde(default)]
    pub snippets: Vec<SnippetSpec>,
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
            if let Some(host) = p.strip_prefix("net:")
                && !valid_net_pattern(host)
            {
                return Err(format!(
                    "\"{p}\": name a host, such as net:api.example.com or net:*.example.com (no scheme, port or path)"
                ));
            }
        }
        if let Some(entry) = &self.entry
            && (!entry.ends_with(".wasm") || entry.contains("..") || entry.starts_with(['/', '\\']))
        {
            return Err(format!("invalid entry \"{entry}\""));
        }
        if self.settings.len() > MAX_SETTINGS {
            return Err(format!("too many settings (at most {MAX_SETTINGS})"));
        }
        for (i, s) in self.settings.iter().enumerate() {
            s.validate()?;
            if self.settings[..i].iter().any(|o| o.key == s.key) {
                return Err(format!("setting {} is declared twice", s.key));
            }
        }
        if let Some(theme) = &self.icon_theme {
            theme.validate()?;
        }
        if self.snippets.len() > MAX_SNIPPET_FILES {
            return Err(format!("too many snippet files (at most {MAX_SNIPPET_FILES})"));
        }
        for s in &self.snippets {
            let p = &s.path;
            if !p.ends_with(".json") || p.contains("..") || p.starts_with(['/', '\\']) || p.contains(':') {
                return Err(format!("snippets: \"{p}\" must be a relative .json path in the plugin"));
            }
            if s.languages.is_empty() {
                return Err(format!("snippets: {p} names no languages"));
            }
        }
        // Every program a plugin brings must be a bare name it asked to run.
        let programs = self
            .language_servers
            .iter()
            .map(|s| (&s.name, &s.command, &s.languages))
            .chain(self.formatters.iter().map(|f| (&f.name, &f.command, &f.languages)));
        for (name, command, languages) in programs {
            let bare = !command.is_empty()
                && command.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && !command.starts_with('.');
            if !bare {
                return Err(format!("{name}: command \"{command}\" must be a program name, not a path"));
            }
            if !self.permissions.iter().any(|p| p.strip_prefix("process:") == Some(command.as_str())) {
                return Err(format!("{name} runs {command}, so the plugin needs the permission \"process:{command}\""));
            }
            if name.trim().is_empty() || languages.is_empty() {
                return Err(format!("{command}: a name and at least one language are required"));
            }
        }
        Ok(())
    }

    /// The plugin's settings as it sees them: declared defaults, then the user's values.
    pub fn config(
        &self,
        user: impl IntoIterator<Item = (String, String)>,
    ) -> std::collections::BTreeMap<String, String> {
        let mut config: std::collections::BTreeMap<String, String> =
            self.settings.iter().map(|s| (s.key.clone(), s.default_value().as_text())).collect();
        config.extend(user);
        config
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
                "ui.panel" => "Show a panel in the sidebar".to_string(),
                "ui.modal" => "Show dialogs".to_string(),
                "ipc:discord" => "Talk to the Discord app on this computer".to_string(),
                "secrets" => "Store secrets in the system keychain".to_string(),
                "terminal.run" => "Run commands in a terminal".to_string(),
                other => match other.split_once(':') {
                    Some(("net", "*")) => "Connect to any website".to_string(),
                    Some(("net", host)) => match host.strip_prefix("*.") {
                        Some(domain) => format!("Connect to {domain} and its subdomains"),
                        None => format!("Connect to {host}"),
                    },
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
    fn icon_themes_use_files_inside_the_plugin() {
        let theme = "[icon_theme]\nname = \"Icons\"\nfile = \"icons/file.svg\"\n[icon_theme.extensions]\nrs = \"icons/rust.svg\"\n\"d.ts\" = \"icons/dts.png\"\n";
        let m = Manifest::parse(&format!("{GOOD}\n{theme}")).unwrap();
        let files: Vec<&str> = m.icon_theme.as_ref().unwrap().files().into_iter().collect();
        assert_eq!(files, ["icons/dts.png", "icons/file.svg", "icons/rust.svg"]);
        for bad in ["../x.svg", "/etc/x.svg", "C:/x.svg", "icons/x.exe"] {
            let t = format!("[icon_theme]\nname = \"I\"\nfile = \"{bad}\"\n");
            assert!(Manifest::parse(&format!("{GOOD}\n{t}")).unwrap_err().contains("relative"), "{bad}");
        }
    }

    #[test]
    fn icon_themes_as_large_as_material_load_but_huge_ones_are_refused() {
        let theme = |n: usize| {
            let mut t = String::from("[icon_theme]\nname = \"Big\"\n[icon_theme.file_names]\n");
            for i in 0..n {
                t.push_str(&format!("\"f{i}\" = \"i.svg\"\n"));
            }
            format!("{GOOD}\n{t}")
        };
        assert!(Manifest::parse(&theme(13_000)).is_ok(), "Material Icon Theme has about 13 000 mappings");
        assert!(Manifest::parse(&theme(MAX_ICON_MAPPINGS + 1)).unwrap_err().contains("mappings"));
    }

    #[test]
    fn snippet_files_are_relative_json() {
        let ok = "[[snippets]]\nlanguages = [\"javascript\", \"typescript\"]\npath = \"snippets/js.json\"\n";
        let m = Manifest::parse(&format!("{GOOD}\n{ok}")).unwrap();
        assert_eq!(m.snippets[0].languages, ["javascript", "typescript"]);
        for bad in ["../x.json", "/x.json", "C:/x.json", "snippets/x.txt"] {
            let t = format!("[[snippets]]\nlanguages = [\"js\"]\npath = \"{bad}\"\n");
            assert!(Manifest::parse(&format!("{GOOD}\n{t}")).unwrap_err().contains("relative"), "{bad}");
        }
        let none = "[[snippets]]\nlanguages = []\npath = \"a.json\"\n";
        assert!(Manifest::parse(&format!("{GOOD}\n{none}")).unwrap_err().contains("no languages"));
    }

    #[test]
    fn programs_need_a_process_permission() {
        let base = GOOD.replace(
            "permissions = [\"workspace.read\", \"net:api.example.com\"]",
            "permissions = [\"process:eslint-ls\"]",
        );
        let server = "[[language_servers]]\nname = \"ESLint\"\ncommand = \"eslint-ls\"\nargs = [\"--stdio\"]\nlanguages = [\"javascript\"]\nadditional = true\n[language_servers.configuration]\nvalidate = \"on\"\n";
        let m = Manifest::parse(&format!("{base}\n{server}")).unwrap();
        assert_eq!(m.language_servers[0].configuration.as_ref().unwrap()["validate"].as_str(), Some("on"));
        assert!(m.language_servers[0].additional);

        let other = "[[formatters]]\nname = \"P\"\ncommand = \"prettier\"\nlanguages = [\"css\"]\n";
        let e = Manifest::parse(&format!("{base}\n{other}")).unwrap_err();
        assert!(e.contains("process:prettier"), "{e}");
        let path = "[[formatters]]\nname = \"P\"\ncommand = \"../evil\"\nlanguages = [\"css\"]\n";
        assert!(Manifest::parse(&format!("{base}\n{path}")).unwrap_err().contains("not a path"));
    }

    #[test]
    fn settings_are_checked_and_defaults_apply() {
        let with = |settings: &str| Manifest::parse(&format!("{GOOD}\n{settings}"));
        let m = with(
            r#"
[[settings]]
key = "client_id"
type = "string"
title = "Application ID"
[[settings]]
key = "show_file_name"
type = "boolean"
title = "Show file name"
default = true
[[settings]]
key = "mode"
type = "choice"
title = "Mode"
options = ["fast", "slow"]
"#,
        )
        .unwrap();
        assert_eq!(m.settings.len(), 3);
        let config = m.config([("client_id".to_string(), "42".to_string())]);
        assert_eq!(config["client_id"], "42", "the user's value wins");
        assert_eq!(config["show_file_name"], "true", "declared default");
        assert_eq!(config["mode"], "fast", "a choice defaults to its first option");

        let bad = [
            ("key = \"Bad Key\"\ntype = \"string\"\ntitle = \"x\"", "invalid setting key"),
            ("key = \"a\"\ntype = \"boolean\"\ntitle = \"x\"\ndefault = \"yes\"", "default doesn't match"),
            ("key = \"a\"\ntype = \"choice\"\ntitle = \"x\"", "options"),
            (
                "key = \"a\"\ntype = \"choice\"\ntitle = \"x\"\noptions = [\"b\"]\ndefault = \"c\"",
                "default doesn't match",
            ),
            ("key = \"a\"\ntype = \"string\"\ntitle = \"\"", "title"),
            ("key = \"a\"\ntype = \"number\"\ntitle = \"x\"", "unknown variant"),
        ];
        for (body, error) in bad {
            let e = with(&format!("[[settings]]\n{body}")).unwrap_err();
            assert!(e.contains(error), "{body}: {e}");
        }
        let twice = "[[settings]]\nkey = \"a\"\ntype = \"string\"\ntitle = \"x\"\n".repeat(2);
        assert!(with(&twice).unwrap_err().contains("twice"));
    }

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
