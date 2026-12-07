# Settings

Settings are TOML files, layered (later layers override individual keys):

1. Built-in defaults
2. **User:** `%APPDATA%\Ember Code\settings.toml` (Windows) · `~/Library/Application Support/Ember Code/settings.toml` (macOS) · `~/.config/ember-code/settings.toml` (Linux)
3. **Workspace:** `<project>/.ember/settings.toml`

If a file has an error, Ember Code shows a notification and ignores that file instead of failing to start. Changes are read on startup and when a folder is opened. **Settings page:** `Ctrl+,` (or the gear in the activity bar) lists every setting with a description and a control; changes apply immediately and are saved to the user file (workspace files still override them). *Preferences: Open Settings File (TOML)* opens the file itself.

## EditorConfig
Projects with [`.editorconfig`](https://editorconfig.org) files get their rules without a plugin.
Ember reads the files from the file's folder upwards, stopping at the one with `root = true`. Closer
files and later sections win. These properties apply, and they override the settings above for the
files they cover:
- `indent_style` (`space` / `tab`), `indent_size` and `tab_width`, when a file is opened;
- `trim_trailing_whitespace` and `insert_final_newline`, when it is saved.

`end_of_line` and `charset` are not applied yet: Ember keeps the file's own line endings and saves UTF-8.

## Coming from VS Code
Run **Preferences: Import VS Code Settings** from the Command Palette. Ember reads the user
`settings.json` of VS Code, VS Code Insiders or VSCodium. Comments and trailing commas are fine. It then
lists each setting it can bring over (`editor.fontSize → editor.font_size = 16`) and how many have no
equivalent. Nothing is written until you choose **Import**. The values are added to your user settings
file and the rest of that file is kept as it was.

| VS Code | Ember |
|---|---|
| `editor.fontFamily` (first font) · `editor.fontSize` · `editor.lineHeight` | `editor.font_family` · `font_size` · `line_height` (as a multiple) |
| `editor.tabSize` · `editor.insertSpaces` | `editor.tab_size` · `insert_spaces` |
| `editor.lineNumbers` · `editor.renderLineHighlight` | `editor.line_numbers` · `highlight_current_line` |
| `editor.cursorBlinking` · `editor.cursorSmoothCaretAnimation` | `editor.cursor_blink` · `smooth_caret` |
| `editor.occurrencesHighlight` · `editor.wordWrap` · `editor.minimap.enabled` · `editor.formatOnSave` | `editor.occurrence_highlight` · `word_wrap` · `minimap` · `format_on_save` |
| `files.trimTrailingWhitespace` · `files.insertFinalNewline` · `files.exclude` | `files.trim_trailing_whitespace` · `insert_final_newline` · `exclude` |
| `workbench.colorTheme` (built-in Dark/Light themes only) | `workbench.theme` (Ember Dark / Ember Light) |
| `terminal.integrated.fontSize` · `scrollback` · `defaultProfile.<platform>` | `terminal.font_size` · `scrollback` · `shell` |
| `telemetry.telemetryLevel: "off"` | `telemetry.usage_data = false` (an import never turns sharing on) |

Language-specific blocks (`"[rust]": {…}`) and extension settings are skipped.

## Language servers
Each language server can be configured in an `[lsp."<name>"]` table, in the user or the workspace file.
Built-in names: `rust-analyzer`, `TypeScript`, `Pyright`, `gopls`, `clangd`, `JSON`, `CSS`, `HTML`. A
plugin's server uses the name in its `plugin.toml`. Saving a change restarts that server only.

```toml
[lsp.rust-analyzer]
args = []                          # replaces the server's arguments
command = "D:/tools/rust-analyzer" # a different program (name on PATH or full path)
initialization_options = { cargo = { features = "all" } }   # sent once at startup

# Answers to the server's `workspace/configuration` requests, merged over its defaults.
[lsp.rust-analyzer.settings.rust-analyzer]
checkOnSave = false

[lsp.Pyright]
enabled = false                    # never start it

# A server Ember doesn't know: give it a command and the language ids it serves.
# It is preferred over the built-in server for those languages.
[lsp.intelephense]
command = "intelephense"
args = ["--stdio"]
languages = ["php"]
```

If a configured `command` isn't found, a notification says which table to check.

## AI chat
`[ai]` chooses the provider of the API chat and each provider's model. Keys are never set here: they
are kept in the system's credential store, and a key in this file is reported as an error. See
[AI chat with your own API key](ai-chat.md).

```toml
[ai]
provider = "anthropic"        # anthropic, openai, gemini, openrouter or ollama
system_prompt = ""            # sent at the start of every chat

[ai.anthropic]
model = "claude-opus-5-5"     # empty: the provider's default (only Anthropic has one)
base_url = ""                 # empty: the provider's usual address
```

## Example
```toml
[editor]
font_family = "Cascadia Code"
font_size = 14
line_height = 1.5          # multiple of the font size
tab_size = 4
insert_spaces = true
line_numbers = true
highlight_current_line = true
cursor_blink = true
smooth_caret = true       # glide the caret when it moves (typing never animates)
occurrence_highlight = true   # highlight the word / selection under the cursor elsewhere in view
minimap = true             # code overview beside the scrollbar (View: Toggle Minimap)
format_on_save = false     # format with a plugin's formatter (e.g. Prettier) or the language server before saving
bracket_colors = true      # colour (), [] and {} by nesting depth (files with a grammar)
inline_diagnostics = true  # each line's worst error/warning after its end, with a tinted line (like Error Lens)
semantic_highlighting = true  # colours from the language server (parameters, constants, macros…) over the grammar's
inlay_hints = true         # the language server's inline hints: parameter names, inferred types
inline_blame = true        # author, date and commit of the cursor's line, after its end (Git)
word_wrap = false          # soft-wrap long lines at the window edge (Alt+Z); files over 4 MB never wrap

[workbench]
icon_theme = ""            # a plugin's file icon theme (its id, e.g. "ember.ember-icons"); empty = built-in
language = "auto"          # follows the Windows/macOS/Linux display language; or "en", "pl", "de", "fr", "es", "it", "pt-BR", "nl", "cs", "uk", "ru", "tr", "ja", "ko", "zh-CN"
theme = "Ember Dark"       # "Ember Light", "Ember Midnight"
ui_font_size = 13
sidebar_visible = true
sidebar_width = 260

[files]
trim_trailing_whitespace = false   # remove blanks at line ends when saving
insert_final_newline = false       # end files with a line break when saving
exclude = ["**/.git", "**/.DS_Store", "**/Thumbs.db"]   # gitignore syntax; hidden everywhere

[update]
channel = "stable"         # "preview" includes pre-releases; "none" turns update checks off
auto_download = true       # download in the background; installing always waits for "Restart to Update"

[terminal]
shell = ""                 # "PowerShell", "Windows PowerShell", "Command Prompt", "Git Bash", "WSL", "bash"…
                           # or a path to a shell; empty = the first one found
font_size = 13
scrollback = 10000         # lines kept for scrolling back

[telemetry]
crash_reports = false      # off by default; nothing is collected today
usage_data = false
```

Unknown keys are rejected (and reported), so a typo can't silently do nothing.
