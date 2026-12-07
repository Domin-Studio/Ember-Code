//! Importing a VS Code user `settings.json`: the settings Ember has an
//! equivalent for are translated; everything else is listed as skipped.

use std::path::PathBuf;

use serde_json::Value as Json;

/// One translated setting: Ember's key path, its value, and the VS Code key it came from.
#[derive(Clone, Debug)]
pub struct Imported {
    pub key: Vec<&'static str>,
    pub value: toml_edit::Value,
    pub from: String,
}

/// The result of translating a VS Code settings file.
#[derive(Clone, Debug, Default)]
pub struct Import {
    pub settings: Vec<Imported>,
    /// VS Code keys with no Ember equivalent (or a value Ember can't use).
    pub skipped: Vec<String>,
}

/// Where VS Code (and its common builds) keep the user settings, in the order
/// they are tried. Only existing files are returned.
pub fn settings_files() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    let Some(base) = base else { return Vec::new() };
    ["Code", "Code - Insiders", "VSCodium"]
        .iter()
        .map(|app| base.join(app).join("User").join("settings.json"))
        .filter(|p| p.is_file())
        .collect()
}

/// Parses JSON with comments and trailing commas (VS Code's settings format).
pub fn parse_jsonc(text: &str) -> Result<Json, String> {
    serde_json::from_str(&strip_jsonc(text)).map_err(|e| e.to_string())
}

/// Removes `//` and `/* */` comments and commas before `}` or `]`, leaving strings alone.
fn strip_jsonc(text: &str) -> String {
    let chars: Vec<char> = text.trim_start_matches('\u{feff}').chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                out.push(c);
                i += 1;
                while i < chars.len() {
                    out.push(chars[i]);
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        out.push(chars[i + 1]);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    if chars[i - 1] == '"' {
                        break;
                    }
                }
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
            }
            ',' => {
                // A trailing comma: the next meaningful character closes the object or array.
                let mut j = i + 1;
                loop {
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    if chars.get(j) == Some(&'/') && chars.get(j + 1) == Some(&'/') {
                        while j < chars.len() && chars[j] != '\n' {
                            j += 1;
                        }
                    } else if chars.get(j) == Some(&'/') && chars.get(j + 1) == Some(&'*') {
                        j += 2;
                        while j < chars.len() && !(chars[j] == '*' && chars.get(j + 1) == Some(&'/')) {
                            j += 1;
                        }
                        j += 2;
                    } else {
                        break;
                    }
                }
                if !matches!(chars.get(j), Some('}') | Some(']')) {
                    out.push(c);
                }
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Translates VS Code settings to Ember's.
pub fn translate(json: &Json) -> Import {
    let mut import = Import::default();
    let Some(map) = json.as_object() else { return import };
    let font_size = map.get("editor.fontSize").and_then(Json::as_f64).unwrap_or(14.0);
    for (key, value) in map {
        let mapped: Option<(Vec<&'static str>, toml_edit::Value)> = match key.as_str() {
            "editor.fontFamily" => {
                value.as_str().and_then(first_font).map(|f| (vec!["editor", "font_family"], f.into()))
            }
            "editor.fontSize" => positive(value).map(|v| (vec!["editor", "font_size"], v.into())),
            // VS Code: 0 = automatic, below 8 a multiple of the font size, else pixels.
            "editor.lineHeight" => value.as_f64().filter(|v| *v > 0.).map(|v| {
                let factor = if v < 8. { v } else { v / font_size };
                (vec!["editor", "line_height"], ((factor * 100.).round() / 100.).into())
            }),
            "editor.tabSize" => {
                value.as_u64().filter(|v| (1..=16).contains(v)).map(|v| (vec!["editor", "tab_size"], (v as i64).into()))
            }
            "editor.insertSpaces" => value.as_bool().map(|v| (vec!["editor", "insert_spaces"], v.into())),
            "editor.lineNumbers" => value.as_str().map(|v| (vec!["editor", "line_numbers"], (v != "off").into())),
            "editor.renderLineHighlight" => {
                value.as_str().map(|v| (vec!["editor", "highlight_current_line"], (v != "none").into()))
            }
            "editor.cursorBlinking" => value.as_str().map(|v| (vec!["editor", "cursor_blink"], (v != "solid").into())),
            "editor.cursorSmoothCaretAnimation" => {
                value.as_str().map(|v| (vec!["editor", "smooth_caret"], (v != "off").into()))
            }
            "editor.occurrencesHighlight" => match value {
                Json::Bool(b) => Some((vec!["editor", "occurrence_highlight"], (*b).into())),
                Json::String(s) => Some((vec!["editor", "occurrence_highlight"], (s != "off").into())),
                _ => None,
            },
            "editor.wordWrap" => value.as_str().map(|v| (vec!["editor", "word_wrap"], (v != "off").into())),
            "editor.minimap.enabled" => value.as_bool().map(|v| (vec!["editor", "minimap"], v.into())),
            // true / false / "configuredByTheme" (Ember's themes all support it).
            "editor.semanticHighlighting.enabled" => match value {
                Json::Bool(b) => Some((vec!["editor", "semantic_highlighting"], (*b).into())),
                Json::String(_) => Some((vec!["editor", "semantic_highlighting"], true.into())),
                _ => None,
            },
            // on / off / onUnlessPressed / offUnlessPressed (held keys are not supported).
            "editor.inlayHints.enabled" => {
                value.as_str().map(|v| (vec!["editor", "inlay_hints"], v.starts_with("on").into()))
            }
            "editor.formatOnSave" => value.as_bool().map(|v| (vec!["editor", "format_on_save"], v.into())),
            "files.trimTrailingWhitespace" => {
                value.as_bool().map(|v| (vec!["files", "trim_trailing_whitespace"], v.into()))
            }
            "files.insertFinalNewline" => value.as_bool().map(|v| (vec!["files", "insert_final_newline"], v.into())),
            // VS Code maps globs to on/off; the ones switched on are hidden.
            "files.exclude" => value.as_object().map(|globs| {
                let list: toml_edit::Array =
                    globs.iter().filter(|(_, on)| on.as_bool() == Some(true)).map(|(g, _)| g.as_str()).collect();
                (vec!["files", "exclude"], toml_edit::Value::Array(list))
            }),
            "workbench.colorTheme" => value.as_str().and_then(theme).map(|t| (vec!["workbench", "theme"], t.into())),
            "terminal.integrated.fontSize" => positive(value).map(|v| (vec!["terminal", "font_size"], v.into())),
            "terminal.integrated.scrollback" => value
                .as_u64()
                .filter(|v| *v > 0)
                .map(|v| (vec!["terminal", "scrollback"], (v.min(1_000_000) as i64).into())),
            "terminal.integrated.defaultProfile.windows" if cfg!(target_os = "windows") => {
                value.as_str().map(|v| (vec!["terminal", "shell"], v.into()))
            }
            "terminal.integrated.defaultProfile.linux" if cfg!(target_os = "linux") => {
                value.as_str().map(|v| (vec!["terminal", "shell"], v.into()))
            }
            "terminal.integrated.defaultProfile.osx" if cfg!(target_os = "macos") => {
                value.as_str().map(|v| (vec!["terminal", "shell"], v.into()))
            }
            // Only ever turns sharing off: importing must not opt anyone in.
            "telemetry.telemetryLevel" if value.as_str() == Some("off") => {
                Some((vec!["telemetry", "usage_data"], false.into()))
            }
            _ => None,
        };
        match mapped {
            Some((key_path, v)) => import.settings.push(Imported { key: key_path, value: v, from: key.clone() }),
            None => import.skipped.push(key.clone()),
        }
    }
    import.skipped.sort();
    import
}

fn positive(v: &Json) -> Option<f64> {
    v.as_f64().filter(|v| *v > 0. && *v < 200.)
}

/// The first family of a CSS-style font list: `"'Fira Code', Consolas, monospace"` → `Fira Code`.
fn first_font(list: &str) -> Option<String> {
    let first = list.split(',').next()?.trim().trim_matches(|c| c == '\'' || c == '"').trim();
    (!first.is_empty() && first != "monospace").then(|| first.to_string())
}

/// VS Code's built-in themes map to Ember's; other themes have no equivalent.
fn theme(name: &str) -> Option<&'static str> {
    match name {
        "Default Dark+" | "Default Dark Modern" | "Dark+" | "Dark Modern" | "Visual Studio Dark" => Some("Ember Dark"),
        "Default Light+" | "Default Light Modern" | "Light+" | "Light Modern" | "Visual Studio Light" => {
            Some("Ember Light")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonc_comments_and_trailing_commas() {
        let text = r#"{
            // a comment
            "a": "x // not a comment", /* block */
            "b": [1, 2,],
            "c": "quote \" and /* not a comment */",
            "d": { "e": true, }, // done
        }"#;
        let v = parse_jsonc(text).unwrap();
        assert_eq!(v["a"], "x // not a comment");
        assert_eq!(v["b"], serde_json::json!([1, 2]));
        assert_eq!(v["c"], "quote \" and /* not a comment */");
        assert_eq!(v["d"]["e"], true);
        assert!(parse_jsonc("\u{feff}{}").is_ok(), "byte order mark");
    }

    fn get<'a>(import: &'a Import, key: &[&str]) -> Option<&'a toml_edit::Value> {
        import.settings.iter().find(|s| s.key == key).map(|s| &s.value)
    }

    #[test]
    fn translates_known_settings_and_lists_the_rest() {
        let json = parse_jsonc(
            r#"{
            "editor.fontFamily": "'Fira Code', Consolas, monospace",
            "editor.fontSize": 16,
            "editor.lineHeight": 24,
            "editor.tabSize": 2,
            "editor.wordWrap": "on",
            "editor.minimap.enabled": false,
            "editor.semanticHighlighting.enabled": false,
            "editor.inlayHints.enabled": "offUnlessPressed",
            "editor.lineNumbers": "relative",
            "editor.cursorBlinking": "solid",
            "files.exclude": { "**/node_modules": true, "**/dist": false },
            "workbench.colorTheme": "Default Light Modern",
            "terminal.integrated.fontSize": 13,
            "telemetry.telemetryLevel": "all",
            "gitlens.codeLens.enabled": false,
            "[rust]": { "editor.tabSize": 4 }
        }"#,
        )
        .unwrap();
        let import = translate(&json);
        assert_eq!(get(&import, &["editor", "font_family"]).unwrap().as_str(), Some("Fira Code"));
        assert_eq!(get(&import, &["editor", "font_size"]).unwrap().as_float(), Some(16.));
        assert_eq!(get(&import, &["editor", "line_height"]).unwrap().as_float(), Some(1.5), "24px at 16px");
        assert_eq!(get(&import, &["editor", "tab_size"]).unwrap().as_integer(), Some(2));
        assert_eq!(get(&import, &["editor", "word_wrap"]).unwrap().as_bool(), Some(true));
        assert_eq!(get(&import, &["editor", "minimap"]).unwrap().as_bool(), Some(false));
        assert_eq!(get(&import, &["editor", "semantic_highlighting"]).unwrap().as_bool(), Some(false));
        assert_eq!(get(&import, &["editor", "inlay_hints"]).unwrap().as_bool(), Some(false));
        assert_eq!(get(&import, &["editor", "line_numbers"]).unwrap().as_bool(), Some(true));
        assert_eq!(get(&import, &["editor", "cursor_blink"]).unwrap().as_bool(), Some(false));
        let exclude = get(&import, &["files", "exclude"]).unwrap().as_array().unwrap();
        assert_eq!(exclude.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>(), ["**/node_modules"]);
        assert_eq!(get(&import, &["workbench", "theme"]).unwrap().as_str(), Some("Ember Light"));
        assert_eq!(get(&import, &["terminal", "font_size"]).unwrap().as_float(), Some(13.));
        // Telemetry is never switched on by an import.
        assert!(get(&import, &["telemetry", "usage_data"]).is_none());
        assert_eq!(import.skipped, ["[rust]", "gitlens.codeLens.enabled", "telemetry.telemetryLevel"]);
    }

    #[test]
    fn imported_values_load_as_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        let json = parse_jsonc(
            r#"{"editor.fontSize": 15, "editor.tabSize": 2, "files.exclude": {"**/target": true},
                "telemetry.telemetryLevel": "off", "editor.lineHeight": 1.8}"#,
        )
        .unwrap();
        for s in translate(&json).settings {
            crate::set_value(&file, &s.key, s.value).unwrap();
        }
        let (settings, errors) = crate::load(&file, None);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(settings.editor.font_size, 15.);
        assert_eq!(settings.editor.tab_size, 2);
        assert_eq!(settings.editor.line_height, 1.8);
        assert_eq!(settings.files.exclude, ["**/target"]);
        assert!(!settings.telemetry.usage_data);
    }
}
