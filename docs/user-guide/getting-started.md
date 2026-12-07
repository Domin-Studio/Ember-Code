# Getting started

> Ember Code is **pre-alpha**. This page describes only what works today.

## Install
There are no published releases yet. Once there are, the [Releases page](https://github.com/Domin-Studio/Ember-Code/releases) will have:

- **Windows:** `Ember-Code-<version>-x64.msi`. It installs for your account only, so it needs no administrator
  rights. It goes to `%LOCALAPPDATA%\Programs\Ember Code` with a Start menu shortcut. Ember Code updates
  itself in place. Uninstall it from **Settings → Apps**; your settings in `%APPDATA%\ember-code` are kept.
- **Debian and Ubuntu:** `ember-code_<version>_amd64.deb`. Install it with `sudo apt install ./ember-code_*.deb`,
  which adds `ember` to `/usr/bin` and a menu entry. Updates come from a newer `.deb`: Ember Code doesn't replace
  files that the package manager owns.
- **Other Linux and Windows without installing:** the plain `ember-linux-x86_64` / `ember-windows-x86_64.exe` binary.
  It updates itself if it's in a folder you can write to.
- **macOS (Apple Silicon, macOS 11 or later):** `Ember-Code-<version>-macos-arm64.dmg`. Open it and drag
  **Ember Code** to **Applications**. For a new version, download the newer disk image and replace the app;
  the Mac app doesn't update itself.

### The first launch warns you
The downloads aren't signed with a code-signing certificate yet, so your system warns you the first time:

- **Windows:** SmartScreen says *Windows protected your PC*. Click **More info**, then **Run anyway**.
  This happens once per version.
- **macOS:** Gatekeeper says the app can't be opened because Apple can't check it. Close the message,
  then in **Applications** right-click **Ember Code**, choose **Open**, and click **Open** again.
  On macOS 15 or later, go to **System Settings → Privacy & Security** instead and click **Open Anyway**
  under the message about Ember Code.

Only do this for files downloaded from the
[Releases page](https://github.com/Domin-Studio/Ember-Code/releases).

To build from source instead:

```sh
git clone https://github.com/Domin-Studio/Ember-Code
cd Ember-Code
cargo run --release -p ember-app
```

## Open a project
- **Open Folder:** `Ctrl+K Ctrl+O`, the button in the empty sidebar, or pass a path: `ember path/to/project`
- **Open File:** `Ctrl+O`, or `ember path/to/file.rs`
- **Go to File:** `Ctrl+P` and type part of a name. Matching is fuzzy and respects `.gitignore`.

## Edit
Multiple cursors are built in: `Ctrl+D` selects the next occurrence, `Ctrl+Alt+Up/Down` adds a cursor above or below, and `Alt+Click` adds a cursor anywhere. See [Keyboard shortcuts](keyboard-shortcuts.md).

Files are saved atomically (a crash mid-save can't truncate the original) and keep their line endings (LF or CRLF). If a file changes on disk while it's open, Ember Code reloads it, unless you have unsaved changes, in which case it warns you.

Syntax highlighting (tree-sitter) covers Rust, Python, JavaScript/JSX, TypeScript/TSX, JSON, TOML, C, C++, C#, Java, Go, Shell, HTML (and EJS), CSS, YAML, Markdown, PHP, Lua, Ruby, SQL, XML, Swift, Kotlin, PowerShell and Dockerfile. Embedded languages are highlighted too: `<script>` and `<style>` in HTML, the HTML around PHP, code blocks in Markdown (by their language tag, such as ` ```rust `), plus Markdown's emphasis, links and code spans. Other files open as plain text.

`Ctrl+F` finds and `Ctrl+H` replaces in the current file; `Ctrl+Shift+F` searches every file in the folder (regex, match case and whole word supported).

## Customize
- **Theme:** `Ctrl+K Ctrl+T`, then use ↑/↓ to preview Ember Dark, Ember Light and Ember Midnight.
- **Settings:** see [Settings](settings.md).

## Not available yet
See the [roadmap](../../ROADMAP.md) for what is still planned.

## Language servers
Ember Code uses language servers that are **already installed** and on your `PATH`; it doesn't download anything. For Rust: `rustup component add rust-analyzer`. Others: `typescript-language-server`, `pyright-langserver`, `gopls`, `clangd`, `vscode-json-language-server` / `-css-` / `-html-`. When one is found, you get error underlines (counts in the status bar; click them, or press `Ctrl+Shift+M`, for the **Problems** list of every file's errors and warnings), hover, `F12` go to definition, `Shift+F12` find references, `F2` rename, `Ctrl+.` quick fixes, parameter hints, `Ctrl+Space` completion and `Shift+Alt+F` formatting. Edits are sent incrementally when the server supports it. The **Outline** section under the Explorer lists the active file's symbols, highlights the one the cursor is in, and jumps to a symbol when you click it; click its title to fold it away.

## Git
In a Git repository the status bar shows the branch, the explorer marks changed (**M**), new (**U**) and conflicted files, and the gutter marks lines changed since the last commit. `Ctrl+Shift+G` opens Source Control to stage, discard and commit. Ember Code runs your installed `git`, so your hooks, credential helper and commit signing apply as usual.

## Terminal
``Ctrl+` `` opens a terminal in the open folder. On Windows it uses PowerShell 7 if installed, otherwise Windows PowerShell; Command Prompt, Git Bash and WSL are offered when present. On Linux and macOS it uses your `$SHELL`. See the `[terminal]` section in [Settings](settings.md). See the [roadmap](../../ROADMAP.md).

## Tasks
*Tasks: Run Task…* (`Ctrl+Shift+B`) lists commands for the open folder and runs the one you pick in a new
terminal tab, with your usual shell and `PATH`. *Tasks: Rerun Last Task* repeats it.

- **Detected:** `cargo build / run / test / check / clippy` when there's a `Cargo.toml`; every script in
  `package.json` (run with `pnpm` or `yarn` when their lockfile is present, otherwise `npm run`).
- **Your own**, listed first — `.ember/tasks.toml` in the folder:

```toml
[[task]]
name = "Serve docs"
command = "mdbook serve docs"

[[task]]
name = "Build"
command = "make"
problem_matcher = "$gcc"

# Your own pattern: the numbers are the regular expression's groups.
[[task]]
name = "Lint"
command = "mylint src"
problem_matcher = { regexp = '^(.+):(\d+):(\d+) (error|warning) (.*)$', file = 1, line = 2, column = 3, severity = 4, message = 5, owner = "mylint" }

# A task that keeps running: problems come from its last finished run.
[[task]]
name = "Watch"
command = "node build.js --watch"
problem_matcher = "$gcc"
background = { begins = "build started", ends = "build finished" }
```

**Problems from task output.** A task with a `problem_matcher` has its output read as it runs: errors and
warnings it prints go to the **Problems** list (`Ctrl+Shift+M`) and are underlined in the files they point at.
Running the task again replaces them. Built-in matchers: `$rustc` (also Clippy), `$tsc`, `$tsc-watch`,
`$gcc` (also Clang), `$go`, `$eslint-stylish`, `$eslint-compact`. Cargo tasks use `$rustc` on their own, and
`package.json` scripts that run `tsc` or `eslint` get the matching one (`tsc --watch` / `-w` as a background
task). In a pattern, `column`, `severity` (`error`, `warning`, `info`) and `code` are optional;
`default_severity` sets the severity when there's no such group. Relative paths are relative to the folder.
