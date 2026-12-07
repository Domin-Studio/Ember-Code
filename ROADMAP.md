# Ember Code — Roadmap

Status legend: ✅ done · 🔨 in progress · ⏳ planned · ⛔ blocked

Each milestone ships as reviewed pull requests. Nothing is called "supported" until it has tests and has been run on the platform.

## Phase 1 — Research & architecture ✅
- ✅ VS Code pain-point research → [`docs/research/VSCODE_PAIN_POINTS.md`](docs/research/VSCODE_PAIN_POINTS.md)
- ✅ UI framework evaluation → GPUI ([ADR-0001](docs/adr/0001-ui-framework-gpui.md)), verified building and rendering on Windows 11
- ✅ Plugin runtime decision → Wasmtime + WIT ([ADR-0002](docs/adr/0002-plugin-runtime-wasm.md))
- ✅ Architecture → [`ARCHITECTURE.md`](ARCHITECTURE.md)
- ✅ Repositories created under Domin-Studio. GitHub-only: `Ember-Code` (IDE, SDK, docs) + `Ember-Code-Plugins`
- ✅ Quantify VS Code issues via GitHub API (reaction counts) → [`docs/research/VSCODE_ISSUES_BY_REACTIONS.md`](docs/research/VSCODE_ISSUES_BY_REACTIONS.md)

## Phase 2 — Core application 🔨
- ✅ Cargo workspace, CI (fmt, clippy, test on Windows + Linux, audit, release build)
- ✅ `ember-text`: rope buffer, multi-cursor selections, transactions, undo/redo, editing commands
- ✅ `ember-theme`: Ember Dark / Light / Midnight (live preview, persisted)
- ✅ `ember-settings`: layered TOML settings with error reporting
- ✅ `ember-project`: file tree, quick-open index, safe file operations (backend)
- ✅ Custom title bar, activity bar, explorer, tabs, editor view, status bar, command palette, Go to File
- ✅ Explorer context menu: new file/folder, rename (F2), delete to Recycle Bin/Trash (Del, confirmed), copy path, reveal in file manager; open tabs follow renames
- ✅ Explorer drag & drop (move within the tree, open files dropped from the OS)
- ✅ In-file find & replace (literal/regex, case, whole word, capture groups, Replace All as one undo step)
- ✅ Cursor blink (stops when unfocused, respects `editor.cursor_blink`)
- ✅ Editor polish: indent guides, bracket match, occurrence highlight, smooth caret, draggable scrollbar with overview ruler
- ✅ Workbench polish: file-type icons, tab redesign, breadcrumbs, entrance animations, recent folders
- ✅ Minimap (syntax-coloured, draggable slider, toggle command)
- ✅ Word wrap (incremental, keeps indentation, visual-row cursor movement, Alt+Z)
- ✅ File watcher: explorer and Go to File follow disk changes; open files reload unless they have unsaved edits (then a warning)
- ✅ Settings page (search, live apply, saved to the user file)
- ✅ Split editors / editor groups (shared document per file: one text, one undo history, a cursor per view)
- ✅ Keybinding editor (Keyboard Shortcuts page, recorder, `keybindings.toml`)
- ✅ Resizable editor groups (drag the divider, double-click to even out)
- ✅ Vertical splits
- ✅ **In-app updater** (`ember-updater`): GitHub Releases check, signed manifest, SHA-256 verify, resumable download, apply with automatic rollback, draft-release workflow ([releasing](docs/maintainers/releasing.md)). Needs the owner's signing key before the first release. Pulled forward from Phase 7 so early testers never need to re-download.

## Phase 3 — Essential developer tools
- ✅ Integrated terminal: ConPTY / pty via `alacritty_terminal`, 256 colours + true colour, profiles for PowerShell 7, Windows PowerShell, Command Prompt, Git Bash, WSL, `$SHELL`; tabs, selection, copy/paste (bracketed), scrollback
- ✅ Terminal links: Ctrl+click addresses and file paths (with :line:col / (line,col))
- ✅ Terminal: programs start at their shown size (no lost output from instant programs on Windows)
- ✅ Terminal: split panes, mouse reporting for full-screen apps, search in output
- ✅ Git: status (explorer badges, status-bar branch ↑↓), Source Control panel (stage, unstage, discard with confirmation, commit / commit all), gutter change markers vs HEAD, switch branch, fetch / pull (fast-forward only) / push
- ✅ Git: inline diff view (HEAD vs working tree), inline blame for the cursor line, stash / pop
- ✅ Git: side-by-side diff, file history, merge-conflict UI, multi-line commit messages
- ✅ Project search (Ctrl+Shift+F): parallel, gitignore-aware, regex / case / whole word, streamed results
- ✅ Project-wide replace (confirmed; open files in-editor, others atomically on disk), include/exclude globs
- ✅ tree-sitter highlighting with incremental parsing: Rust, Python, JS/JSX, TS/TSX, JSON, TOML, C, C++, C#, Java, Go, Shell, HTML, CSS, YAML
- ✅ More grammars: Markdown (block level), PHP, Lua, Ruby, SQL, XML, Swift
- ✅ Language injections (CSS/JS inside HTML, HTML around PHP, Markdown inline + fenced code), Kotlin, PowerShell, Dockerfile
- ✅ LSP client: diagnostics (underlines + status-bar counts), hover, go to definition (F12 / Ctrl+Click), completion (Ctrl+Space + trigger characters), format document; servers found on PATH (rust-analyzer, typescript-language-server, pyright, gopls, clangd, vscode-*-language-server)
- ✅ LSP: references, rename, code actions (with server `workspace/applyEdit`), signature help, incremental sync
- ✅ LSP: document symbols (Go to Symbol in File, Ctrl+Shift+O)
- ✅ LSP: per-server settings (`[lsp.<name>]`: enable, command, args, settings, initialization options, new servers)
- ✅ LSP: outline (symbols of the active file under the Explorer)
- ✅ LSP: inlay hints (types, parameter names; `editor.inlay_hints`)
- ✅ LSP: workspace symbols (Go to Symbol in Workspace, Ctrl+T)
- ✅ LSP: semantic highlighting (semantic tokens over the grammar's colours; `editor.semantic_highlighting`)
- ✅ DAP debugger: breakpoints, stepping, variables, watch, call stack, debug console (debugpy, lldb-dap, CodeLLDB, gdb, custom)
- ✅ Debugger: conditional breakpoints, hit counts and logpoints
- ⏳ Debugger: exception breakpoints, multi-thread UI, breakpoints following edits, run-in-terminal
- ✅ Task runner (tasks.toml, Cargo, npm/pnpm/yarn scripts; runs in a terminal tab)
- ✅ Tasks: problem matchers (errors from task output into the Problems list), background tasks

## Phase 4 — Plugin ecosystem
- ✅ WIT API `ember:plugin@0.1`, Wasmtime plugin host (no WASI, permission-checked host calls, memory cap, per-call fuel), permission prompt with remembered approvals, palette commands, status-bar text, install from folder, example plugin
- ✅ `.ember-plugin` packaging, signing, verification (`ember-plugin` CLI)
- ✅ Marketplace UI + registry client (Extensions page; verified installs, update, uninstall)
- ⛔ Publishing official plugins: needs the owner's signing key and GitHub releases
- ✅ Sideloading: file, folder, Git URL, direct URL (https only)
- ✅ `ember-plugin` CLI (new / build / package / keygen / sign / verify) + example plugin
- ✅ Plugin API 0.6: settings, HTTP (`net:`), secrets
- ✅ Plugin API: panels (0.7: a list of rows per plugin in the sidebar's Plugins view; rows run plugin commands)

## Phase 5 — Official plugins
- ✅ Discord Rich Presence: the `ember.discord-presence` plugin (Ember-Code-Plugins), through the host's `ipc:discord` integration; file/folder names opt-in; needs the owner's Discord application ID; publishing needs the owner's signing key
- ✅ Claude Code inside Ember: the `ember.claude-code` plugin runs Anthropic's Claude Code in a terminal tab (`terminal.run`; sign-in with your Claude account happens there)
- ✅ Claude panel (right side, Alt+Y): Claude Code over stream-json, streaming replies and tools, tool approval with −/+ previews, modes, account switching via `claude auth`
- ⏳ API-key (Console) accounts with failover on a spending cap only; subscription logins are never swapped
- ⏳ Additional providers: OpenAI, Gemini, OpenRouter, Ollama

## Phase 6 — Performance & compatibility
- ✅ First comparison with VS Code: start-up and idle memory (`benches/compare-vscode.ps1`, results in `PERFORMANCE.md`)
- 🔨 Benchmark suite: editor core on large inputs (`ember-bench`), project search vs ripgrep ✅; time-to-interactive and keystroke-to-paint in Ember (built-in trace, `EMBER_TRACE`) ✅; measuring VS Code the same way is still open
- ✅ Large-workspace and large-file testing: 100 MB text, 10 MB single line, 4 MB code, 100 000-file project (`ember-bench`, results in `PERFORMANCE.md`)
- ✅ VS Code settings import (`settings.json` → Ember settings, with a preview)
- ✅ VS Code keybinding import (`keybindings.json` → `keybindings.toml`, with a preview)
- ✅ VS Code extension compatibility study (Open VSX top 100; `docs/research/VSCODE_EXTENSION_COMPAT.md`): no extension host; language servers, debug adapters and converters instead

## Phase 7 — Release preparation
- ✅ Installers: Windows per-user MSI, Debian package (both installed and removed in CI), macOS app in a disk image (built and start-checked in CI); not code-signed for now (owner's choice; first-launch warnings documented)
- ✅ Release CI that builds signed update packages as **draft** releases (publishing stays manual); the signing secret is set
- ⏳ Release process (publishing requires owner approval)
