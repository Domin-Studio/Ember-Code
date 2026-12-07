# Can Ember Code use VS Code extensions? (study, 2026-12-07)

**Short answer:** Ember Code won't run VS Code extensions. It covers most of what the popular ones do
in three other ways:
- by running the same language servers and debug adapters directly;
- by importing their declarative parts (snippets today; icon themes and colour themes next);
- by native Ember plugins for the rest.

This study measures how far that gets, using the 100 most downloaded extensions on
[Open VSX](https://open-vsx.org). Open VSX is the open registry used by VSCodium and other VS Code forks;
the Microsoft Marketplace's terms don't allow other editors to use it, so it isn't considered.

## Method
1. `GET https://open-vsx.org/api/-/search?sortBy=downloadCount&sortOrder=desc&size=100`, on 2026-12-07.
2. For each result, download its `package.json` (the manifest) through the Open VSX API
   ([`openvsx/fetch_manifests.py`](openvsx/fetch_manifests.py)).
3. Classify each manifest by what Ember would need in order to give its users the same thing
   ([`openvsx/classify.py`](openvsx/classify.py)). The result is in
   [`openvsx/top100-2026-12-07.csv`](openvsx/top100-2026-12-07.csv); the manifests themselves aren't
   committed. The first matching rule wins:

| Kind | Rule | What Ember needs |
|---|---|---|
| `pack` | only lists other extensions | its members |
| `declarative` | no code (`main`/`browser`), only contributions | a converter |
| `custom-ui` | webview views, custom editors or notebooks | a web runtime in the editor |
| `lsp+dap` | depends on `vscode-languageclient` and contributes debuggers | its language server and debug adapter |
| `lsp` | depends on `vscode-languageclient` | its language server |
| `dap` | contributes debuggers | its debug adapter |
| `api` | any other code | the VS Code extension API |

Limitations: the classification reads manifests, not code. An `lsp` extension may also have its own
commands and UI. An `api` extension may wrap a command-line tool. Download counts are Open VSX's and
include automated installs. Treat the shares below as rough.

## Results

| Kind | Extensions | Share of the 100's downloads |
|---|---|---|
| `custom-ui` | 31 | 26.6 % |
| `lsp` | 22 | 22.8 % |
| `api` | 29 | 20.1 % |
| `lsp+dap` | 7 | 19.8 % |
| `dap` | 5 | 6.6 % |
| `declarative` | 6 | 4.0 % |

Other counts across the 100:
- 35 contribute TextMate grammars;
- 34 add tree views;
- 84 have settings;
- 3 contribute colour themes and 3 icon themes.

## What it means for Ember

### Language servers and debug adapters: about half of the downloads
`lsp`, `lsp+dap` and `dap` together are **34 extensions and about 49 % of the downloads**. For these,
the extension mostly starts a server and passes settings to it, and Ember's LSP and DAP clients can talk
to the same servers:
- **Already found on PATH:** rust-analyzer, clangd, pyright/basedpyright, gopls,
  typescript-language-server and the vscode-langservers (HTML, CSS, JSON, ESLint).
- **Other servers** (Pyrefly, Ruby LSP, YAML, Tailwind, Terraform, Prisma, Intelephense, XML, Svelte,
  Angular): Ember's `[lsp.<name>]` settings can add them (command, arguments, languages, settings,
  initialization options), and a plugin can bundle that setup.
- **Debuggers already built in:** debugpy, lldb-dap, CodeLLDB and gdb. Others work through a custom
  adapter command.

What doesn't come along is each extension's own UI: Go's test explorer, the Java project views and
rust-analyzer's extra commands. Those need native Ember plugins (the panels in plugin API 0.7 cover
simple tree-like lists).

The gap worth closing first is the **JavaScript debugger** (`ms-vscode.js-debug`). It's a DAP server
but is packaged for VS Code. Running it standalone (its `dapDebugServer.js`) is the next debugger to try.

### Declarative content: small share, cheap to support
- **Snippets** (VS Code JSON format) work today through plugins (API 0.5).
- **Icon themes:** VS Code's `iconDefinitions`, `fileExtensions`, `fileNames` and `folderNames` map
  one-to-one onto Ember's `[icon_theme]`. `ember-plugin import-icons` converts them (tested on
  vscode-icons: 1032 icons, 3528 mappings; Material Icon Theme: 1136 icons, 12 939 mappings). Publishing
  the result is only allowed if the theme's licence lets the icons be repackaged.
- **Colour themes:** Ember's themes are built in, and plugins can't add one yet. VS Code themes map
  well:
  - workbench `colors` → Ember's UI colours;
  - `tokenColors` scopes → tree-sitter capture names, approximately.
  This needs a theme contribution in the plugin API first.
- **TextMate grammars** (35 of the 100) are **not supported** and won't be: Ember highlights with
  tree-sitter. Languages without a built-in grammar stay plain text until a tree-sitter grammar is added.
- **Language packs** use VS Code's string ids, which don't apply to Ember's UI. Ember has its own 15 locales.

### Custom UI and the extension API: not portable
`custom-ui` and `api` are **60 extensions and about 47 % of the downloads**. Most of their value is
built on VS Code's own interfaces, such as webviews, notebooks, SCM and comment threads, run by a
Node.js extension host. Examples are GitLens, Jupyter, the AI assistants, Thunder Client and the
GitHub and GitLab extensions.

Running them would mean reimplementing the VS Code API and embedding a browser engine and Node.js. That
goes against Ember's main goals:
- **Security.** Ember plugins run in a WebAssembly sandbox with the permissions the user approved.
  VS Code extensions get full access to files, processes and the network.
- **Size and memory.** Ember is a single native binary that idles at about 75 MB.

Instead, the most used ones get native equivalents:

| VS Code extension | In Ember |
|---|---|
| Claude Code | built-in Claude panel |
| Prettier, ESLint, Python, CSS Peek | official Ember plugins |
| vscode-icons, Material Icon Theme | Ember Icons plugin (its own art) |
| Git basics (part of GitLens) | built in: inline blame for the cursor line, file history, side-by-side diff, merge conflicts |
| Live Server | planned plugin |
| Error Lens | built in (`editor.inline_diagnostics`) |
| EditorConfig | built in |
| Vim | not planned yet |

## Decision
1. No VS Code extension host. This won't change without a new ADR.
2. Make language servers and debug adapters easy to add. A plugin that only declares `[lsp.*]` or a
   debug adapter needs no code, which is already possible for language servers.
3. Converters in `ember-plugin` for the parts that are only data. Icon themes come first. Colour themes
   follow once plugins can contribute them.
4. Use this study's ranking to decide which native plugins to write next.

## Rerunning
```sh
curl -s "https://open-vsx.org/api/-/search?sortBy=downloadCount&sortOrder=desc&size=100" -o top100.json
python -I docs/research/openvsx/fetch_manifests.py top100.json manifests 100
python -I docs/research/openvsx/classify.py top100.json manifests classified.json
```
