//! `ember-plugin import-icons`: turns a VS Code file icon theme (an unpacked
//! extension folder) into an Ember Code plugin with an `[icon_theme]`.
//!
//! What maps: `file`, `folder`, `folderExpanded`, `fileExtensions`,
//! `fileNames`, `folderNames`, `folderNamesExpanded`, with SVG or PNG icons.
//! What doesn't: font icons (`fontCharacter`), `languageIds` (Ember picks
//! icons by name), and the `light` / `highContrast` variants.

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// What was converted and what was left out, for the summary.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub icons_copied: usize,
    pub mappings: usize,
    /// Mappings whose icon is a font glyph or a missing / non-SVG-PNG file.
    pub skipped_icons: usize,
    pub skipped_language_ids: usize,
    pub licence_copied: bool,
}

#[derive(Serialize)]
struct PluginToml {
    manifest_version: u32,
    id: String,
    name: String,
    version: String,
    description: String,
    publisher: String,
    license: String,
    engines: Engines,
    icon_theme: IconTheme,
}

#[derive(Serialize)]
struct Engines {
    ember: String,
    plugin_api: String,
}

#[derive(Serialize, Default)]
struct IconTheme {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_open: Option<String>,
    extensions: BTreeMap<String, String>,
    file_names: BTreeMap<String, String>,
    folder_names: BTreeMap<String, String>,
    folder_names_open: BTreeMap<String, String>,
}

/// Removes `//` and `/* */` comments (VS Code theme files may have them),
/// leaving strings alone.
fn strip_json_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn read_json(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(&strip_json_comments(text)).with_context(|| format!("parsing {}", path.display()))
}

/// Converts the icon theme in the VS Code extension at `ext` (the folder with
/// its `package.json`) into a plugin `id` in `out`, which must not exist.
/// `theme`: the icon theme's id when the extension has several.
pub fn import(ext: &Path, id: &str, out: &Path, theme: Option<&str>) -> Result<Report> {
    let (publisher, _) = id.split_once('.').ok_or_else(|| anyhow!("the id is publisher.name, e.g. acme.icons"))?;
    if out.exists() {
        bail!("{} already exists", out.display());
    }
    let package = read_json(&ext.join("package.json"))?;
    let themes = package["contributes"]["iconThemes"].as_array().cloned().unwrap_or_default();
    let chosen = match theme {
        Some(t) => themes.iter().find(|x| x["id"] == t),
        None => themes.first(),
    }
    .ok_or_else(|| match theme {
        Some(t) => anyhow!("no icon theme with id {t} in {}", ext.join("package.json").display()),
        None => anyhow!("{} contributes no icon theme", ext.join("package.json").display()),
    })?;
    let theme_path = ext.join(chosen["path"].as_str().ok_or_else(|| anyhow!("the icon theme has no path"))?);
    let theme_dir = theme_path.parent().unwrap_or(ext).to_path_buf();
    let json = read_json(&theme_path)?;

    // Icon definition id -> file in the theme's folder (SVG or PNG only).
    let mut sources: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut unusable: BTreeSet<String> = BTreeSet::new();
    for (def, value) in json["iconDefinitions"].as_object().into_iter().flatten() {
        let file = value["iconPath"].as_str().map(|p| theme_dir.join(p));
        match file {
            Some(f) if f.is_file() && matches!(ext_of(&f).as_deref(), Some("svg" | "png")) => {
                sources.insert(def.clone(), f);
            }
            _ => {
                unusable.insert(def.clone());
            }
        }
    }

    let mut report = Report::default();
    let mut used: BTreeMap<String, String> = BTreeMap::new(); // definition id -> path in the plugin
    let mut icon = |def: &Value, report: &mut Report| -> Option<String> {
        let def = def.as_str()?;
        let Some(src) = sources.get(def) else {
            report.skipped_icons += 1;
            return None;
        };
        let n = used.len();
        let rel = used.entry(def.to_string()).or_insert_with(|| {
            let ext = ext_of(src).unwrap_or_default();
            format!("icons/{n}-{}.{ext}", safe_name(def))
        });
        Some(rel.clone())
    };
    let mut map = |key: &str, lower: bool, report: &mut Report| -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (name, def) in json[key].as_object().into_iter().flatten() {
            if let Some(path) = icon(def, report) {
                out.insert(if lower { name.to_lowercase() } else { name.clone() }, path);
            }
        }
        out
    };
    let mut spec = IconTheme {
        name: chosen["label"].as_str().or(chosen["id"].as_str()).unwrap_or(id).chars().take(60).collect(),
        extensions: map("fileExtensions", true, &mut report),
        file_names: map("fileNames", true, &mut report),
        folder_names: map("folderNames", true, &mut report),
        folder_names_open: map("folderNamesExpanded", true, &mut report),
        ..Default::default()
    };
    spec.file = icon(&json["file"], &mut report);
    spec.folder = icon(&json["folder"], &mut report);
    spec.folder_open = icon(&json["folderExpanded"], &mut report);
    report.skipped_language_ids = json["languageIds"].as_object().map_or(0, |m| m.len());
    report.mappings =
        spec.extensions.len() + spec.file_names.len() + spec.folder_names.len() + spec.folder_names_open.len();

    let version = package["version"].as_str().unwrap_or("1.0.0").to_string();
    let license = package["license"].as_str().unwrap_or("UNLICENSED").to_string();
    let source_name = package["displayName"].as_str().or(package["name"].as_str()).unwrap_or("a VS Code extension");
    let manifest = PluginToml {
        manifest_version: 1,
        id: id.to_string(),
        name: spec.name.clone(),
        version,
        description: format!("File icons converted from {source_name}"),
        publisher: publisher.to_string(),
        license,
        engines: Engines { ember: ">=0.1".into(), plugin_api: "0.5".into() },
        icon_theme: spec,
    };
    let text = toml::to_string(&manifest).context("writing plugin.toml")?;
    // The same checks Ember Code runs when it loads the plugin.
    ember_plugin_host::Manifest::parse(&text).map_err(|e| anyhow!("the converted theme is not valid: {e}"))?;

    std::fs::create_dir_all(out.join("icons")).with_context(|| format!("creating {}", out.display()))?;
    for (def, rel) in &used {
        std::fs::copy(&sources[def], out.join(rel)).with_context(|| format!("copying the icon {def}"))?;
    }
    report.icons_copied = used.len();
    std::fs::write(out.join("plugin.toml"), text)?;
    for name in ["LICENSE", "LICENSE.md", "LICENSE.txt", "license", "license.md"] {
        if ext.join(name).is_file() {
            std::fs::copy(ext.join(name), out.join("LICENSE-ICONS"))?;
            report.licence_copied = true;
            break;
        }
    }
    Ok(report)
}

fn ext_of(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase())
}

/// A file-name-safe version of an icon definition id.
fn safe_name(def: &str) -> String {
    let s: String = def.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    s.chars().take(48).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path();
        std::fs::create_dir_all(ext.join("dist/icons")).unwrap();
        std::fs::write(
            ext.join("package.json"),
            r#"{"name": "acme-icons", "displayName": "Acme Icons", "version": "2.3.4", "license": "MIT",
                "contributes": {"iconThemes": [{"id": "acme", "label": "Acme Icons", "path": "./dist/theme.json"}]}}"#,
        )
        .unwrap();
        std::fs::write(
            ext.join("dist/theme.json"),
            r#"{
              // VS Code allows comments here
              "iconDefinitions": {
                "_file": {"iconPath": "./icons/file.svg"},
                "_folder": {"iconPath": "./icons/folder.svg"},
                "_folder_open": {"iconPath": "./icons/folder-open.svg"},
                "_rust": {"iconPath": "./icons/rust.svg"},
                "_png": {"iconPath": "./icons/pic.png"},
                "_font": {"fontCharacter": "\\E001"},
                "_missing": {"iconPath": "./icons/nope.svg"}
              },
              "file": "_file", "folder": "_folder", "folderExpanded": "_folder_open",
              "fileExtensions": {"rs": "_rust", "PNG": "_png", "woff": "_font"},
              "fileNames": {"Cargo.toml": "_rust", "gone.txt": "_missing"},
              "folderNames": {"src": "_folder"},
              "folderNamesExpanded": {"src": "_folder_open"},
              "languageIds": {"rust": "_rust"},
              "light": {"file": "_file"} /* ignored */
            }"#,
        )
        .unwrap();
        for f in ["file.svg", "folder.svg", "folder-open.svg", "rust.svg"] {
            std::fs::write(ext.join("dist/icons").join(f), "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        }
        std::fs::write(ext.join("dist/icons/pic.png"), [0x89, b'P', b'N', b'G']).unwrap();
        std::fs::write(ext.join("LICENSE"), "MIT licence text").unwrap();
        dir
    }

    #[test]
    fn a_vs_code_icon_theme_becomes_a_plugin() {
        let ext = fixture();
        let out = tempfile::tempdir().unwrap();
        let plugin = out.path().join("acme-icons");
        let report = import(ext.path(), "acme.icons", &plugin, None).unwrap();
        assert_eq!(
            report,
            Report { icons_copied: 5, mappings: 5, skipped_icons: 2, skipped_language_ids: 1, licence_copied: true }
        );
        let manifest =
            ember_plugin_host::Manifest::parse(&std::fs::read_to_string(plugin.join("plugin.toml")).unwrap()).unwrap();
        assert_eq!(
            (manifest.id.as_str(), manifest.version.as_str(), manifest.license.as_str()),
            ("acme.icons", "2.3.4", "MIT")
        );
        let theme = manifest.icon_theme.unwrap();
        assert_eq!(theme.name, "Acme Icons");
        // Extensions and names are matched case-insensitively, so they're stored lower-case.
        assert_eq!(theme.extensions.keys().collect::<Vec<_>>(), ["png", "rs"]);
        assert_eq!(theme.extensions["rs"], theme.file_names["cargo.toml"], "one copy per icon");
        assert!(theme.extensions["png"].ends_with(".png"));
        for f in theme.files() {
            assert!(plugin.join(f).is_file(), "{f} was copied");
        }
        assert_eq!(std::fs::read_dir(plugin.join("icons")).unwrap().count(), 5);
        assert_eq!(std::fs::read_to_string(plugin.join("LICENSE-ICONS")).unwrap(), "MIT licence text");
    }

    #[test]
    fn errors_name_the_problem() {
        let ext = fixture();
        let out = tempfile::tempdir().unwrap();
        let err = |r: Result<Report>| format!("{:#}", r.unwrap_err());
        assert!(err(import(ext.path(), "acme.icons", out.path(), None)).contains("already exists"));
        let target = out.path().join("x");
        assert!(err(import(ext.path(), "noid", &target, None)).contains("publisher.name"));
        assert!(err(import(ext.path(), "acme.icons", &target, Some("other"))).contains("no icon theme with id other"));
        std::fs::write(ext.path().join("package.json"), r#"{"name": "x", "contributes": {}}"#).unwrap();
        assert!(err(import(ext.path(), "acme.icons", &target, None)).contains("contributes no icon theme"));
        assert!(!target.exists(), "nothing is written on failure");
    }

    #[test]
    fn comments_are_stripped_but_strings_are_kept() {
        let text = "{\"a\": \"// not a comment\", /* gone */ \"b\": \"x\\\"/*y*/\" // gone\n}";
        let v: Value = serde_json::from_str(&strip_json_comments(text)).unwrap();
        assert_eq!(v["a"], "// not a comment");
        assert_eq!(v["b"], "x\"/*y*/");
    }
}
