# Debugging

Ember Code debugs through the **Debug Adapter Protocol**, with debug adapters that are installed on your
computer (nothing is downloaded):

| `type` | Adapter | Install |
|---|---|---|
| `debugpy` | Python | `pip install debugpy` |
| `lldb-dap` | Rust, C, C++ (LLDB) | comes with LLVM (`lldb-dap`, formerly `lldb-vscode`) |
| `codelldb` | Rust, C, C++ (CodeLLDB) | the `codelldb` executable on PATH |
| `gdb` | C, C++, Rust (GDB 14+) | `gdb` |
| `custom` | any DAP adapter | `adapter = ["program", "args…"]` |

## Start
Open the **Run and Debug** view (`Ctrl+Shift+D`, or the ▷ icon in the activity bar) and click a
configuration, or press **F5**. Without a `.ember/launch.toml`, Ember Code offers *Python: Current File*
(for a `.py` file) and *Rust: Debug* (when a Rust debugger is installed; it runs `cargo build` first).
Unsaved files are saved before a session starts.

| Action | Keys |
|---|---|
| Start / Continue | `F5` |
| Stop | `Shift+F5` |
| Restart | `Ctrl+Shift+F5` |
| Pause | `F6` |
| Step Over / Into / Out | `F10` / `F11` / `Shift+F11` |
| Toggle breakpoint | `F9`, or click the gutter left of the line numbers |

While paused, the view shows **Variables** (click to expand), **Call Stack** (click a frame to show it),
**Watch** (expressions re-evaluated at every stop), **Breakpoints** and the **Debug Console** — program output,
and an input that evaluates expressions in the selected frame.

## `.ember/launch.toml`
**Run and Debug → Create launch.toml** writes a starter file.

```toml
[[configuration]]
name = "Python: current file"
type = "debugpy"
program = "${file}"
python = "${workspace}/.venv/Scripts/python.exe"   # optional: a specific interpreter

[[configuration]]
name = "Rust: debug my-app"
type = "lldb-dap"
program = "${workspace}/target/debug/my-app"
args = ["--verbose"]
pre_launch = "cargo build"      # must succeed before the session starts
stop_on_entry = false
env = { RUST_LOG = "debug" }
extra = { sourceLanguages = ["rust"] }   # passed to the adapter as is
```

`${workspace}` is the open folder and `${file}` the active file. `request` is `launch` (default) or
`attach` (put the adapter's attach arguments, such as `pid`, in `extra`).

## Not yet
Conditional breakpoints and logpoints, breakpoints that follow edits (they keep their line numbers),
exception breakpoints, multiple threads in the UI (the first stopped thread is shown), and adapters
that need *run in terminal*.
