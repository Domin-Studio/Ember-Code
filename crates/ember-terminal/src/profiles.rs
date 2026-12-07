//! Shell profiles: which shells exist on this machine and how to start them.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    /// Extra environment variables for the process.
    pub env: Vec<(String, String)>,
}

impl Profile {
    pub fn new(name: &str, program: &str, args: &[&str]) -> Self {
        Self {
            name: name.into(),
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: Vec::new(),
        }
    }
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(exe)).find(|p| p.is_file())
}

fn existing(p: impl AsRef<Path>) -> Option<String> {
    let p = p.as_ref();
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// Shells found on this machine, the default first.
pub fn detect_profiles() -> Vec<Profile> {
    let mut found = Vec::new();
    #[cfg(windows)]
    {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let sys32 = Path::new(&system).join("System32");
        let pwsh = find_in_path("pwsh.exe")
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| existing(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        if let Some(p) = pwsh {
            found.push(Profile::new("PowerShell", &p, &["-NoLogo"]));
        }
        if let Some(p) = existing(sys32.join(r"WindowsPowerShell\v1.0\powershell.exe")) {
            found.push(Profile::new("Windows PowerShell", &p, &["-NoLogo"]));
        }
        let cmd = std::env::var("ComSpec").ok().filter(|c| Path::new(c).is_file());
        if let Some(p) = cmd.or_else(|| existing(sys32.join("cmd.exe"))) {
            found.push(Profile::new("Command Prompt", &p, &[]));
        }
        let program_files = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        if let Some(p) = existing(Path::new(&program_files).join(r"Git\bin\bash.exe")) {
            found.push(Profile::new("Git Bash", &p, &["--login", "-i"]));
        }
        if let Some(p) = existing(sys32.join("wsl.exe")) {
            found.push(Profile::new("WSL", &p, &[]));
        }
    }
    #[cfg(not(windows))]
    {
        let mut add = |name: &str, path: String| {
            if !found.iter().any(|p: &Profile| p.program == path) {
                found.push(Profile::new(name, &path, &[]));
            }
        };
        if let Ok(shell) = std::env::var("SHELL")
            && Path::new(&shell).is_file()
        {
            let name = Path::new(&shell).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            add(&name, shell);
        }
        for (name, path) in [
            ("bash", "/bin/bash"),
            ("bash", "/usr/bin/bash"),
            ("zsh", "/bin/zsh"),
            ("zsh", "/usr/bin/zsh"),
            ("fish", "/usr/bin/fish"),
            ("sh", "/bin/sh"),
        ] {
            if let Some(p) = existing(path) {
                add(name, p);
            }
        }
    }
    found
}

/// The profile for the `terminal.shell` setting: a profile name (any case), a
/// path to an executable, or empty for the default.
pub fn resolve_profile(setting: &str, profiles: &[Profile]) -> Option<Profile> {
    let setting = setting.trim();
    if setting.is_empty() {
        return profiles.first().cloned();
    }
    if let Some(p) = profiles.iter().find(|p| p.name.eq_ignore_ascii_case(setting)) {
        return Some(p.clone());
    }
    let path = Path::new(setting);
    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| setting.to_string());
    if path.is_file() {
        return Some(Profile::new(&name, setting, &[]));
    }
    find_in_path(setting).map(|p| Profile::new(&name, &p.to_string_lossy(), &[])).or_else(|| profiles.first().cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_shell_exists() {
        let profiles = detect_profiles();
        assert!(!profiles.is_empty(), "no shell found");
        for p in &profiles {
            assert!(Path::new(&p.program).is_file(), "{p:?}");
        }
    }

    #[test]
    fn resolution_by_name_path_and_default() {
        let profiles =
            vec![Profile::new("PowerShell", "C:/x/pwsh.exe", &[]), Profile::new("Git Bash", "C:/g/bash.exe", &[])];
        assert_eq!(resolve_profile("", &profiles).unwrap().name, "PowerShell");
        assert_eq!(resolve_profile("git bash", &profiles).unwrap().name, "Git Bash");
        assert_eq!(resolve_profile("no-such-shell-xyz", &profiles).unwrap().name, "PowerShell", "falls back");
        let me = std::env::current_exe().unwrap();
        let by_path = resolve_profile(&me.to_string_lossy(), &profiles).unwrap();
        assert_eq!(by_path.program, me.to_string_lossy());
    }
}
