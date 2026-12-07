//! Typed, layered settings.
//!
//! Layers are merged in order — built-in defaults, user file, workspace file —
//! with later layers overriding individual keys (tables merge deeply). A broken
//! layer never breaks the editor: its error is reported and it's skipped.

pub mod editorconfig;
pub mod keybindings;
pub mod vscode;
pub mod vscode_keys;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use toml::Table;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EditorSettings {
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub line_numbers: bool,
    pub highlight_current_line: bool,
    pub cursor_blink: bool,
    /// Glide the caret to its new position when it moves (not while typing).
    pub smooth_caret: bool,
    /// Highlight other occurrences of the word or selection under the cursor.
    pub occurrence_highlight: bool,
    /// Show who last changed the cursor's line (git blame) after its end.
    pub inline_blame: bool,
    pub word_wrap: bool,
    pub minimap: bool,
    /// Format the document (plugin formatter or language server) before saving.
    pub format_on_save: bool,
    /// Colour bracket pairs by nesting depth (files with a grammar).
    pub bracket_colors: bool,
    /// Show each line's most severe problem after the end of the line.
    pub inline_diagnostics: bool,
    /// Colour code by what the language server knows (a parameter, a
    /// constant, a macro…) on top of the grammar's highlighting.
    pub semantic_highlighting: bool,
    /// Show the language server's inline hints (parameter names, inferred types).
    pub inlay_hints: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            font_family: default_mono_font().into(),
            font_size: 14.0,
            line_height: 1.5,
            tab_size: 4,
            insert_spaces: true,
            line_numbers: true,
            highlight_current_line: true,
            cursor_blink: true,
            smooth_caret: true,
            occurrence_highlight: true,
            inline_blame: true,
            word_wrap: false,
            minimap: true,
            format_on_save: false,
            bracket_colors: true,
            inline_diagnostics: true,
            semantic_highlighting: true,
            inlay_hints: true,
        }
    }
}

fn default_mono_font() -> &'static str {
    if cfg!(target_os = "windows") {
        "Cascadia Code"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "DejaVu Sans Mono"
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkbenchSettings {
    pub theme: String,
    /// "auto" follows the operating system's display language; otherwise a
    /// language code such as "pl", "de" or "pt-BR".
    pub language: String,
    pub ui_font_size: f32,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    /// A plugin's file icon theme (its plugin id); empty for the built-in icons.
    pub icon_theme: String,
}

impl Default for WorkbenchSettings {
    fn default() -> Self {
        Self {
            theme: "Ember Dark".into(),
            language: "auto".into(),
            ui_font_size: 13.0,
            sidebar_visible: true,
            sidebar_width: 260.0,
            icon_theme: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesSettings {
    /// Glob patterns hidden from the explorer and quick open.
    pub exclude: Vec<String>,
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: bool,
}

impl Default for FilesSettings {
    fn default() -> Self {
        Self {
            exclude: vec!["**/.git".into(), "**/.DS_Store".into(), "**/Thumbs.db".into()],
            trim_trailing_whitespace: false,
            insert_final_newline: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Preview,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdateSettings {
    pub channel: UpdateChannel,
    pub auto_download: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { channel: UpdateChannel::Stable, auto_download: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalSettings {
    /// Profile name ("PowerShell", "Command Prompt", "Git Bash", "WSL", "bash"…)
    /// or a path to a shell executable. Empty = the platform default.
    pub shell: String,
    pub font_size: f32,
    /// Lines kept for scrolling back.
    pub scrollback: usize,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self { shell: String::new(), font_size: 13.0, scrollback: 10_000 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetrySettings {
    /// Off by default. Nothing is sent unless the user opts in.
    pub crash_reports: bool,
    pub usage_data: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub editor: EditorSettings,
    pub workbench: WorkbenchSettings,
    pub files: FilesSettings,
    pub update: UpdateSettings,
    pub terminal: TerminalSettings,
    /// Each plugin's own settings, by plugin id: `[plugins."ember.discord-presence"]`.
    pub plugins: std::collections::BTreeMap<String, toml::Table>,
    pub telemetry: TelemetrySettings,
    /// Language servers by name: `[lsp.rust-analyzer]` changes a known one,
    /// a new name with `command` and `languages` adds one.
    pub lsp: std::collections::BTreeMap<String, LspServerSettings>,
    /// Chat with an AI provider using your own API key (`[ai]`).
    pub ai: AiSettings,
}

/// `[ai]`: the provider the AI chat uses, and each provider's model and address.
/// API keys are never kept here: they live in the system's credential store.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiSettings {
    /// `anthropic`, `openai`, `gemini`, `openrouter` or `ollama` (empty: not chosen yet).
    pub provider: String,
    /// Sent at the start of every chat (empty: none).
    pub system_prompt: String,
    pub anthropic: AiProviderSettings,
    pub openai: AiProviderSettings,
    pub gemini: AiProviderSettings,
    pub openrouter: AiProviderSettings,
    pub ollama: AiProviderSettings,
}

/// One provider's settings (`[ai.<provider>]`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiProviderSettings {
    /// The model to use (empty: the provider's default, if it has one).
    pub model: String,
    /// Another address for the API, such as a proxy or Ollama on another port
    /// (empty: the provider's usual one).
    pub base_url: String,
}

impl AiSettings {
    /// The settings of the provider with this id, if it is one.
    pub fn provider_settings(&self, id: &str) -> Option<&AiProviderSettings> {
        match id {
            "anthropic" => Some(&self.anthropic),
            "openai" => Some(&self.openai),
            "gemini" => Some(&self.gemini),
            "openrouter" => Some(&self.openrouter),
            "ollama" => Some(&self.ollama),
            _ => None,
        }
    }
}

/// One language server's settings (`[lsp."<name>"]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LspServerSettings {
    /// False: never start this server.
    pub enabled: bool,
    /// The program (a name on PATH or a full path) and its arguments.
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    /// Language ids it serves (needed for a new server).
    pub languages: Option<Vec<String>>,
    /// Answers to the server's `workspace/configuration` requests, merged
    /// over the defaults (e.g. `[lsp.rust-analyzer.settings.rust-analyzer]`).
    pub settings: Option<toml::Table>,
    /// Sent once at startup as `initializationOptions`.
    pub initialization_options: Option<toml::Table>,
}

impl Default for LspServerSettings {
    fn default() -> Self {
        Self { enabled: true, command: None, args: None, languages: None, settings: None, initialization_options: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    User,
    Workspace,
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("{layer:?} settings ({path}): {message}")]
    Invalid { layer: Layer, path: PathBuf, message: String },
    #[error("{layer:?} settings ({path}): {source}")]
    Io { layer: Layer, path: PathBuf, source: std::io::Error },
}

/// Deep-merges `overlay` into `base`: tables merge key by key, everything else replaces.
pub fn merge(base: &mut Table, overlay: Table) {
    for (key, value) in overlay {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            (_, v) => {
                base.insert(key, v);
            }
        }
    }
}

/// Resolves settings from layers given as `(layer, path, text)`.
/// Invalid layers are skipped and reported; the result is always usable.
pub fn resolve(layers: &[(Layer, &Path, &str)]) -> (Settings, Vec<SettingsError>) {
    let mut table = Table::try_from(Settings::default()).expect("defaults serialize");
    let mut errors = Vec::new();
    for (layer, path, text) in layers {
        let parsed: Table = match toml::from_str(text) {
            Ok(t) => t,
            Err(e) => {
                errors.push(SettingsError::Invalid { layer: *layer, path: path.to_path_buf(), message: e.to_string() });
                continue;
            }
        };
        let mut candidate = table.clone();
        merge(&mut candidate, parsed);
        // Validate this layer in isolation so one bad key can't poison the others.
        match candidate.clone().try_into::<Settings>() {
            Ok(_) => table = candidate,
            Err(e) => {
                errors.push(SettingsError::Invalid { layer: *layer, path: path.to_path_buf(), message: e.to_string() })
            }
        }
    }
    let settings = table.try_into().unwrap_or_default();
    (settings, errors)
}

/// Reads and resolves the user and (optional) workspace settings files.
/// Missing files are not errors.
pub fn load(user_file: &Path, workspace_file: Option<&Path>) -> (Settings, Vec<SettingsError>) {
    let mut texts = Vec::new();
    let mut errors = Vec::new();
    let candidates = std::iter::once((Layer::User, user_file)).chain(workspace_file.map(|p| (Layer::Workspace, p)));
    for (layer, path) in candidates {
        match std::fs::read_to_string(path) {
            Ok(text) => texts.push((layer, path, text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => errors.push(SettingsError::Io { layer, path: path.to_path_buf(), source }),
        }
    }
    let layers: Vec<(Layer, &Path, &str)> = texts.iter().map(|(l, p, t)| (*l, *p, t.as_str())).collect();
    let (settings, mut layer_errors) = resolve(&layers);
    errors.append(&mut layer_errors);
    (settings, errors)
}

/// Platform config directory for Ember Code (`%APPDATA%\Ember Code` on Windows).
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    base.map(|b| {
        b.join(if cfg!(any(target_os = "windows", target_os = "macos")) { "Ember Code" } else { "ember-code" })
    })
}

/// Per-user data that isn't configuration (downloads, caches, update state):
/// `%LOCALAPPDATA%\Ember Code`, `~/Library/Application Support/Ember Code`,
/// or `$XDG_DATA_HOME/ember-code` (default `~/.local/share/ember-code`).
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.map(|b| {
        b.join(if cfg!(any(target_os = "windows", target_os = "macos")) { "Ember Code" } else { "ember-code" })
    })
}

/// Sets one key (e.g. `["workbench", "theme"]`) in a settings file, keeping
/// the user's comments and formatting. Creates the file and parent
/// directories if needed. Refuses to touch a file that doesn't parse.
pub fn set_value(path: &Path, key: &[&str], value: impl Into<toml_edit::Value>) -> Result<(), SettingsError> {
    let (last, tables) = key.split_last().expect("key must not be empty");
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(source) => return Err(SettingsError::Io { layer: Layer::User, path: path.to_path_buf(), source }),
    };
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| SettingsError::Invalid {
        layer: Layer::User,
        path: path.to_path_buf(),
        message: e.to_string(),
    })?;
    let mut table = doc.as_table_mut();
    for name in tables {
        // New parent tables stay implicit: `[plugins."a.b"]`, not an empty `[plugins]` too.
        let entry = table.entry(name).or_insert_with(|| {
            let mut t = toml_edit::Table::new();
            t.set_implicit(true);
            toml_edit::Item::Table(t)
        });
        table = entry.as_table_mut().ok_or_else(|| SettingsError::Invalid {
            layer: Layer::User,
            path: path.to_path_buf(),
            message: format!("`{name}` is not a table"),
        })?;
    }
    table[last] = toml_edit::value(value);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|source| SettingsError::Io {
            layer: Layer::User,
            path: path.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(path, doc.to_string()).map_err(|source| SettingsError::Io {
        layer: Layer::User,
        path: path.to_path_buf(),
        source,
    })
}

/// `<workspace>/.ember/settings.toml`
pub fn workspace_settings_path(root: &Path) -> PathBuf {
    root.join(".ember").join("settings.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn defaults_when_no_layers() {
        let (s, errs) = resolve(&[]);
        assert_eq!(s, Settings::default());
        assert!(errs.is_empty());
        assert!(!s.telemetry.crash_reports, "telemetry must default to off");
    }

    #[test]
    fn workspace_overrides_user_per_key() {
        let user = "[editor]\nfont_size = 16\ntab_size = 2\n";
        let ws = "[editor]\ntab_size = 8\n";
        let (u, w) = (p("user.toml"), p("ws.toml"));
        let (s, errs) = resolve(&[(Layer::User, &u, user), (Layer::Workspace, &w, ws)]);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(s.editor.font_size, 16.0);
        assert_eq!(s.editor.tab_size, 8);
        assert!(s.editor.insert_spaces);
    }

    #[test]
    fn ai_settings_name_a_provider_and_its_model_but_never_a_key() {
        let user = "[ai]
provider = \"openai\"
[ai.openai]
model = \"m1\"
[ai.ollama]
base_url = \"http://localhost:9999/v1\"
";
        let u = p("user.toml");
        let (s, errs) = resolve(&[(Layer::User, &u, user)]);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(s.ai.provider, "openai");
        assert_eq!(s.ai.provider_settings("openai").unwrap().model, "m1");
        assert_eq!(s.ai.provider_settings("ollama").unwrap().base_url, "http://localhost:9999/v1");
        assert!(s.ai.provider_settings("nope").is_none());

        // A key in the settings file is refused: keys belong in the credential store.
        let (_, errs) = resolve(&[(
            Layer::User,
            &u,
            "[ai.openai]
api_key = \"sk-1\"
",
        )]);
        assert_eq!(errs.len(), 1, "{errs:?}");
    }

    #[test]
    fn language_server_settings_layer_per_server() {
        let user = "[lsp.rust-analyzer]
args = [\"--x\"]
[lsp.rust-analyzer.settings.rust-analyzer]
checkOnSave = false
";
        let ws = "[lsp.rust-analyzer]
enabled = false
[lsp.my-php]
command = \"intelephense\"
languages = [\"php\"]
";
        let (s, errs) = resolve(&[(Layer::User, &p("u.toml"), user), (Layer::Workspace, &p("w.toml"), ws)]);
        assert!(errs.is_empty(), "{errs:?}");
        let ra = &s.lsp["rust-analyzer"];
        assert!(!ra.enabled, "the folder switches it off");
        assert_eq!(ra.args.as_deref(), Some(&["--x".to_string()][..]), "the user's arguments are kept");
        assert_eq!(ra.settings.as_ref().unwrap()["rust-analyzer"]["checkOnSave"].as_bool(), Some(false));
        let php = &s.lsp["my-php"];
        assert!(php.enabled, "on unless switched off");
        assert_eq!(php.command.as_deref(), Some("intelephense"));
        // A misspelt key is reported, not silently ignored.
        let (_, errs) = resolve(&[(
            Layer::User,
            &p("u.toml"),
            "[lsp.x]
comand = \"y\"
",
        )]);
        assert_eq!(errs.len(), 1);
    }

    #[test]
    fn broken_layer_is_skipped_and_reported() {
        let user = "[workbench]\ntheme = \"Ember Light\"\n";
        let ws = "[editor]\ntab_size = \"wide\"\n";
        let ws_typo = "[editr]\nx = 1\n";
        let syntax = "[editor\n";
        let (u, w) = (p("u"), p("w"));
        let (s, errs) = resolve(&[
            (Layer::User, &u, user),
            (Layer::Workspace, &w, ws),
            (Layer::Workspace, &w, ws_typo),
            (Layer::Workspace, &w, syntax),
        ]);
        assert_eq!(s.workbench.theme, "Ember Light");
        assert_eq!(s.editor.tab_size, 4);
        assert_eq!(errs.len(), 3);
    }

    #[test]
    fn set_value_preserves_comments_and_creates_tables() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("settings.toml");
        set_value(&file, &["workbench", "theme"], "Ember Light").unwrap();
        std::fs::write(
            &file,
            "# my settings\n[editor] # editor stuff\ntab_size = 2\n\n[workbench]\ntheme = \"Ember Light\"\n",
        )
        .unwrap();
        set_value(&file, &["workbench", "theme"], "Ember Midnight").unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# my settings") && text.contains("# editor stuff"), "{text}");
        let (s, errs) = load(&file, None);
        assert!(errs.is_empty());
        assert_eq!(s.workbench.theme, "Ember Midnight");
        assert_eq!(s.editor.tab_size, 2);
    }

    #[test]
    fn load_reads_files_and_ignores_missing() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("settings.toml");
        std::fs::write(&user, "[update]\nchannel = \"preview\"\n").unwrap();
        let (s, errs) = load(&user, Some(&dir.path().join("missing.toml")));
        assert!(errs.is_empty());
        assert_eq!(s.update.channel, UpdateChannel::Preview);
    }
}
