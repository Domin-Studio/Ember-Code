//! Launch configurations: `.ember/launch.toml`, or sensible defaults.
//!
//! ```toml
//! [[configuration]]
//! name = "Debug my app"
//! type = "lldb-dap"          # debugpy, lldb-dap, codelldb, gdb, custom
//! program = "${workspace}/target/debug/app"
//! args = ["--verbose"]
//! pre_launch = "cargo build" # run (and must succeed) before starting
//! ```

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn launch() -> String {
    "launch".into()
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Configuration {
    pub name: String,
    /// The adapter: `debugpy`, `lldb-dap`, `codelldb`, `gdb` or `custom`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default = "launch")]
    pub request: String,
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub stop_on_entry: bool,
    /// A shell command that must succeed before the session starts.
    #[serde(default)]
    pub pre_launch: Option<String>,
    /// For `type = "debugpy"`: the Python to use (a virtual environment's,
    /// for example); otherwise `python` on PATH.
    #[serde(default)]
    pub python: Option<String>,
    /// Where the program runs: `internal` (default; its output goes to the
    /// Debug Console) or `terminal` (a terminal tab, so it can read input).
    #[serde(default)]
    pub console: Option<String>,
    /// For `type = "custom"`: the adapter's command line.
    #[serde(default)]
    pub adapter: Vec<String>,
    /// Extra launch arguments passed to the adapter as they are.
    #[serde(default)]
    pub extra: toml::Table,
}

#[derive(Deserialize)]
pub struct LaunchFile {
    #[serde(default)]
    configuration: Vec<Configuration>,
}

impl LaunchFile {
    /// The folder's configurations (`Ok(None)` if it has no launch file).
    pub fn load(root: &Path) -> Result<Option<Vec<Configuration>>, String> {
        let path = root.join(".ember").join("launch.toml");
        let Ok(text) = std::fs::read_to_string(&path) else { return Ok(None) };
        let file: LaunchFile = toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e.message()))?;
        Ok(Some(file.configuration))
    }
}

/// `${workspace}` and `${file}` in a value. VS Code's `${workspaceFolder}`
/// means the same as `${workspace}`, so configurations copied from a
/// `launch.json` work.
fn substitute(s: &str, root: &Path, file: Option<&Path>) -> String {
    let root = root.to_string_lossy();
    let mut out = s.replace("${workspaceFolder}", &root).replace("${workspace}", &root);
    if let Some(f) = file {
        out = out.replace("${file}", &f.to_string_lossy());
    }
    out
}

impl Configuration {
    /// The `launch`/`attach` arguments for the adapter.
    pub fn arguments(&self, root: &Path, file: Option<&Path>) -> Value {
        let sub = |s: &str| substitute(s, root, file);
        let mut args = json!({
            "name": self.name,
            "cwd": self.cwd.as_deref().map(sub).unwrap_or_else(|| root.to_string_lossy().into_owned()),
            "args": self.args.iter().map(|a| sub(a)).collect::<Vec<_>>(),
            "stopOnEntry": self.stop_on_entry,
        });
        if let Some(p) = &self.program {
            args["program"] = json!(sub(p));
        }
        if !self.env.is_empty() {
            args["env"] = json!(self.env.iter().map(|(k, v)| (k.clone(), sub(v))).collect::<BTreeMap<_, _>>());
        }
        let terminal = self.console.as_deref() == Some("terminal");
        match self.kind.as_str() {
            "lldb-dap" if terminal => args["runInTerminal"] = json!(true),
            "codelldb" if terminal => args["terminal"] = json!("integrated"),
            _ => {}
        }
        if self.kind == "debugpy" {
            args["justMyCode"] = json!(true);
            args["console"] = json!(if terminal { "integratedTerminal" } else { "internalConsole" });
            if let Some(py) = &self.python {
                args["python"] = json!(sub(py));
            }
        }
        for (k, v) in &self.extra {
            if let Ok(v) = serde_json::to_value(v) {
                args[k] = v;
            }
        }
        args
    }
}

/// The adapter's command line, found with `find` (an executable on PATH).
pub fn adapter_command(c: &Configuration, find: impl Fn(&str) -> Option<PathBuf>) -> Result<Vec<String>, String> {
    let exe = |name: &str| find(name).map(|p| p.to_string_lossy().into_owned());
    let missing = |what: &str| Err(format!("{what} isn't installed or isn't on PATH"));
    match c.kind.as_str() {
        "debugpy" => match c.python.clone().or_else(|| exe("python")).or_else(|| exe("python3")) {
            Some(py) => Ok(vec![py, "-m".into(), "debugpy.adapter".into()]),
            None => missing("Python"),
        },
        "lldb-dap" => {
            exe("lldb-dap").or_else(|| exe("lldb-vscode")).map(|e| vec![e]).map_or_else(|| missing("lldb-dap"), Ok)
        }
        "codelldb" => exe("codelldb").map(|e| vec![e]).map_or_else(|| missing("codelldb"), Ok),
        "gdb" => {
            exe("gdb").map(|e| vec![e, "--interpreter=dap".into()]).map_or_else(|| missing("gdb (14 or newer)"), Ok)
        }
        "custom" if !c.adapter.is_empty() => Ok(c.adapter.clone()),
        "custom" => Err("a custom configuration needs `adapter = [\"program\", \"args…\"]`".into()),
        other => Err(format!("unknown debug type \"{other}\" (use debugpy, lldb-dap, codelldb, gdb or custom)")),
    }
}

/// Configurations offered when the folder has no launch file.
pub fn default_configurations(
    root: &Path,
    active_file: Option<&Path>,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Vec<Configuration> {
    let base = |name: &str, kind: &str| Configuration {
        name: name.into(),
        kind: kind.into(),
        request: "launch".into(),
        program: None,
        args: Vec::new(),
        cwd: None,
        env: BTreeMap::new(),
        stop_on_entry: false,
        pre_launch: None,
        python: None,
        console: None,
        adapter: Vec::new(),
        extra: toml::Table::new(),
    };
    let mut out = Vec::new();
    if active_file.is_some_and(|f| f.extension().is_some_and(|e| e == "py")) {
        out.push(Configuration { program: Some("${file}".into()), ..base("Python: Current File", "debugpy") });
    }
    let package = std::fs::read_to_string(root.join("Cargo.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("package")?.get("name")?.as_str().map(str::to_string));
    if let Some(name) = package {
        let kind = if find("lldb-dap").is_some() || find("lldb-vscode").is_some() {
            Some("lldb-dap")
        } else if find("codelldb").is_some() {
            Some("codelldb")
        } else if find("gdb").is_some() {
            Some("gdb")
        } else {
            None
        };
        if let Some(kind) = kind {
            let exe = if cfg!(windows) { format!("{name}.exe") } else { name.clone() };
            out.push(Configuration {
                program: Some(format!("${{workspace}}/target/debug/{exe}")),
                pre_launch: Some("cargo build".into()),
                ..base(&format!("Rust: Debug {name}"), kind)
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<PathBuf> {
        None
    }

    #[test]
    fn launch_file_and_arguments() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(LaunchFile::load(dir.path()), Ok(None));
        std::fs::create_dir(dir.path().join(".ember")).unwrap();
        std::fs::write(
            dir.path().join(".ember/launch.toml"),
            r#"
[[configuration]]
name = "Run tests"
type = "debugpy"
program = "${workspace}/tests/run.py"
args = ["--file", "${file}", "--root", "${workspaceFolder}"]
env = { MODE = "debug" }
extra = { subProcess = true }
"#,
        )
        .unwrap();
        let configs = LaunchFile::load(dir.path()).unwrap().unwrap();
        assert_eq!((configs[0].name.as_str(), configs[0].request.as_str()), ("Run tests", "launch"));
        let root = Path::new("/w");
        let args = configs[0].arguments(root, Some(Path::new("/w/a.py")));
        assert_eq!(args["program"], format!("{}/tests/run.py", root.display()));
        assert_eq!(args["args"], json!(["--file", "/w/a.py", "--root", root.to_string_lossy()]));
        assert_eq!(args["cwd"], root.to_string_lossy().as_ref());
        assert_eq!(args["env"]["MODE"], "debug");
        assert_eq!(args["subProcess"], true, "extra keys pass through");
        assert_eq!(args["justMyCode"], true);

        std::fs::write(dir.path().join(".ember/launch.toml"), "[[configuration]]\nname = 1\n").unwrap();
        assert!(LaunchFile::load(dir.path()).unwrap_err().contains("launch.toml"));
    }

    #[test]
    fn adapters_are_found_on_path() {
        let c = |kind: &str| Configuration {
            kind: kind.into(),
            ..default_configurations(Path::new("."), Some(Path::new("x.py")), none)[0].clone()
        };
        let find = |name: &str| (name == "python" || name == "gdb").then(|| PathBuf::from(format!("/bin/{name}")));
        assert_eq!(adapter_command(&c("debugpy"), find).unwrap(), ["/bin/python", "-m", "debugpy.adapter"]);
        assert_eq!(adapter_command(&c("gdb"), find).unwrap(), ["/bin/gdb", "--interpreter=dap"]);
        assert!(adapter_command(&c("lldb-dap"), find).unwrap_err().contains("lldb-dap"));
        assert!(adapter_command(&c("custom"), find).is_err());
        assert!(adapter_command(&c("vsdbg"), find).unwrap_err().contains("unknown debug type"));
    }

    #[test]
    fn defaults_follow_the_project() {
        let dir = tempfile::tempdir().unwrap();
        assert!(default_configurations(dir.path(), None, none).is_empty());
        let py = default_configurations(dir.path(), Some(Path::new("a.py")), none);
        assert_eq!((py[0].name.as_str(), py[0].program.as_deref()), ("Python: Current File", Some("${file}")));
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        assert!(default_configurations(dir.path(), None, none).is_empty(), "no Rust debugger installed");
        let found = |name: &str| (name == "codelldb").then(|| PathBuf::from("/bin/codelldb"));
        let rust = default_configurations(dir.path(), None, found);
        assert_eq!(rust[0].kind, "codelldb");
        assert_eq!(rust[0].pre_launch.as_deref(), Some("cargo build"));
        assert!(rust[0].program.as_deref().unwrap().contains("target/debug/demo"));
    }
}
