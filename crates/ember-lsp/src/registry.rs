//! Which language server serves which language. Servers must already be
//! installed; Ember Code finds them on PATH and never downloads anything.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConfig {
    /// Display name, e.g. "rust-analyzer".
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// `ember-core` language ids this server handles.
    pub languages: Vec<String>,
}

impl ServerConfig {
    fn new(name: &str, command: &str, args: &[&str], languages: &[&str]) -> Self {
        Self {
            name: name.into(),
            command: command.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            languages: languages.iter().map(|s| s.to_string()).collect(),
        }
    }
}

pub fn default_servers() -> Vec<ServerConfig> {
    vec![
        ServerConfig::new("rust-analyzer", "rust-analyzer", &[], &["rust"]),
        ServerConfig::new(
            "TypeScript",
            "typescript-language-server",
            &["--stdio"],
            &["typescript", "typescriptreact", "javascript", "javascriptreact"],
        ),
        ServerConfig::new("Pyright", "pyright-langserver", &["--stdio"], &["python"]),
        ServerConfig::new("gopls", "gopls", &[], &["go"]),
        ServerConfig::new("clangd", "clangd", &[], &["c", "cpp"]),
        ServerConfig::new("JSON", "vscode-json-language-server", &["--stdio"], &["json", "jsonc"]),
        ServerConfig::new("CSS", "vscode-css-language-server", &["--stdio"], &["css", "scss"]),
        ServerConfig::new("HTML", "vscode-html-language-server", &["--stdio"], &["html"]),
    ]
}

/// The first configured server for `language` whose executable exists.
pub fn server_for(language: &str, servers: &[ServerConfig]) -> Option<(ServerConfig, PathBuf)> {
    servers
        .iter()
        .filter(|s| s.languages.iter().any(|l| l == language))
        .find_map(|s| find_executable(&s.command).map(|p| (s.clone(), p)))
}

/// Looks up a command on PATH (with Windows' executable extensions).
pub fn find_executable(command: &str) -> Option<PathBuf> {
    let direct = Path::new(command);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    // On Windows only names with an extension are tried as given ("cmd.exe");
    // a bare "foo" could match a non-executable shell script.
    let has_ext = direct.extension().is_some();
    let mut exts = if cfg!(windows) && !has_ext { Vec::new() } else { vec![String::new()] };
    if cfg!(windows) {
        exts.extend(
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
                .split(';')
                .map(|e| e.to_ascii_lowercase()),
        );
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .find_map(|dir| exts.iter().map(|ext| dir.join(format!("{command}{ext}"))).find(|p| p.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_covers_common_languages() {
        let servers = default_servers();
        for lang in ["rust", "typescript", "python", "go", "cpp", "json"] {
            assert!(servers.iter().any(|s| s.languages.iter().any(|l| l == lang)), "{lang}");
        }
        assert!(server_for("cobol", &servers).is_none());
    }

    #[test]
    fn finds_executables_on_path() {
        let found = if cfg!(windows) { find_executable("cmd") } else { find_executable("sh") };
        assert!(found.is_some());
        if cfg!(windows) {
            assert!(find_executable("cmd.exe").is_some(), "names that already have an extension");
        }
        assert!(find_executable("definitely-not-a-real-command-xyz").is_none());
    }
}
