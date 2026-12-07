//! [EditorConfig](https://editorconfig.org): per-project indentation and
//! whitespace rules in `.editorconfig` files, which win over Ember's own
//! settings for the files they cover.
//!
//! Files are read from the file's folder upwards until one says
//! `root = true`. Closer files win over farther ones, and later sections win
//! over earlier ones in the same file. Supported: `indent_style`,
//! `indent_size`, `tab_width`, `trim_trailing_whitespace` and
//! `insert_final_newline`.

use std::path::Path;

/// What `.editorconfig` files say about one file (None: not set).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Properties {
    /// `indent_style = space` (true) or `tab` (false).
    pub insert_spaces: Option<bool>,
    /// The width of one indent (from `indent_size`, or `tab_width` for tabs).
    pub tab_size: Option<usize>,
    pub trim_trailing_whitespace: Option<bool>,
    pub insert_final_newline: Option<bool>,
}

/// The raw `key = value` pairs that apply to a file, in the order they were set.
type Pairs = Vec<(String, String)>;

/// Properties for `path`, from the `.editorconfig` files above it.
pub fn properties_for(path: &Path) -> Properties {
    let mut files = Vec::new();
    let mut dir = path.parent();
    while let Some(d) = dir {
        if let Ok(text) = std::fs::read_to_string(d.join(".editorconfig")) {
            let root = is_root(&text);
            files.push((d.to_path_buf(), text));
            if root {
                break;
            }
        }
        dir = d.parent();
    }
    // Farthest first, so closer files override.
    let mut pairs = Pairs::new();
    for (dir, text) in files.iter().rev() {
        let Ok(rel) = path.strip_prefix(dir) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        pairs.extend(matching_pairs(text, &rel));
    }
    resolve(&pairs)
}

fn is_root(text: &str) -> bool {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            return false; // `root` belongs before the first section
        }
        if let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("root")
        {
            return v.trim().eq_ignore_ascii_case("true");
        }
    }
    false
}

/// The pairs of every section of `text` whose glob matches `rel`, a path
/// relative to the file's folder.
fn matching_pairs(text: &str, rel: &str) -> Pairs {
    let mut out = Pairs::new();
    let mut active = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            active = glob_matches(section, rel);
            continue;
        }
        if active && let Some((k, v)) = line.split_once('=') {
            out.push((k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase()));
        }
    }
    out
}

/// EditorConfig globs: without a `/` they match a file name at any depth;
/// with one they are relative to the `.editorconfig` folder. `*` stays within
/// a folder, `**` crosses folders, plus `?`, `[abc]` and `{a,b}`.
fn glob_matches(glob: &str, rel: &str) -> bool {
    let pattern = if glob.contains('/') { glob.trim_start_matches('/').to_string() } else { format!("**/{glob}") };
    globset::GlobBuilder::new(&segment_double_stars(&pattern))
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .is_ok_and(|g| g.compile_matcher().is_match(rel))
}

/// EditorConfig lets `**` sit inside a name (`docs/**.md`); globset wants
/// it as a whole path segment, so `docs/**.md` becomes `docs/**/*.md` and
/// `a**` becomes `a*/**`.
fn segment_double_stars(glob: &str) -> String {
    let mut out = String::new();
    let mut rest = glob;
    while let Some(i) = rest.find("**") {
        let (before, after) = (&rest[..i], &rest[i + 2..]);
        out.push_str(before);
        if !(out.is_empty() || out.ends_with('/')) {
            out.push_str("*/");
        }
        out.push_str("**");
        if !(after.is_empty() || after.starts_with('/')) {
            out.push_str("/*");
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn resolve(pairs: &Pairs) -> Properties {
    let last = |key: &str| pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let bool_of = |key: &str| match last(key) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    };
    let insert_spaces = match last("indent_style") {
        Some("space") => Some(true),
        Some("tab") => Some(false),
        _ => None,
    };
    let tab_width = last("tab_width").and_then(|v| v.parse::<usize>().ok());
    let indent_size = match last("indent_size") {
        Some("tab") => tab_width,
        Some(v) => v.parse::<usize>().ok(),
        None => None,
    };
    let tab_size = match insert_spaces {
        Some(false) => tab_width.or(indent_size),
        _ => indent_size.or(tab_width),
    }
    .filter(|n| (1..=16).contains(n));
    Properties {
        insert_spaces,
        tab_size,
        trim_trailing_whitespace: bool_of("trim_trailing_whitespace"),
        insert_final_newline: bool_of("insert_final_newline"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_and_nested_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".editorconfig"), "root = true\n\n[*]\nindent_style = space\nindent_size = 4\ninsert_final_newline = true\ntrim_trailing_whitespace = true\n\n# Makefiles need tabs\n[Makefile]\nindent_style = tab\ntab_width = 8\n\n[*.{js,ts}]\nindent_size = 2\n\n[docs/**.md]\ntrim_trailing_whitespace = false\n").unwrap();
        std::fs::create_dir_all(root.join("web/src")).unwrap();
        std::fs::create_dir_all(root.join("docs/guide")).unwrap();
        std::fs::write(root.join("web/.editorconfig"), "[*.ts]\nindent_size = 3\n").unwrap();

        let p = |rel: &str| properties_for(&root.join(rel));
        assert_eq!(
            p("src/main.rs"),
            Properties {
                insert_spaces: Some(true),
                tab_size: Some(4),
                trim_trailing_whitespace: Some(true),
                insert_final_newline: Some(true)
            }
        );
        assert_eq!(p("Makefile").insert_spaces, Some(false));
        assert_eq!(p("Makefile").tab_size, Some(8));
        assert_eq!(p("app.js").tab_size, Some(2), "[*.{{js,ts}}] at any depth");
        assert_eq!(p("web/src/app.ts").tab_size, Some(3), "the closer file wins");
        assert_eq!(p("web/src/app.js").tab_size, Some(2));
        assert_eq!(p("docs/guide/a.md").trim_trailing_whitespace, Some(false), "path globs are relative");
        assert_eq!(p("guide/docs/a.md").trim_trailing_whitespace, Some(true));
    }

    #[test]
    fn stops_at_root_and_ignores_unknown_values() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path();
        std::fs::write(outer.join(".editorconfig"), "[*]\nindent_size = 8\ninsert_final_newline = true\n").unwrap();
        std::fs::create_dir(outer.join("project")).unwrap();
        std::fs::write(outer.join("project/.editorconfig"), "root=true\n[*]\nindent_size = banana\n").unwrap();
        let props = properties_for(&outer.join("project/x.py"));
        assert_eq!(props, Properties::default(), "nothing above root = true; bad numbers ignored");
        assert_eq!(properties_for(&outer.join("other.py")).tab_size, Some(8));
        // No .editorconfig anywhere relevant: nothing set.
        let empty = tempfile::tempdir().unwrap();
        std::fs::write(empty.path().join(".editorconfig"), "root = true\n").unwrap();
        assert_eq!(properties_for(&empty.path().join("a.c")), Properties::default());
    }

    #[test]
    fn double_stars_inside_names() {
        assert_eq!(segment_double_stars("docs/**.md"), "docs/**/*.md");
        assert_eq!(segment_double_stars("**/*.rs"), "**/*.rs");
        assert_eq!(segment_double_stars("a**"), "a*/**");
        assert!(glob_matches("docs/**.md", "docs/a/b.md"));
        assert!(glob_matches("docs/**.md", "docs/b.md"));
        assert!(!glob_matches("docs/**.md", "src/docs/b.md"));
    }

    #[test]
    fn indent_size_tab_uses_tab_width() {
        let pairs: Pairs = [("indent_style", "tab"), ("indent_size", "tab"), ("tab_width", "6")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(resolve(&pairs).tab_size, Some(6));
    }
}
