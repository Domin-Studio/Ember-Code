//! Minimal language identification by file name. Phase 3 replaces this with
//! the tree-sitter language registry; the public shape stays the same.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    pub id: &'static str,
    pub name: &'static str,
    pub line_comment: Option<&'static str>,
}

const fn lang(id: &'static str, name: &'static str, line_comment: Option<&'static str>) -> Language {
    Language { id, name, line_comment }
}

pub const PLAIN_TEXT: Language = lang("plaintext", "Plain Text", None);

const SLASH: Option<&str> = Some("//");
const HASH: Option<&str> = Some("#");
const DASH: Option<&str> = Some("--");

static BY_EXTENSION: &[(&[&str], Language)] = &[
    (&["rs"], lang("rust", "Rust", SLASH)),
    (&["js", "mjs", "cjs"], lang("javascript", "JavaScript", SLASH)),
    (&["jsx"], lang("javascriptreact", "JavaScript JSX", SLASH)),
    (&["ts", "mts", "cts"], lang("typescript", "TypeScript", SLASH)),
    (&["tsx"], lang("typescriptreact", "TypeScript JSX", SLASH)),
    (&["py", "pyw", "pyi"], lang("python", "Python", HASH)),
    (&["c", "h"], lang("c", "C", SLASH)),
    (&["cpp", "cc", "cxx", "hpp", "hh", "hxx"], lang("cpp", "C++", SLASH)),
    (&["cs"], lang("csharp", "C#", SLASH)),
    (&["java"], lang("java", "Java", SLASH)),
    (&["go"], lang("go", "Go", SLASH)),
    (&["php"], lang("php", "PHP", SLASH)),
    (&["html", "htm"], lang("html", "HTML", None)),
    // Embedded JavaScript templates: HTML with <% %> tags (highlighted as HTML).
    (&["ejs"], lang("ejs", "EJS", None)),
    (&["css"], lang("css", "CSS", None)),
    (&["scss"], lang("scss", "SCSS", SLASH)),
    (&["less"], lang("less", "Less", SLASH)),
    (&["vue"], lang("vue", "Vue", None)),
    (&["graphql", "gql"], lang("graphql", "GraphQL", HASH)),
    (&["json"], lang("json", "JSON", None)),
    (&["jsonc"], lang("jsonc", "JSON with Comments", SLASH)),
    (&["toml"], lang("toml", "TOML", HASH)),
    (&["yaml", "yml"], lang("yaml", "YAML", HASH)),
    (&["lua"], lang("lua", "Lua", DASH)),
    (&["sql"], lang("sql", "SQL", DASH)),
    (&["md", "markdown"], lang("markdown", "Markdown", None)),
    (&["sh", "bash", "zsh"], lang("shellscript", "Shell Script", HASH)),
    (&["ps1", "psm1"], lang("powershell", "PowerShell", HASH)),
    (&["xml", "svg"], lang("xml", "XML", None)),
    (&["kt", "kts"], lang("kotlin", "Kotlin", SLASH)),
    (&["dockerfile", "containerfile"], DOCKERFILE),
    (&["swift"], lang("swift", "Swift", SLASH)),
    (&["rb"], lang("ruby", "Ruby", HASH)),
];

const DOCKERFILE: Language = lang("dockerfile", "Dockerfile", HASH);

static BY_NAME: &[(&str, Language)] = &[
    ("Dockerfile", DOCKERFILE),
    ("Containerfile", DOCKERFILE),
    ("Makefile", lang("makefile", "Makefile", HASH)),
    ("CMakeLists.txt", lang("cmake", "CMake", HASH)),
    (".gitignore", lang("ignore", "Ignore", HASH)),
];

pub fn language_for_path(path: &Path) -> Language {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if let Some((_, l)) = BY_NAME.iter().find(|(n, _)| *n == name) {
        return *l;
    }
    // `Dockerfile.dev`, `Containerfile.prod`, `app.dockerfile`
    if name.starts_with("Dockerfile.") || name.starts_with("Containerfile.") {
        return DOCKERFILE;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    BY_EXTENSION.iter().find(|(exts, _)| exts.contains(&ext.as_str())).map(|(_, l)| *l).unwrap_or(PLAIN_TEXT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_by_extension_and_name() {
        assert_eq!(language_for_path(Path::new("src/main.rs")).name, "Rust");
        assert_eq!(language_for_path(Path::new("App.TSX")).id, "typescriptreact");
        assert_eq!(language_for_path(Path::new("Dockerfile")).line_comment, Some("#"));
        for name in ["Containerfile", "Dockerfile.dev", "web.dockerfile"] {
            assert_eq!(language_for_path(Path::new(name)).id, "dockerfile", "{name}");
        }
        assert_eq!(language_for_path(Path::new("build.ps1")).id, "powershell");
        assert_eq!(language_for_path(Path::new("App.kt")).id, "kotlin");
        assert_eq!(language_for_path(Path::new("notes")), PLAIN_TEXT);
    }
}
