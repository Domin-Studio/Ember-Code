//! User keyboard shortcuts, kept in `keybindings.toml` next to `settings.toml`:
//!
//! ```toml
//! [[binding]]
//! command = "workspace::SplitEditorRight"
//! keys = "ctrl-shift-d"
//! ```
//!
//! The entries for a command replace its default shortcuts. An entry with
//! empty `keys` leaves the command without a shortcut.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Layer, SettingsError};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserBinding {
    /// The command's action name, e.g. `workspace::SplitEditorRight`.
    pub command: String,
    /// Keystrokes such as `ctrl-k ctrl-t`; empty for none.
    #[serde(default)]
    pub keys: String,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    binding: Vec<UserBinding>,
}

const HEADER: &str = "# Ember Code keyboard shortcuts. The entries for a command replace its default keys;\n\
# `keys = \"\"` removes them. Edit here or in Preferences: Keyboard Shortcuts.\n";

/// `keybindings.toml` in the user configuration folder.
pub fn keybindings_path() -> Option<PathBuf> {
    crate::config_dir().map(|d| d.join("keybindings.toml"))
}

/// The user's shortcuts (none when the file does not exist).
pub fn load(path: &Path) -> Result<Vec<UserBinding>, SettingsError> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(SettingsError::Io { layer: Layer::User, path: path.to_path_buf(), source }),
    };
    toml::from_str::<File>(&text).map(|f| f.binding).map_err(|e| SettingsError::Invalid {
        layer: Layer::User,
        path: path.to_path_buf(),
        message: e.to_string(),
    })
}

/// Replaces `command`'s entries with `keys` (an empty list resets it to the
/// defaults; `[""]` removes its shortcut). Comments and other entries stay.
pub fn set_command(path: &Path, command: &str, keys: &[String]) -> Result<(), SettingsError> {
    let invalid = |message: String| SettingsError::Invalid { layer: Layer::User, path: path.to_path_buf(), message };
    let (text, new) = match std::fs::read_to_string(path) {
        Ok(t) => (t, false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), true),
        Err(source) => return Err(SettingsError::Io { layer: Layer::User, path: path.to_path_buf(), source }),
    };
    // The comment block at the top belongs to the file, not to the first entry.
    let lead_len: usize = text
        .split_inclusive('\n')
        .take_while(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
        .map(str::len)
        .sum();
    let (lead, rest) = text.split_at(lead_len);
    let mut doc: toml_edit::DocumentMut = rest.parse().map_err(|e: toml_edit::TomlError| invalid(e.to_string()))?;
    if !doc.contains_key("binding") {
        doc.insert("binding", toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new()));
    }
    let list = doc["binding"]
        .as_array_of_tables_mut()
        .ok_or_else(|| invalid("`binding` must be [[binding]] tables".into()))?;
    list.retain(|t| t.get("command").and_then(|c| c.as_str()) != Some(command));
    for k in keys {
        let mut t = toml_edit::Table::new();
        t["command"] = toml_edit::value(command);
        t["keys"] = toml_edit::value(k.as_str());
        list.push(t);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|source| SettingsError::Io {
            layer: Layer::User,
            path: path.to_path_buf(),
            source,
        })?;
    }
    let lead = if new { format!("{HEADER}\n") } else { lead.to_string() };
    let out = format!("{lead}{doc}");
    std::fs::write(path, out).map_err(|source| SettingsError::Io {
        layer: Layer::User,
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_reset_and_remove_shortcuts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keybindings.toml");
        assert!(load(&path).unwrap().is_empty(), "no file: no user shortcuts");

        set_command(&path, "workspace::SplitEditorRight", &["ctrl-shift-d".into()]).unwrap();
        set_command(&path, "workspace::QuickOpen", &["ctrl-e".into(), "ctrl-k ctrl-p".into()]).unwrap();
        set_command(&path, "workspace::ToggleSidebar", &[String::new()]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Ember Code keyboard shortcuts"), "{text}");
        let b = |c: &str, k: &str| UserBinding { command: c.into(), keys: k.into() };
        assert_eq!(
            load(&path).unwrap(),
            [
                b("workspace::SplitEditorRight", "ctrl-shift-d"),
                b("workspace::QuickOpen", "ctrl-e"),
                b("workspace::QuickOpen", "ctrl-k ctrl-p"),
                b("workspace::ToggleSidebar", ""),
            ]
        );

        // Changing a command replaces its entries; an empty list resets it.
        set_command(&path, "workspace::QuickOpen", &["ctrl-alt-p".into()]).unwrap();
        set_command(&path, "workspace::SplitEditorRight", &[]).unwrap();
        assert_eq!(load(&path).unwrap(), [b("workspace::ToggleSidebar", ""), b("workspace::QuickOpen", "ctrl-alt-p")]);
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("# Ember Code"), "comments stay");
    }

    #[test]
    fn broken_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keybindings.toml");
        std::fs::write(&path, "[[binding]]\ncommand = 1\n").unwrap();
        assert!(load(&path).is_err());
    }
}
