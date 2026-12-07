# Changelog

All notable changes are documented here. Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versioning: [SemVer](https://semver.org/).

## [Unreleased]
### Added
- `ember-bench`: repeatable timings of the editor core on large generated inputs (100 MB of text, a 10 MB line,
  4 MB of Rust, a 100 000-file project). Results and the comparison with ripgrep are in `PERFORMANCE.md`.
- **`ember-plugin import-icons`** converts a VS Code file icon theme (such as vscode-icons or Material Icon
  Theme) into an Ember Code plugin: icons, file extensions, file names and folder names. Font icons,
  `languageIds` and light variants are left out and counted. Themes may now have up to 20 000 mappings.
- **Plugin API 0.6**: plugins can make HTTPS requests to the hosts their `net:` permissions name (`fetch`) and
  keep secrets such as API tokens in the system's credential store (`secret-get`, `secret-set`, `secret-delete`;
  permission `secrets`). Windows uses the Credential Manager, macOS the Keychain, and Linux a file only you can read.
  Requests are logged, and redirects aren't followed. A manifest asking for `net:` with a URL, port or path is refused.
- **Problems from task output**: tasks with a problem matcher have the errors and warnings they print put in
  the Problems list and underlined in their files, replaced on each run. Built in: `$rustc` (Clippy too),
  `$tsc`, `$tsc-watch`, `$gcc` (Clang too), `$go`, `$eslint-stylish`, `$eslint-compact`, or your own regular
  expression in `.ember/tasks.toml`. Cargo tasks and `package.json` scripts running `tsc` or `eslint` get one
  automatically. **Background tasks** (watchers) take their problems from the last finished run, between a
  `begins` and an `ends` line.
- **Problems** (`Ctrl+Shift+M`, or click the error/warning counts in the status bar): every problem the language
  servers report, grouped by file with a count per file, errors first. Click a file to fold it and a problem to
  go there. The list shares the bottom panel with the terminal. The status bar now always shows the counts when a
  folder is open. VS Code's `workbench.actions.view.problems` shortcut is imported.
- **Semantic highlighting**: language servers that classify code (rust-analyzer, clangd, gopls, the TypeScript
  server…) colour it on top of the grammar, so parameters, constants, modules, macros and methods get their own
  colours. The colours move with the text while you type and are refreshed when the server has caught up; a
  server still loading the project is asked again. Punctuation and brackets keep the grammar's colours. Turn it
  off with `editor.semantic_highlighting` (VS Code's `editor.semanticHighlighting.enabled` is imported).
- **Language server settings** (`[lsp."<name>"]` in settings.toml): switch a server off, run a different
  program or arguments, pass `initialization_options`, answer its `workspace/configuration` requests
  (merged over the defaults), or add a server Ember doesn't know with `command` and `languages`. Saving a
  change restarts only that server. See the user guide's *Language servers* section.
- **Inlay hints** from the language server (inferred types, parameter names, return types) are drawn
  inside the code in a faded style. The cursor and selections skip over them, and they move with the text
  as you type until the server sends fresh ones. Servers that are still loading the project (rust-analyzer
  answers "content modified") are asked again a few times. Turn them off with `editor.inlay_hints`; an
  imported VS Code `editor.inlayHints.enabled` is honoured.
- **Go to Symbol in Workspace** (`Ctrl+T`): searches the symbols of the whole project as you type, using
  every running language server that supports it, and opens the chosen one. Each result shows its kind,
  the type or module it belongs to, and its file. A server only knows about its own language, so open a
  file of that language first. Imported VS Code shortcuts for `workbench.action.showAllSymbols` map to it.
- **Embedded languages are highlighted**: `<script>` and `<style>` in HTML, the HTML around PHP code, Markdown code blocks
  in their tagged language (` ```rust `, ` ```js `, ` ```sql ` …), and Markdown's emphasis, links and code spans. Also
  covered: JavaScript tagged templates (``css`…` `` and ``html`…` ``) and shell in Dockerfile `RUN` lines. Embedded code
  reparses incrementally as you type. It is skipped in files over 1 MB.
- **Kotlin, PowerShell and Dockerfile highlighting**. `Containerfile`, `Dockerfile.*` and `*.dockerfile` are recognised
  as Dockerfiles.
- **Merge conflicts in the editor**: conflict blocks are tinted, with the current change in green and the incoming
  change in blue. **Accept Current Change | Accept Incoming Change | Accept Both Changes** appear after each `<<<<<<<`
  line; clicking one keeps that side and removes the markers, as one undo step. The diff3 style (`|||||||` base section)
  works too. The same actions are commands for the conflict at the cursor, along with *Next/Previous Conflict*. VS Code's
  `merge-conflict.*` key bindings are imported.
- **Git: View File History** lists the commits that changed the current file, newest first, with their short
  hash, author and date. Renames are followed. Picking a commit opens what it changed in the file as a read-only diff.
- **Git: Open Changes Side by Side** shows the file at HEAD on the left and the working tree on the right,
  in two editor columns. Changed lines line up, with blank filler rows where one side has no matching line,
  and the two sides scroll together.
- **Outline** under the Explorer: the active file's symbols from its language server, nested, with the one
  the cursor is in highlighted. Click a symbol to select its name in the editor. It updates when you switch
  files and shortly after you stop typing, and fills in once a server that was still starting is ready.
  Click the title to fold the section away; folded, it sends no requests.
- **Multi-line commit messages**: in Source Control, Enter starts a new line in the message box and `Ctrl+Enter`
  commits. The box grows with the message up to 10 lines, then scrolls, and long lines wrap. Up/Down move
  between rows, Home/End go to the start or end of the line, and `Ctrl+Home`/`Ctrl+End` to the start or end
  of the message. Pasted text keeps its line breaks.
- **Split terminals**: `Ctrl+Shift+5` (or the split button) opens a new shell beside the current one, in the same
  tab. `Alt+Left` / `Alt+Right` move between panes. A tab with several panes shows their count, and closing a
  pane keeps focus in its tab.
- **Mouse reporting in the terminal**: programs that ask for the mouse (vim, htop, less, tmux, Midnight Commander…)
  get clicks, drags, motion and the wheel, in the classic, UTF-8 and SGR encodings xterm uses. Hold Shift to
  select text instead.
- **Search in the terminal** (`Ctrl+F` inside a terminal): searches the output and scrollback, with match case,
  whole word and regex. All matches on screen are highlighted, and Enter steps up through older output
  (Shift+Enter goes down), scrolling to each match. `Ctrl+F` used to be sent to the shell.
- **View: Split Editor Down** (`Ctrl+K Ctrl+\`) opens the active file in a new group below the current one.
  Editor groups are now arranged in columns of stacked groups. Drag the line between two stacked groups to
  resize them (each keeps at least 80 px), or double-click it to make the column's groups equal. Moving a
  tab past the last group still opens a new column on the right.
- **Preferences: Import VS Code Keyboard Shortcuts** translates your VS Code `keybindings.json` (about 70
  common commands, chords and removed defaults) into `keybindings.toml` after a preview, and applies it.
- **Claude panel** on the right (`Alt+Y`): a conversation with Claude Code about the open folder.
  Replies and tool use stream in, and each tool can be expanded to see its result. Edits and commands
  wait for **Allow** / **Allow edits this session** / **Deny**, with a −/+ preview of the change or the
  command. Modes: Ask first, Accept edits, Plan. The open file is attached as context. Stop and new
  conversation. The header shows the signed-in account, with **Switch account** and **Sign out** using
  Claude Code's own `claude auth` commands. Ember Code never handles login tokens. Claude Code is found
  on PATH, from its installer, or in the VS Code extension. See docs/user-guide/claude.md.
- Snippets with tab stops (plugin API 0.5). Plugins can ship snippet files in VS Code's JSON format (`[[snippets]]` in
  `plugin.toml`), which are offered while typing a prefix and with `Ctrl+Space`. After inserting one,
  Tab and Shift+Tab move between placeholders, and repeated placeholders are edited together.
  Language-server snippets get the same tab stops instead of plain text.
- EJS files (`.ejs`) are recognised and highlighted as HTML.
- **Go to Symbol in File** (`Ctrl+Shift+O`): the active file's functions, types, methods and fields from the
  language server, in document order with nested symbols indented. Type to filter, Enter to jump. Ember
  now asks servers for nested symbols, and flat lists from older servers work too.
- Editor groups can be resized: drag the line between two groups (each keeps at least 120 px); double-click
  it to make all groups equal. A new split takes half of the group it was split from.
- Bracket pair colours: `()`, `[]` and `{}` are coloured by nesting depth (three repeating colours per
  theme), as with VS Code's bracket pair colourisation. Brackets come from the syntax tree, so those in
  strings and comments are left alone. It works in every language with a grammar. Turn it off with
  `editor.bracket_colors` (**Settings → Editor → Bracket pair colours**).
- Plugin API 0.4: `platform()` and `show-locations(title, items)`. With `show-locations` a plugin can
  list places in the open folder (for example TODO comments), and choosing one opens the file there.
  Plugins built for earlier versions keep working.
- EditorConfig support, built in (the EditorConfig extension is one of the most installed in VS Code).
  `.editorconfig` files set indentation (`indent_style`, `indent_size`, `tab_width`) and save rules
  (`trim_trailing_whitespace`, `insert_final_newline`) for the files they cover, over the user's
  settings. Supports `root = true`, nested files and globs with `*`, `**`, `?`, `[…]` and `{a,b}`.
- Inline problems, as in the Error Lens extension. Each line with an error, warning or hint shows the most
  severe message after its end, in the problem's colour, with a light tint across the line. "(+2)" means
  more problems on that line. Inline blame steps aside on those lines. Turn it off with
  `editor.inline_diagnostics` (**Settings → Editor → Inline problems**).
- Keyboard shortcuts can be changed. **Preferences: Keyboard Shortcuts** (`Ctrl+K Ctrl+S`) lists every
  command with its shortcut and records new ones (single keys or two-step chords) without running
  them. **Remove** clears a shortcut and **Reset** restores the default. Shortcuts shared by several
  commands are pointed out. Changes go to `keybindings.toml`, which is applied when saved in the
  editor. The Command Palette shows the shortcuts actually in use.
- **Preferences: Import VS Code Settings** reads your VS Code (or VSCodium) `settings.json`, including
  comments and trailing commas. It shows which settings it will bring over and writes them into your Ember
  settings file after you confirm. Covered: font, size, line height, tabs, line numbers, cursor,
  word wrap, minimap, format on save, whitespace trimming, final newline, `files.exclude`, the
  built-in light and dark themes, terminal font size, scrollback and profile. Everything else is
  listed as skipped. Importing never switches telemetry on.
- Split editors: **View: Split Editor Right** (`Ctrl+\`) opens the active file in a new group beside
  it. Views of one file share its text, undo history and saved state; each keeps its own cursor and
  scroll position. Move tabs between groups with `Ctrl+Alt+Right/Left`, switch groups with
  `Ctrl+K Ctrl+Right/Left` or a click. Opening a file that is shown in another group adds a view of it.
- Programs plugins run in a terminal tab (Run Python File, Claude Code, …) keep the tab open after
  they end, with a footer saying so. Enter closes it. A plugin program given as a relative path
  (`.venv/bin/python`) is taken from the open folder.
- Plugin API 0.3: plugins can answer **hover** and **Go to Definition** (the `language-extension` world)
  and search the folder with `find-files`. Plugin hovers are shown together with the language server's,
  and plugin definitions are used when the server has none. This also works in files no server handles.
- File icon themes from plugins (`[icon_theme]`): full-colour icons by extension, file name and folder
  name (open and closed), chosen in **Settings → Workbench → File icon theme**. Used in the explorer,
  tabs, search, Source Control and breadcrumbs. Installing a plugin from a folder now packs it like a
  package, including icon files and code-less plugins.
- Plugins can bring language servers and formatters (`[[language_servers]]`, `[[formatters]]` in
  `plugin.toml`, gated by `process:<program>` permissions), with no code needed. A language can now have
  several servers (a linter such as ESLint next to TypeScript). Problems are merged and code actions come from all of them.
  Programs are found in the project's `node_modules/.bin` first.
- `editor.format_on_save`: formats with the plugin formatter or language server before writing.
- Pull diagnostics (LSP 3.17 `textDocument/diagnostic` and refresh). Ember now also tells servers it
  answers `workspace/configuration`. Problems show their rule, e.g. "(eslint: no-var)".
- Less, Vue and GraphQL files are recognized.
- Plugin settings: plugins declare `[[settings]]` in `plugin.toml` and get their own group under
  **Settings → Plugins** (switches, text boxes, drop-downs). Changes are saved under `[plugins."<id>"]`
  and the plugin restarts with them. Saving settings.toml in the editor now applies it immediately.
- Visual polish: file-type icons tinted per language (tabs, explorer, search, Source Control);
  redesigned tabs (accent bar, hover close, unsaved dot); breadcrumbs under the tab bar; short
  fade-and-slide entrance animations for toasts, the command palette, hover and completion popups
  and the explorer menu; recent folders on the welcome screen.
- Editor: indent guides, matching-bracket highlight, occurrence highlight for the word or selection
  under the cursor (`editor.occurrence_highlight`), rounded selections, and a smooth caret that
  glides on cursor moves but never while typing (`editor.smooth_caret`).
- Debugger (Debug Adapter Protocol, `ember-dap`): debugpy, lldb-dap, CodeLLDB, gdb or any adapter, from
  `.ember/launch.toml` or sensible defaults. Breakpoints in the gutter (`F9`), F5 / F10 / F11 / Shift+F11 /
  Shift+F5, the stopped line highlighted, and a Run and Debug view with Variables, Watch, Call Stack,
  Breakpoints and a Debug Console that evaluates expressions. See `docs/user-guide/debugging.md`.
- Conditional breakpoints, hit counts and logpoints: `Shift+F9` or the pencil in **Breakpoints**, with
  their own gutter marks. Breakpoint changes made while a session is still starting are no longer lost.
- Extensions page (`Ctrl+Shift+X`, activity bar): installed plugins with *Uninstall* (stops it, deletes its files,
  forgets its approval) and the marketplace from the registry with *Install* / *Update*. Registry downloads must
  come from Domin-Studio's GitHub and match the listed size and SHA-256; official signatures are checked against
  keys pinned in the app. The registry is fetched only when the page opens and cached for offline use.
- Plugin packages: the `ember-plugin` tool (`new`, `build`, `package`, `keygen`, `sign`, `verify`) and the
  `.ember-plugin` format (a zip checked for unsafe paths and size; ed25519 signatures over its SHA-256 for
  the registry). *Plugins: Install from Package File…* and *Install from URL…* (`https://` package or Git
  repository); sideloaded plugins still ask for permission first.
- Plugin API 0.2 (`integrations` interface): plugins read their own `[plugins."<id>"]` settings, and with
  permission show a Discord presence through the local Discord app (`ipc:discord`) or open a program in a
  terminal tab (`terminal.run`). API 0.1 plugins still load.
- Discord Rich Presence and *Open Claude Code* moved out of the IDE into plugins (`ember.discord-presence`,
  `ember.claude-code`) in the Ember-Code-Plugins repository. The presence shows "Editing" and the session
  time; file and folder names only if you turn them on (see `docs/user-guide/discord.md`).
- Tasks: *Tasks: Run Task…* (`Ctrl+Shift+B`) lists the folder's tasks — your own from `.ember/tasks.toml`
  first, then `cargo build/run/test/check/clippy` and `package.json` scripts (via pnpm/yarn when their
  lockfile is present) — and runs the chosen one in a new terminal tab with your shell. *Rerun Last Task*.
- Syntax highlighting for Markdown (headings, code blocks, lists, quotes — inline emphasis not yet), PHP,
  Lua, Ruby, SQL, XML and Swift (22 languages in total). Themes now also understand the capture names
  these grammars use (`conditional`, `method`, `parameter`, Markdown's `text.*`, XML's `markup.*` …).
- Explorer drag & drop: drag a file or folder onto a folder (or onto a file, meaning its folder, or the
  empty space below the tree, meaning the root) to move it; open tabs follow. Never overwrites, and a
  folder can't be moved into itself. Files dropped from the system file manager open in tabs; a dropped
  folder opens as the workspace.
- Terminal links: hold `Ctrl` (`Cmd` on macOS) to underline web addresses and file paths in the output —
  including compiler-style positions such as `src/main.rs:12:5` or `Program.cs(10,3)` — and click to open
  them: addresses in the browser, files at that line in the editor (paths only if the file exists).
- Settings page (`Ctrl+,`, the gear in the activity bar, *Preferences: Open Settings*): every setting with a
  translated description and a control (switches, steppers, drop-downs, text fields), a search box, and a
  marker on values changed from the default. Changes apply at once (theme and display language too) and are
  saved to the user settings file. *Preferences: Open Settings File (TOML)* opens the file.
- `files.trim_trailing_whitespace` and `files.insert_final_newline` now work: applied on save as one undo step.
- Git diff view: clicking a changed file in Source Control (or *Git: Open Changes*) opens a read-only
  inline diff against the last commit — removed and added lines interleaved with red/green tints, old
  and new line numbers in the gutter, syntax highlighting. The file icon on the row opens the file.
- Inline blame (`editor.inline_blame`): after the cursor rests on a line, the author, date and commit
  summary appear faded after its end; changed lines say "Uncommitted changes".
- *Git: Stash (Include Untracked)* and *Git: Pop Latest Stash*.
- Replace in Files (`Ctrl+Shift+H`, or the chevron in the Search panel; *Replace All* with `Ctrl+Alt+Enter`):
  asks first, then changes open files in their editors (unsaved, undoable) and rewrites the others on disk
  atomically, keeping line endings; regex mode expands `$1`. *Files to include / exclude* (the `…`
  button): comma-separated gitignore-style globs such as `*.rs, src/` or `target/, *.lock`.
- Language servers: *Find All References* (`Shift+F12`, a filterable list), *Rename Symbol* (`F2`, across
  files; changed files open as unsaved tabs), *Quick Fix…* (`Ctrl+.`, code actions including commands
  that make the server send edits back via `workspace/applyEdit`), parameter hints while typing
  arguments (current parameter highlighted), and incremental document sync (only the changed range is
  sent). File create/rename/delete operations in server edits are reported, not applied.
- Word wrap (`editor.word_wrap`, *View: Toggle Word Wrap*, `Alt+Z`): long lines wrap at the window edge,
  after a blank where possible; continuation rows keep the line's indentation; Up/Down, clicks,
  selections, search and problem highlights follow the visual rows. Only edited lines are re-wrapped
  (~0.1 ms per keystroke on a 4 MB file); files over 4 MB don't wrap.
- Minimap (`editor.minimap`, on by default; *View: Toggle Minimap*): the file in miniature with syntax
  colours beside the scrollbar, scrolling in proportion for long files; click or drag the slider to
  move. Its blocks are cached per text version, so idle repaints (cursor blink) don't recompute them.
- Tooltips with shortcut hints on the activity bar, explorer header buttons and tab close buttons
  (one shared, animated tooltip style). *View: Explorer* (`Ctrl+Shift+E`).
- Scrollbar: drag the thumb or click the track (dragging continues outside the editor); it widens on
  hover. An overview ruler along it marks Git changes, errors and warnings, search matches and the
  cursor across the whole file.
- The interface follows the system display language (`workbench.language = "auto"`), with
  translations bundled for 15 languages: English, Polish, German, French, Spanish, Italian, Portuguese
  (Brazil), Dutch, Czech, Ukrainian, Russian, Turkish, Japanese, Korean and Simplified Chinese.
  *Preferences: Display Language* switches it at runtime. Missing strings fall back to English.
- Research: VS Code pain points, UI framework and plugin runtime evaluations.
- Architecture, roadmap and ADR-0001 (GPUI) / ADR-0002 (WASM plugins).
- First runnable editor (`ember`): open folders/files, explorer, tabs, multi-cursor editing,
  undo/redo, clipboard, comment toggle, atomic CRLF-preserving save, command palette,
  Go to File, three themes, layered settings, unsaved-changes protection.
- CI on Windows and Linux; 56 unit and headless UI tests.
- Documentation consolidated in `docs/` (no separate website or documentation repository).
- In-app updates (`ember-updater`): checks GitHub Releases 10 s after launch and every 6 h,
  verifies an ed25519-signed update manifest and the package's SHA-256, resumes interrupted
  downloads, installs on *Restart to Update*, and rolls back automatically if the new version
  fails to start. Commands: *Check for Updates*, *Restart to Update*, *Release Notes*.
- `ember-release` tool and a release workflow that builds signed **draft** releases.
- Find & replace in the editor (`Ctrl+F` / `Ctrl+H`): literal or regex, match case, whole word,
  highlighted matches with a current-match marker, `$1` capture groups in replacements,
  Replace All as a single undo step, invalid regexes reported inline.
- Reusable single-line text input with selection, word movement, clipboard, mouse selection and IME.
- Explorer: context menu and header buttons for New File / New Folder (inline name field), Rename (F2),
  Delete to the Recycle Bin / Trash (Del, with confirmation), Copy Path, Copy Relative Path and
  Reveal in File Explorer. Open tabs follow renamed files and folders.
- File watching: the explorer and Go to File update when files change on disk; open files reload
  automatically unless they have unsaved changes, in which case Ember Code warns instead.
- Blinking cursor (`editor.cursor_blink`); blinking stops while the editor is unfocused.
- Syntax highlighting (`ember-syntax`, tree-sitter) for 15 languages with incremental re-parsing
  driven by the buffer's edit log; only visible lines are highlighted; theme colours, bold and italic.
  Files over 4 MB, or parses taking over 500 ms, fall back to plain text.
- Find in Files (`Ctrl+Shift+F`, `ember-search`): searches the open folder on all cores, respects
  `.gitignore` and `files.exclude`, skips binary and non-UTF-8 files, streams results grouped by file,
  and opens a match at its exact position. The activity bar's search icon now opens this panel.
- Integrated terminal (``Ctrl+` ``, `ember-terminal`): shells run in a real pseudo-terminal (ConPTY on
  Windows) with VT emulation from `alacritty_terminal`; profiles for PowerShell 7, Windows PowerShell,
  Command Prompt, Git Bash, WSL and `$SHELL`; several terminals as tabs; 256-colour and true-colour
  output; mouse selection, copy/paste (bracketed paste), scrollback; resizable panel. Programs can't
  read or set the clipboard through escape sequences (OSC 52 is ignored).
- Git (`ember-git`, via the `git` CLI so hooks, credentials and signing behave as in a terminal):
  explorer status badges, current branch with ahead/behind in the status bar, Source Control panel
  (`Ctrl+Shift+G`) to stage, unstage, discard (confirmed; new files go to the Recycle Bin) and commit,
  gutter markers for lines changed since the last commit, *Switch Branch*, *Fetch*, *Pull*
  (fast-forward only) and *Push*. Git never prompts in a hidden window: missing credentials fail
  with an error.
- Language servers (`ember-lsp`): uses servers already installed on PATH (rust-analyzer,
  typescript-language-server, pyright, gopls, clangd, vscode-json/css/html-language-server; nothing
  is downloaded). Diagnostics as underlines with counts in the status bar, hover (with diagnostic
  messages), Go to Definition (`F12`, `Ctrl+Click`), completion (`Ctrl+Space` and trigger characters,
  fuzzy filtering, snippets inserted as plain text) and Format Document (`Shift+Alt+F`). UTF-8
  positions are negotiated when the server supports them; full-document sync.
- Plugins (`ember-plugin-host`, plugin API 0.1 in `sdk/wit`): WebAssembly components on Wasmtime
  with no WASI, permission-checked host functions, a 64 MB memory cap and a CPU budget per call.
  Ember Code asks before a plugin first runs (and when its permissions change). Plugins can add
  palette commands, show status-bar text, notify, and read files in the open folder. *Plugins:
  Install from Folder…*, *Show Running Plugins*, *Open Plugins Folder*. Example: `sdk/examples/word-count`.
### Fixed
- Typing in a file too large to parse within the time budget (about 4 MB of code) no longer stalls: every keystroke
  used to retry the full parse (up to 0.5 s each). Parsing resumes when the file shrinks to half that size.
- Opening a large file no longer freezes the window: decoding and the first syntax parse run in the background.
- Editor tabs for long file names no longer push the close button out of the tab: a tab is at most 240 px wide,
  the name is cut off with "…", and hovering it shows the full name.
- Windows: a program that printed several lines and exited at once (for example `cmd /c "echo a & echo b"`, or a
  quick task or Code Runner run) showed only its first line. The terminal now keeps reading the program's
  output for a moment after it exits, and reports the exit only after that.
- Security: serde_json updated to 1.0.157 for RUSTSEC-2026-0649 (unvalidated `RawValue` from a map) and
  RUSTSEC-2026-0650 (stack overflow parsing deeply nested untrusted JSON).
- Closing one side of a split left the remaining editor group at half the width with an empty area beside it. Groups now always fill the editor area.
- Windows: programs that print and end at once (plugin programs, Code Runner, tasks) no longer lose their output. Terminals now start their program at the size they are shown at, instead of resizing it right after it started, which made the console drop that output.
- Explorer rows highlight from side to side on hover and selection, not just behind the icon and name.
- Opening a folder then a file could give plugins the file before the folder (they then looked in the
  previous folder). Plugins now see the new folder at once.
- Plugin go-to-definition targets use the platform's path separators, so they don't open a second tab
  for an already open file.
- Keyboard shortcuts stopped working after *Source Control* (`Ctrl+Shift+G`) was opened without a Git
  repository, or the explorer was focused without an open folder: focus went to a panel that wasn't
  shown. Hiding the sidebar while it has focus now moves focus to the editor.

