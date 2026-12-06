# Plugin SDK

> **Status: plugin API 0.1 works; tooling is minimal.** Plugins load, ask for permission, add palette commands and status-bar text, and read files in the open folder. Panels, settings, HTTP, secrets, packaging (`.ember-plugin`) and the marketplace come next (see the roadmap).

Plugins are **WebAssembly components** implementing the `ember:plugin` WIT world in [`sdk/wit/ember-plugin.wit`](sdk/wit/ember-plugin.wit) ([ADR-0002](docs/adr/0002-plugin-runtime-wasm.md)).

## Security model
- **No WASI.** A plugin has no files, network, clock or environment of its own; it can only call the functions in the WIT `host` interface.
- **Permissions** come from `plugin.toml` and are shown to the user before the plugin first runs (again whenever the version or permissions change). Calls without the permission are refused and logged.
- **File access** (`workspace.read`) is confined to the open folder: absolute paths, `..` and symlinks pointing outside are rejected.
- **Limits:** 64 MB of memory per plugin and a fuel budget per call. A runaway plugin is stopped with an error instead of freezing Ember Code. Plugin code runs on a background thread.

## API 0.1
| Host function | Permission |
|---|---|
| `log(message)` | none |
| `notify(message, is-error)` | none (max 3 per call) |
| `set-status(text)` | `ui.statusbar` |
| `active-file() -> option<string>` | `workspace.read` |
| `read-file(path) -> result<string, string>` | `workspace.read` |

| Plugin export | Called |
|---|---|
| `activate() -> list<command>` | once after loading; commands need `ui.commands` |
| `run-command(id)` | when the user picks one of its commands in the palette |
| `active-file-changed(path)` | when the active editor changes |

## Write a plugin (Rust)
See the complete example in [`sdk/examples/word-count`](sdk/examples/word-count): it shows the active file's word count in the status bar.

```sh
rustup target add wasm32-unknown-unknown
cd sdk/examples/word-count
cargo build --release --target wasm32-unknown-unknown
```

Then make a folder with `plugin.toml` and the built `word_count.wasm` renamed to `plugin.wasm`, and run **Plugins: Install from Folder…** in the command palette. Ember Code turns the module into a component itself, so no extra tools are needed.

The manifest format is specified in [Ember-Code-Plugins/schemas](https://github.com/Domin-Studio/Ember-Code-Plugins/tree/main/schemas).
