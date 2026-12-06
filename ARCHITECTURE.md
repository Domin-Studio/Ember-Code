# Ember Code — Architecture

_Status: proposal v1 (2026-12-06). Decisions marked **[ADR]** are recorded in `docs/adr/`._

## Goals that drive the design

1. **Native and measurable.** No browser engine. Every performance claim is backed by a benchmark in `PERFORMANCE.md`.
2. **Contained plugins.** A plugin can only do what its manifest declares and the user approved (see [pain points P2/P3](docs/research/VSCODE_PAIN_POINTS.md)).
3. **Standard protocols over reinvention.** LSP for language intelligence, DAP for debugging, tree-sitter for syntax, Git's own formats.
4. **AI is optional and provider-neutral.** Nothing AI-related runs until the user installs a provider plugin.
5. **UI-independent core.** Everything except `ember-app`/`ember-ui` compiles and is tested without a window, so the UI framework can be replaced without rewriting the IDE.

## Technology decisions

| Area | Choice | Why | Alternatives rejected |
|---|---|---|---|
| UI **[ADR-0001]** | **GPUI** (Zed's GPU UI framework) | The only Rust UI framework proven by a full-scale code editor; GPU text rendering; Windows/macOS/Linux back ends; Apache-2.0 | **iced 0.14** — stable releases, but unproven for IDE-scale text; **egui** — immediate mode redraws and a weaker text/IME story; **Tauri** — the editor would be JavaScript (CodeMirror/Monaco); **custom wgpu** — years of work before the first useful feature |
| Text buffer | `ropey` rope + our own selection/transaction layer | O(log n) edits, line indexing, proven in Helix/Lapce | piece table (fine, but rope is better tested in Rust) |
| Syntax | `tree-sitter` (incremental) | Fast incremental parses, highlight queries shared across editors | TextMate grammars (regex-based, slow on large files) |
| Language intelligence | LSP client in `ember-lsp` | Reuses rust-analyzer, tsserver, pyright, clangd, gopls… | writing our own analysers (no) |
| Debugging | DAP client in `ember-dap` | Reuses codelldb, debugpy, js-debug, delve, netcoredbg | — |
| Terminal | `portable-pty` + `alacritty_terminal` (VT parser/grid) | ConPTY on Windows; battle-tested emulator core | writing a VT parser |
| Git | `git` CLI for everything (v1); `gix` for hot reads later if status latency needs it | the CLI respects the user's hooks, credential helpers, signing and config exactly; reads run off the UI thread, `GIT_TERMINAL_PROMPT=0`, no console windows | libgit2 (C dependency, diverges from git CLI behaviour) |
| Search | `ignore` + `grep-searcher`/`grep-regex` (ripgrep's crates) | Same engine as ripgrep; respects .gitignore | — |
| Plugins **[ADR-0002]** | **WebAssembly Component Model on Wasmtime**, API defined in WIT | Sandboxed by construction, language-agnostic (Rust, C, Go, JS via componentize), per-instance memory/CPU limits | native dylibs (no isolation, ABI breakage); Node extension host (the VS Code problem) |
| Settings | TOML files, typed schema in Rust | Human-friendly, comments allowed, schema generates the settings UI | JSON (no comments) |
| Async | `smol`/GPUI executors in the UI; background thread pools for CPU work | Avoid two async runtimes in the UI process | tokio everywhere (allowed in isolated crates such as the LSP transport) |

**GPUI risk and mitigation.** GPUI is pre-1.0 and its crates.io release (0.2.2) lags behind Zed's in-tree code. We pin an exact version, keep all GPUI usage inside `ember-app` and `ember-ui`, and track the announced standalone GPUI release. Because the core is UI-independent, a UI migration is contained.

## Process model

```
┌────────────────────────────── ember (one process) ──────────────────────────────┐
│ UI thread (GPUI)          │ background executors        │ plugin host            │
│  workspace, panes, editor │  file watcher, indexer,     │  Wasmtime engine       │
│  views, command palette   │  search, git status,        │  one Store per plugin  │
│                           │  tree-sitter parses         │  (memory cap, epochs)  │
└───────────────┬───────────┴──────────────┬──────────────┴───────────┬────────────┘
                │ stdio JSON-RPC           │ stdio / TCP              │ ConPTY / pty
         language servers            debug adapters               shells
```

- The UI thread never does I/O or parsing; work is spawned onto background executors and results are applied on the next frame. Every long task is cancellable via a `CancellationToken` tied to the view that requested it.
- Language servers and debug adapters are external processes (that's the protocol). They start lazily on the first file of a language and stop after an idle timeout.

## Crate map (Ember-Code repo)

```
crates/
  ember-app/          binary `ember`: GPUI entry point, window, app state wiring
  ember-ui/           GPUI components: workspace, panes, tabs, explorer, palette, status bar
  ember-core/         ids, command registry, keymap model, event bus, cancellation
  ember-text/         rope buffer, selections & multi-cursor, transactions, undo/redo, search
  ember-syntax/       language registry, tree-sitter highlighting, bracket matching, folding
  ember-settings/     typed settings, layered TOML (default → user → workspace → profile)
  ember-theme/        theme model; Ember Dark / Light / Midnight; theme files from plugins
  ember-project/      workspace folders, file tree, watcher, fuzzy file finder, file operations
  ember-search/       project-wide search & replace (ripgrep crates)
  ember-lsp/          LSP client: transport, capabilities, requests, diagnostics store
  ember-dap/          DAP client: breakpoints, stack, variables, stepping
  ember-terminal/     PTY + VT emulation, shell profiles, task integration
  ember-git/          repository model, status, diff, staging, history, branch ops
  ember-plugin-host/  Wasmtime host, WIT bindings, permission broker, plugin lifecycle
  ember-marketplace/  registry client, package format, signature & integrity checks, installer
  ember-ai/           provider trait, conversation model, account manager, failover policy
  ember-updater/      in-app updates from GitHub Releases: check, download, verify, stage, apply
sdk/
  wit/                ember:plugin WIT world (the versioned plugin API)
  ember-plugin-sdk/   guest-side Rust SDK (macros + safe wrappers)
  ember-plugin-cli/   `ember-plugin new | build | pack | sign | validate | dev`
```

Dependency rule: lower crates never depend on higher ones; nothing below `ember-ui` depends on GPUI. CI enforces this with `cargo tree`.

## Editor core (`ember-text`)

- `Buffer`: rope + line-ending mode + encoding + version counter.
- `Selection`/`SelectionSet`: anchor/head pairs; multi-cursor is the default representation (one cursor = a set of one).
- `Transaction`: a list of `(range, replacement)` edits applied atomically; returns the inverse transaction → undo/redo stack with time-based grouping.
- All positions are char offsets internally (what `ropey` indexes natively), with conversions to (line, UTF-16 column) for LSP and to byte offsets for text shaping in the UI.

## Plugin system

### Package format: `.ember-plugin`

A zip archive with:
```
plugin.toml          manifest (schema: Ember-Code-Plugins/schemas/manifest.schema.json)
plugin.wasm          WASM component (optional — theme/icon/grammar-only plugins have none)
assets/              icons, themes, grammars, screenshots
SIGNATURE            optional ed25519 signature over the SHA-256 of the canonical archive
```

### Permissions (capabilities)

Declared in `plugin.toml`, shown to the user at install, enforced by the host:

| Permission | Grants |
|---|---|
| `workspace.read` / `workspace.write` | file access limited to the open workspace folders |
| `fs.read:<path>` | read outside the workspace (explicit path) |
| `net:<host>` | HTTPS to the listed hosts only (the host performs the request) |
| `process:<program>` | spawn a named program (e.g. `git`, `cargo`) — user-confirmed on first use |
| `ipc:discord` | local Discord RPC socket / named pipe |
| `secrets` | store/retrieve secrets in the OS keychain, namespaced per plugin |
| `ui.panel`, `ui.statusbar`, `ui.commands`, `ui.modal` | UI contribution points |
| `terminal.run` | run commands in a visible terminal (always user-approved) |

A plugin's WASM imports are linked only for granted capabilities. An ungranted capability has no import to call.

### Trust levels

`official` (signed by the Domin-Studio key and listed in the official registry) · `verified-publisher` (later) · `third-party` (marketplace or sideloaded, unsigned or signed by an unknown key). The UI always shows the trust level. Sideloading is supported (local `.ember-plugin`, folder, Git URL, direct URL) and always shows the full permission prompt — nothing runs silently.

### Registry

`Ember-Code-Plugins/registry/index.json` is the source of truth: plugin id → versions → download URL + SHA-256 + signature + compatibility. Ember Code fetches it over HTTPS and caches it, and works fully offline without it.

## AI architecture (`ember-ai`)

- `Provider` trait: `stream_chat(request, cancel) -> Stream<Event>`, `models()`, `classify_error(err) -> ErrorClass`.
- `ErrorClass`: `RateLimited { retry_after }` (transient — wait, never rotate), `QuotaExhausted` (out of credit or spend cap — eligible for failover), `AuthFailed`, `Overloaded`, `Other`.
- `AccountManager`: N accounts per provider; each account has a status, last-used time and last error. On `QuotaExhausted`, it marks the account exhausted until the user resets it or a reset time is known, picks the next available account, resumes the conversation from the last complete message, and emits a user notification.
- Credentials live in the OS keychain (`keyring` crate), never in settings files.
- Claude authenticates with Console API keys only. Consumer subscription OAuth is not permitted for third-party tools.

## In-app updates (`ember-updater`)

Users update from inside Ember Code; they never need to re-download the installer.

1. **Check.** On startup (after the first frame, in the background) and every 6 h, the updater calls `GET https://api.github.com/repos/Domin-Studio/Ember-Code/releases` (unauthenticated, ETag-cached to stay inside GitHub's rate limit) and filters by the user's channel: `stable` (non-prerelease) or `preview` (prerelease).
2. **Select.** Each release carries an `update-manifest.json` asset: version, minimum version it can update from, and per-platform package name + SHA-256 + size. A release is offered only if its SemVer is newer than the running version.
3. **Verify.** The manifest has an ed25519 signature (`update-manifest.json.sig`). The public key is compiled into the app, and the private key is held only by the release owner. A package is used only if the signature verifies **and** the downloaded file matches the SHA-256. Anything else is discarded and reported. Downloading over HTTPS alone is not trusted.
4. **Stage.** The package downloads in the background (resumable) into the app's data directory.
5. **Apply.** Only when the user clicks *Restart to Update* (after a prompt if files are unsaved). The running executable is renamed to `<exe>.old` (Windows allows renaming a running executable), the new one is copied into place, and the app restarts into the same folder. The new version counts its launches; running for 10 s or quitting cleanly confirms it and deletes the backup. After 2 unconfirmed launches, the next launch restores the backup, restarts into it and tells the user.
6. **Controls.** Settings: `update.channel = "stable" | "preview" | "none"` and `update.auto_download = true|false`. Commands: *Check for Updates*, *Restart to Update*, *Release Notes* (opens the GitHub release).
7. **Who updates.** Only official builds (compiled by the release workflow with `EMBER_OFFICIAL_BUILD=1`) replace themselves; builds from source never do.

The HTTP client is `ureq` on rustls with the `ring` provider (the same TLS stack GPUI already links), with certificates checked by the OS verifier. Maintainer steps: [`docs/maintainers/releasing.md`](docs/maintainers/releasing.md).

Publishing a release (which is what makes an update available) always stays a manual, owner-approved step. CI only builds and signs release *drafts*.

## Security boundaries

- Plugins: WASM sandbox + capability linking + per-plugin memory cap + epoch interruption.
- Secrets: OS keychain only; redacted from logs.
- Network: plugins never open sockets directly; the host performs allow-listed HTTPS requests.
- Updates: signed update manifests (ed25519), verified before install.
- Workspace trust: opening an untrusted folder disables workspace-defined tasks, debug configurations and plugin auto-activation until the user trusts the folder.

## Repositories

| Repo | Purpose |
|---|---|
| `Ember-Code` | the IDE, plugin SDK and all documentation (`docs/`) |
| `Ember-Code-Plugins` | official plugin sources, registry index, manifest schema |

**Ember Code lives on GitHub only.** There is no separate website: downloads are GitHub Releases on `Ember-Code` (which also feed the in-app updater), the marketplace is the `Ember-Code-Plugins` registry browsed inside the IDE, and documentation lives in `docs/` of this repository.

The plugin SDK stays in `Ember-Code` (not its own repo) so the WIT API and the host change in the same PR. It can be split out later if third-party release cadence requires it.
