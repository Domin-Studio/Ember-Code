# Settings

Settings are TOML files, layered (later layers override individual keys):

1. Built-in defaults
2. **User:** `%APPDATA%\Ember Code\settings.toml` (Windows) · `~/Library/Application Support/Ember Code/settings.toml` (macOS) · `~/.config/ember-code/settings.toml` (Linux)
3. **Workspace:** `<project>/.ember/settings.toml`

If a file has an error, Ember Code shows a notification and ignores that file instead of failing to start. Changes are read on startup and when a folder is opened. **Settings page:** `Ctrl+,` (or the gear in the activity bar) lists every setting with a description and a control; changes apply immediately and are saved to the user file (workspace files still override them). *Preferences: Open Settings File (TOML)* opens the file itself.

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
