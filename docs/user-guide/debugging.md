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
| Edit breakpoint condition / log message | `Shift+F9`, or the pencil on a row in **Breakpoints** |

### Conditional breakpoints and logpoints
`Shift+F9` adds a breakpoint on the cursor's line (if there isn't one) and opens its editor under
**Breakpoints**. Pick what to set, type it and press `Enter` (`Esc` cancels):

- **Expression**: stop only when it's true, e.g. `count > 10`.
- **Hit Count**: stop only on matching hits, e.g. `5` or `>= 3` (the syntax is the adapter's).
- **Log Message**: print to the Debug Console instead of stopping; `{expr}` parts are evaluated,
  e.g. `total is {total}`. That makes it a *logpoint*.

The gutter shows a dot with a bar for a conditional breakpoint and a rounded square for a logpoint.
Breakpoints move with their code as you edit: add lines above one and it moves down; delete lines above
it and it moves up. If two end up on the same line (when you join lines, for example), one is kept.
Changes reach a running session at once. Support depends on the adapter (debugpy, lldb-dap and
CodeLLDB support all three).

While paused, the view shows **Variables** (click to expand), **Threads** (when the program has more
than one; click one to see its stack), **Call Stack** (click a frame to show it), **Watch** (expressions
re-evaluated at every stop), **Breakpoints** and the **Debug Console** — program output, and an input that
evaluates expressions in the selected frame.

### Exception breakpoints
Once a session has started, **Breakpoints** lists the exception filters the adapter offers, with its
defaults ticked. debugpy, for example, offers *Raised Exceptions* (stop on every exception, even if it's caught),
*Uncaught Exceptions* (on by default) and *User Uncaught Exceptions*. Click one to turn it on or off;
a running session gets the change at once, and the choice is kept for the next session with that adapter
type while Ember Code is open. A stop on an exception shows *Paused on exception* with the exception's
type and message at the top of the view, and in the Debug Console.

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
console = "terminal"            # run the program in a terminal tab (so it can read input)
env = { RUST_LOG = "debug" }
extra = { sourceLanguages = ["rust"] }   # passed to the adapter as is
```

`${workspace}` is the open folder (VS Code's `${workspaceFolder}` works too) and `${file}` the active file. `request` is `launch` (default) or
`attach` (put the adapter's attach arguments, such as `pid`, in `extra`).

### Running in a terminal
With `console = "terminal"`, the adapter asks Ember Code to start the program in a terminal tab instead
of sending its output to the Debug Console, so programs that read input (`input()`, `std::io::stdin`) work.
This works with debugpy, lldb-dap and CodeLLDB. The tab stays open after the program ends; press Enter to close it.

## Not yet
Exception filter conditions (`supportsExceptionFilterOptions`). Exception filter choices are not
saved when Ember Code closes. A breakpoint dropped because two met on one line doesn't come back with Undo. In a
terminal, the adapter can add environment variables but can't remove them. *External* terminals aren't
supported: the program always runs in a terminal tab.
