# Ember Code — Roadmap

Status legend: ✅ done · 🔨 in progress · ⏳ planned · ⛔ blocked

Each milestone ships as reviewed pull requests. Nothing is called "supported" until it has tests and has been run on the platform.

## Phase 1 — Research & architecture 🔨
- ✅ VS Code pain-point research → [`docs/research/VSCODE_PAIN_POINTS.md`](docs/research/VSCODE_PAIN_POINTS.md)
- ✅ UI framework evaluation → GPUI ([ADR-0001](docs/adr/0001-ui-framework-gpui.md)), verified building and rendering on Windows 11
- ✅ Plugin runtime decision → Wasmtime + WIT ([ADR-0002](docs/adr/0002-plugin-runtime-wasm.md))
- ✅ Architecture → [`ARCHITECTURE.md`](ARCHITECTURE.md)
- ✅ Repositories created under Domin-Studio
- ⏳ Quantify VS Code issues via GitHub API (reaction counts)

## Phase 2 — Core application
- 🔨 Cargo workspace, CI (fmt, clippy, test, audit, release build)
- 🔨 `ember-text`: rope buffer, multi-cursor selections, transactions, undo/redo
- 🔨 `ember-theme`: Ember Dark / Light / Midnight
- 🔨 `ember-settings`: layered TOML settings
- 🔨 `ember-project`: workspace folders, file tree
- 🔨 Window, activity bar, explorer, tabs, editor view, status bar, command palette
- ⏳ Split editors / editor groups, keybinding editor, custom title bar
- ⏳ **In-app updater** (`ember-updater`): GitHub Releases check, signed manifest, SHA-256 verify, staged apply with rollback. Pulled forward from Phase 7 so early testers never need to re-download.

## Phase 3 — Essential developer tools
- ⏳ Integrated terminal (ConPTY / pty), profiles for PowerShell, CMD, Git Bash, WSL
- ⏳ Git: status, staging, diff, commit, history, branches, conflicts
- ⏳ Project search & replace (regex)
- ⏳ tree-sitter highlighting for the priority languages
- ⏳ LSP client: completion, hover, go-to-definition, references, rename, diagnostics, formatting
- ⏳ DAP debugger: breakpoints, stepping, variables, watch, call stack
- ⏳ Task runner

## Phase 4 — Plugin ecosystem
- ⏳ WIT API `ember:plugin@0.1`, plugin host, permission broker
- ⏳ `.ember-plugin` packaging, signing, verification
- ⏳ Marketplace UI + registry client
- ⏳ Sideloading: file, folder, Git URL, direct URL
- ⏳ Rust plugin SDK + `ember-plugin` CLI + example plugin

## Phase 5 — Official plugins
- ⏳ Discord Rich Presence (privacy-first defaults)
- ⏳ Claude assistant: chat, diffs, agent mode, tool approval
- ⏳ Multi-account management + failover on hard quota
- ⏳ Additional providers: OpenAI, Gemini, OpenRouter, Ollama

## Phase 6 — Performance & compatibility
- ⏳ Benchmark suite vs VS Code (see `PERFORMANCE.md`)
- ⏳ Large-workspace and large-file testing
- ⏳ VS Code settings/keybinding import
- ⏳ VS Code extension compatibility study (Open VSX only)

## Phase 7 — Release preparation
- ⏳ Windows installer (MSIX/MSI), Linux packages, macOS bundle
- ⏳ Release CI that builds signed update packages as **draft** releases (publishing stays manual)
- ⏳ Release process (publishing requires owner approval)
