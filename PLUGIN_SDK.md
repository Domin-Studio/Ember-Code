# Plugin SDK

> **Status: plugin API 0.7, the `ember-plugin` tool and `.ember-plugin` packages work.** Plugins load, ask for permission, add palette commands and status-bar text, read files in the open folder and their own settings, show a Discord presence, start programs in a terminal tab, make HTTPS requests to the hosts they name, keep secrets in the system's credential store and show a panel in the sidebar. Plugins built for API 0.1 still load.

Plugins are **WebAssembly components** implementing the `ember:plugin` WIT world in [`sdk/wit/ember-plugin.wit`](sdk/wit/ember-plugin.wit) ([ADR-0002](docs/adr/0002-plugin-runtime-wasm.md)).

## Security model
- **No WASI.** A plugin has no files, network, clock or environment of its own; it can only call the functions in the WIT `host` interface.
- **Permissions** come from `plugin.toml` and are shown to the user before the plugin first runs (again whenever the version or permissions change). Calls without the permission are refused and logged.
- **File access** (`workspace.read`) is confined to the open folder: absolute paths, `..` and symlinks pointing outside are rejected.
- **Limits:** 64 MB of memory per plugin and a fuel budget per call. A runaway plugin is stopped with an error instead of freezing Ember Code. Plugin code runs on a background thread.

## API 0.2
| Host function | Permission |
|---|---|
| `log(message)` | none |
| `notify(message, is-error)` | none (max 3 per call) |
| `set-status(text)` | `ui.statusbar` |
| `active-file() -> option<string>` | `workspace.read` |
| `read-file(path) -> result<string, string>` | `workspace.read` |

New in 0.2, the `integrations` interface:

| Host function | Permission |
|---|---|
| `get-config(key) -> option<string>` | none: the plugin's own `[plugins."<id>"]` table in `settings.toml` |
| `workspace-name() -> option<string>` | `workspace.read` |
| `discord-set-activity(client-id, details, state)` | `ipc:discord`; the host talks to the local Discord app, the plugin never sees the socket. `client-id` is the numeric application ID; texts are cut to 128 characters |
| `discord-clear()` | `ipc:discord` |
| `open-terminal(title, program, args)` | `terminal.run`; opens a terminal tab running `program` (looked up on PATH; `.cmd`/`.bat` run through `cmd.exe`). The user sees the tab and the program |

| Plugin export | Called |
|---|---|
| `activate() -> list<command>` | once after loading; commands need `ui.commands` |
| `run-command(id)` | when the user picks one of its commands in the palette |
| `active-file-changed(path)` | when the active editor changes |

## API 0.3: language features
- `find-files(pattern, limit) -> list<string>` (in `integrations`, needs `workspace.read`): files in the
  open folder matching a glob such as `**/*.{css,scss}`, with relative paths. Files ignored by `.gitignore`
  are skipped, and at most 2000 are returned.
- A plugin built for the **`language-extension`** world also exports `language`:

| Export | Called |
|---|---|
| `languages() -> list<string>` | once after `activate`: the language ids it answers for |
| `definition(path, text, line, column) -> list<location>` | Go to Definition (F12), when the language server finds nothing |
| `hover(path, text, line, column) -> option<string>` | on hover, shown with the language server's text |

Positions are 0-based lines and columns counted in characters. Paths are relative to the open folder.
Plugins that don't export `language` keep working unchanged.

## API 0.4: platform and lists of places
- `platform() -> string` (in `integrations`, always allowed): `"windows"`, `"macos"` or `"linux"`, so a
  plugin can choose between, for example, PowerShell and `sh`.
- `show-locations(title, list<found>)` (needs `workspace.read`): shows places in the open folder in a
  list titled `title`. A `found` has a relative `path`, a 0-based `line` and character `column`, and the
  `text` shown for it. Choosing one opens the file there, like Find All References. At most 5000 items;
  paths that leave the folder are dropped. Used by Todo Tree.

Plugins built for API 0.1–0.3 keep working; set `plugin_api = "0.4"` in `[engines]` to use these.

## API 0.6: HTTP and secrets
Both are in `integrations`; set `plugin_api = "0.6"` in `[engines]` to use them.

**`fetch(http-request) -> result<http-response, string>`** makes an HTTP request on the plugin's behalf.
The plugin itself still has no sockets.
- It needs a `net:` permission for the URL's host:
  - `net:api.example.com` for that host;
  - `net:*.example.com` for its subdomains (not `example.com` itself);
  - `net:*` for any host. The user is shown "Connect to any website".

  The manifest is refused if a `net:` permission has a scheme, port or path.
- Only `https://` URLs are allowed, plus `http://` for `localhost` and `127.0.0.1`. Certificates are checked by the operating system.
- Methods: `GET`, `POST`, `PUT`, `PATCH`, `DELETE` and `HEAD`.
- Redirects aren't followed: the 3xx response comes back, so the plugin decides whether its permissions cover the new host.
- An HTTP error status is a response, not an error.
- Limits: 20 s per request, 8 MB per response, 20 requests per call into the plugin.
- Every request is written to the log with its host, status, size and time. Refused requests are logged too.

```rust
let r = integrations::fetch(&integrations::HttpRequest {
    method: "GET".into(),
    url: "https://api.example.com/v1/status".into(),
    headers: vec![("Accept".into(), "application/json".into())],
    body: None,
})?;
```

**Secrets** (permission `secrets`) are kept per plugin, so one plugin can't read another's:

| Function | Does |
|---|---|
| `secret-get(key) -> result<option<string>, string>` | reads a secret |
| `secret-set(key, value) -> result<_, string>` | stores it (at most 2048 bytes) |
| `secret-delete(key) -> result<_, string>` | removes it |

Keys are 1–64 letters, digits, `.`, `_` or `-`. Secrets are stored:
- on Windows, in the Credential Manager (as `<key>.ember-code.plugin.<plugin id>`);
- on macOS, in the login Keychain (service `ember-code.plugin.<plugin id>`);
- on Linux, in `~/.config/ember-code/plugin-secrets.toml`, readable only by you. It isn't encrypted: no keyring daemon is assumed.

## API 0.7: panels
**`set-panel(title, list<panel-item>)`** (in `integrations`, permission `ui.panel`) shows the plugin's panel
in the **Plugins** view of the sidebar. The view's activity-bar button (a plug) appears once any plugin
shows a panel. Calling it again replaces the rows; an empty title hides the panel.

A `panel-item` has:
- `label`: the row's text (newlines become spaces);
- `description`: muted text after the label, may be empty;
- `depth`: indentation, 0 for the top level (at most 8);
- `command`: passed to the plugin's `run-command` when the row is clicked. Use any text the plugin
  understands, such as `open:3`. An empty command makes the row not clickable.

At most 2000 rows. Panels are lists, not custom drawing: plugins can't put their own widgets or HTML in the UI.

```rust
integrations::set_panel("Tasks", &[integrations::PanelItem {
    label: "Build".into(),
    description: String::new(),
    depth: 0,
    command: "run:build".into(),
}]);
```

Set `plugin_api = "0.7"` in `[engines]` to use it.

## Snippets (API 0.5)
A plugin can bring snippets, with no code, as JSON files in VS Code's snippet format:

```toml
[[snippets]]
languages = ["javascript", "typescript"]
path = "snippets/node.json"
```

```jsonc
{
  "Event handler": {
    "prefix": ["on", "event"],
    "body": ["client.on('${1:ready}', (${2:client}) => {", "\t$0", "});"],
    "description": "discord.js event handler"
  }
}
```

- When the word being typed starts a snippet prefix, the snippet is offered; it is also listed after
  `Ctrl+Space`, next to the language server's suggestions.
- `$1`, `${1:default}`, `${1|a,b|}`, `$0` and nested placeholders are supported. A repeated `$1` mirrors
  the first one and is edited with it. `$TM_FILENAME`, `$TM_FILENAME_BASE` and `$TM_SELECTED_TEXT` are
  filled in, and other variables use their default.
- After inserting, the first placeholder is selected. Tab and Shift+Tab move between placeholders, and
  Escape or moving away ends the snippet.
- Tabs in a body become the user's indentation, and each line after the first gets the current line's
  indentation.
- Snippet files must be relative `.json` paths in the plugin, at most 32 per plugin. They are packed
  with it. Language-server snippets get the same tab stops.

## Settings
A plugin declares its settings in `plugin.toml`. They appear in **Settings → Plugins → <plugin name>**
with a switch, text box or drop-down, and are saved under `[plugins."<plugin id>"]` in the user's
settings.toml. When a value changes the plugin is restarted, so `get-config` returns the new value.

```toml
[[settings]]
key = "client_id"            # lowercase letters, digits and _
type = "string"              # "boolean", "string" or "choice"
title = "Application ID"     # up to 60 characters
description = "From the Discord Developer Portal."   # optional, up to 300
default = ""                 # optional; must match the type

[[settings]]
key = "mode"
type = "choice"
title = "Mode"
options = ["fast", "thorough"]   # required for choice; the default is the first option
```

`get-config` returns the user's value, or the declared default. At most 32 settings.

## Language servers and formatters
A plugin can bring a language server or a formatter program with no code at all: leave out `entry`
and declare them in `plugin.toml`. Each program needs a `process:<command>` permission, and the
command is a program name that Ember Code finds in the project's `node_modules/.bin` first, then on PATH.

```toml
permissions = ["process:vscode-eslint-language-server", "process:prettier"]

[[language_servers]]
name = "ESLint"
command = "vscode-eslint-language-server"
args = ["--stdio"]
languages = ["javascript", "typescript"]
additional = true        # runs next to the language's main server (a linter) instead of replacing it
install = "npm install --save-dev vscode-langservers-extracted"   # shown when it's missing

[language_servers.configuration]   # answers workspace/configuration
workspaceFolder = { name = "${rootName}", uri = "${rootUri}" }   # also ${rootPath}
nodePath = "${null}"               # JSON null, which TOML can't write

[[formatters]]
name = "Prettier"
command = "prettier"
args = ["--stdin-filepath", "${file}"]   # the document arrives on stdin; stdout is the result
languages = ["javascript", "css", "markdown"]
```

A language can have one main server and any number of additional ones. Their problems are shown
together, and code actions are offered from all of them. A plugin's formatter takes over
*Format Document* (and format on save) for its languages. A formatter that runs longer than 10 seconds
is stopped, and the file is still saved.

## File icon themes
A plugin can bring file and folder icons (SVG or PNG files in the plugin, drawn in full colour).
Users pick a theme in **Settings → Workbench → File icon theme**.

```toml
[icon_theme]
name = "My Icons"
file = "icons/file.svg"            # files that match nothing else
folder = "icons/folder.svg"
folder_open = "icons/folder-open.svg"

[icon_theme.extensions]            # without the dot; the longest match wins ("d.ts" before "ts")
ts = "icons/typescript.svg"
"d.ts" = "icons/typescript-def.svg"

[icon_theme.file_names]            # case-insensitive
"package.json" = "icons/package.json.svg"

[icon_theme.folder_names]
src = "icons/folder-src.svg"

[icon_theme.folder_names_open]     # optional; falls back to folder_names
src = "icons/folder-src-open.svg"
```

Icon files are packed with the plugin. Paths must be relative `.svg` or `.png` files inside it.

### Import a VS Code icon theme
`ember-plugin import-icons` turns an unpacked VS Code icon theme extension (the folder with its
`package.json`) into a plugin folder:

```sh
ember-plugin import-icons ./vscode-icons yourname.vscode-icons out/vscode-icons
ember-plugin import-icons ./material-icon-theme yourname.material-icons --theme material-icon-theme
```

`--theme` picks one theme when the extension has several (the first is used otherwise). The default,
file, folder and open-folder icons, file extensions, file names and folder names are converted, with
their SVG or PNG files. Left out, and counted in the summary: font icons, `languageIds` mappings (Ember
picks icons by name) and the light and high-contrast variants. A theme may have at most 20 000 mappings.

The extension's licence is copied to `LICENSE-ICONS`. Check that it allows the icons to be
redistributed before you publish the plugin.

## Write a plugin (Rust)
The `ember-plugin` tool (in this repository: `cargo install --path crates/ember-plugin-cli`) does the steps:

```sh
rustup target add wasm32-unknown-unknown
ember-plugin new acme.hello      # a project with plugin.toml, src/lib.rs and the WIT file
cd hello
ember-plugin build               # cargo build for wasm32, copied to plugin.wasm
ember-plugin package             # checks that it loads, writes acme.hello-0.1.0.ember-plugin
```

Install it with **Plugins: Install from Package File…** (or **Install from Folder…** for the project folder
while developing). A complete example: [`sdk/examples/word-count`](sdk/examples/word-count) — the active
file's word count in the status bar. Ember Code turns the module into a component itself, so no extra tools
are needed.

## Packages and signatures
- A **`.ember-plugin`** file is a zip of `plugin.toml`, the entry `.wasm` and optional `README.md`,
  `LICENSE*`, `CHANGELOG.md` and `icon.png`. Ember Code refuses packages with unsafe paths, more than 64
  files or more than 64 MB.
- **Signing** (for the registry): `ember-plugin keygen signing.key` once (keep the key private, out of
  Git), then `ember-plugin sign <package> signing.key` prints the `sha256`, `size`, `signature` and
  `signing_key` fields for `registry/index.json` — an ed25519 signature over the package's SHA-256 (hex).
  `ember-plugin verify <package> <signature> <public-key>` checks one.
- **Sideloading:** a package file, a folder, or **Plugins: Install from URL…** with an `https://` address of
  a `.ember-plugin` file or of a Git repository whose top level holds `plugin.toml` and the built `.wasm`.
  Sideloaded plugins are not signature-checked, and like every plugin they show their permissions and wait
  for your approval before they first run.

The manifest format is specified in [Ember-Code-Plugins/schemas](https://github.com/Domin-Studio/Ember-Code-Plugins/tree/main/schemas).
