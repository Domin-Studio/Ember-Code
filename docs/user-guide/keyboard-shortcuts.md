# Keyboard shortcuts

Default shortcuts (Windows and Linux).

## Changing shortcuts
**Preferences: Keyboard Shortcuts** (`Ctrl+K Ctrl+S`) lists every command with its shortcut. Search by
name, command id or keys. Click a command (or **Change**), press the keys you want (one or two
steps, like `Ctrl+K Ctrl+T`), then **Enter**. **Escape** cancels. While recording, keys go to the
recorder and do not run their commands. **Remove** leaves a command without a shortcut, and **Reset**
brings back the default. A note shows when other commands use the same keys.

Your shortcuts are saved in `keybindings.toml`, next to `settings.toml`, and replace the defaults of
the commands they name:

```toml
[[binding]]
command = "workspace::QuickOpen"
keys = "ctrl-e"

[[binding]]
command = "workspace::ToggleMinimap"
keys = "ctrl-k ctrl-m"

[[binding]]
command = "workspace::ToggleSidebar"
keys = ""          # no shortcut
```

**Coming from VS Code:** *Preferences: Import VS Code Keyboard Shortcuts* reads your VS Code (or
VS Code Insiders or VSCodium) `keybindings.json`. It translates the shortcuts of about 70 common commands,
such as Quick Open, the Command Palette, splitting and moving editors, find, the terminal, debugging,
Go to Definition, Rename, comments and multi-cursor. It shows them, and after you confirm it adds them to
`keybindings.toml` and applies them. A removed default (`"-command"`) with no replacement leaves the
command without a shortcut. `when` clauses are ignored, and each command keeps its usual context.
Shortcuts for extensions' commands are listed as left out.

Saving the file in Ember applies it. Unknown commands and invalid keys are reported and skipped.
The Command Palette always shows the shortcut that is currently in use.

## Workbench
| Action | Keys |
|---|---|
| Command Palette | `Ctrl+Shift+P`, `F1` |
| Go to File | `Ctrl+P` |
| Go to Symbol in File (from the language server; nested symbols indented) | `Ctrl+Shift+O` |
| Problems list (all files' errors and warnings; click one to go there) | `Ctrl+Shift+M`, or click the counts in the status bar |
| Go to Symbol in Workspace (searches every running language server as you type; in a terminal, `Ctrl+T` goes to the shell) | `Ctrl+T` |
| Open Folder | `Ctrl+K Ctrl+O` |
| Open File | `Ctrl+O` |
| New Untitled File | `Ctrl+N` |
| Save | `Ctrl+S` |
| Close Editor | `Ctrl+W` (or middle-click the tab) |
| Next / Previous Editor | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| Split Editor Right | `Ctrl+\` |
| Split Editor Down | `Ctrl+K Ctrl+\` |
| Focus Next / Previous Editor Group | `Ctrl+K Ctrl+Right` / `Ctrl+K Ctrl+Left` |
| Move Editor into Next / Previous Group | `Ctrl+Alt+Right` / `Ctrl+Alt+Left` |
| Toggle Sidebar | `Ctrl+B` |
| Explorer | `Ctrl+Shift+E` |
| Toggle Word Wrap | `Alt+Z` |
| Claude (chat panel on the right) | `Alt+Y` |
| Settings | `Ctrl+,` |
| Extensions (installed plugins, marketplace) | `Ctrl+Shift+X` |
| Color Theme | `Ctrl+K Ctrl+T` |
| Quit | `Ctrl+Q` |

Split editors show the same file in two groups, side by side (**Split Editor Right**) or one above
the other (**Split Editor Down**). Each view keeps its own cursor and scroll position, and edits, undo
and saving apply to the one document. Groups are arranged in columns, and each column can hold
several groups stacked top to bottom. Drag the line between two columns or two stacked groups to
resize them, or double-click it to make them equal. Closing a group's last tab closes the group.

## Editing
| Action | Keys |
|---|---|
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y`, `Ctrl+Shift+Z` |
| Cut / Copy / Paste | `Ctrl+X` / `Ctrl+C` / `Ctrl+V` (with no selection: the whole line) |
| Delete word left / right | `Ctrl+Backspace` / `Ctrl+Delete` |
| Indent / Outdent | `Tab` / `Shift+Tab` |
| Toggle line comment | `Ctrl+/` |
| New line (keeps indentation, indents after `{ ( [`) | `Enter` |

## Explorer
| Action | Keys |
|---|---|
| Rename selected file or folder | `F2` |
| Move selected item to the Recycle Bin / Trash | `Delete` (asks first) |
| New file / folder, copy path, reveal | right-click menu or the buttons in the explorer header |

## Find & replace
| Action | Keys |
|---|---|
| Find (seeded with the selected text) | `Ctrl+F` |
| Replace | `Ctrl+H` |
| Next / previous match | `Enter` / `Shift+Enter` in the find field, `F3` / `Shift+F3` anywhere |
| Match case / whole word / regular expression | `Alt+C` / `Alt+W` / `Alt+R` |
| Switch between find and replace fields | `Tab` |
| Replace current match and go to the next | `Enter` in the replace field |
| Replace all (one undo step) | `Ctrl+Alt+Enter` |
| Close | `Escape` |
| Find in Files (the open folder) | `Ctrl+Shift+F`; `Enter` to search now, `Alt+C/W/R` toggles |
| Replace in Files | `Ctrl+Shift+H`; `Ctrl+Alt+Enter` replaces all (asks first). The `…` button shows *files to include / exclude* (e.g. `*.rs, src/`) |

In regular-expression mode the replacement can use `$1`, `${name}`, `$0`, `\n` and `\t`.

## Terminal
| Action | Keys |
|---|---|
| Show / hide the terminal | ``Ctrl+` `` |
| Run a task | `Ctrl+Shift+B` (see *Tasks* in getting-started) |
| New terminal (default shell) | ``Ctrl+Shift+` ``; pick another shell from the ⌄ menu in the panel |
| Split the terminal (a new shell beside it, in the same tab) | `Ctrl+Shift+5`, or the split button in the panel |
| Move between split panes | `Alt+Left` / `Alt+Right` |
| Copy / paste | `Ctrl+Shift+C` / `Ctrl+Shift+V` or `Ctrl+V`; `Ctrl+C` copies if text is selected, otherwise interrupts |
| Right-click | copy the selection, or paste if nothing is selected |
| Mouse in full-screen programs (vim, htop, less, tmux…) | Clicks, drags and the wheel go to programs that ask for the mouse; hold `Shift` to select text instead |
| Search the output and scrollback | `Ctrl+F`; `Enter` goes up to older output, `Shift+Enter` down; `Alt+C` / `Alt+W` / `Alt+R` for match case, whole word, regex; `Esc` closes |
| Open a link or file path in the output | `Ctrl+Click` (hold `Ctrl` to see it underlined); `file.rs:12:5` opens at that line |

Inside the terminal, `Ctrl+W`, `Ctrl+B`, `Ctrl+N`, `Ctrl+O`, `Ctrl+H`, `Ctrl+K` and `F3` go to the shell, not the editor. The command palette, Go to File, Find in Files, tab switching and Quit still work, and `Ctrl+F` searches the terminal (as in VS Code).

Terminal search starts at the newest match and highlights every match on screen; the current one is selected, so `Ctrl+Shift+C` copies it. Each row is searched as shown, padded with blanks to the terminal's width, so a regex `$` doesn't match at the end of the text on a row. Up to 10,000 matches are counted.

## Git
| Action | Keys |
|---|---|
| Source Control panel | `Ctrl+Shift+G` |
| Commit (from the message box) | `Ctrl+Enter`; with nothing staged, all changes are committed |
| Resolve a merge conflict | click *Accept Current Change*, *Accept Incoming Change* or *Accept Both Changes* after the `<<<<<<<` line, or the *Merge Conflict: …* commands for the conflict at the cursor; *Merge Conflict: Next/Previous Conflict* move between them |
| New line in the commit message | `Enter` (the box grows up to 10 lines and wraps long lines; `Up`/`Down` move between rows) |
| Switch branch | click the branch in the status bar, or *Git: Switch Branch…* in the palette |
| Fetch / Pull / Push | *Git: Fetch*, *Git: Pull*, *Git: Push* in the palette |
| See a file's changes | click it in Source Control, or *Git: Open Changes* for the current file (the row's file icon opens the file itself) |
| See a file's history | *Git: View File History* lists the commits that changed the current file (following renames); pick one to see what it changed |
| Compare a file's changes in two columns | *Git: Open Changes Side by Side* (HEAD on the left, working tree on the right; both sides scroll together) |
| Stash / pop | *Git: Stash (Include Untracked)*, *Git: Pop Latest Stash* |

## Language features (needs a language server)
| Action | Keys |
|---|---|
| Go to definition | `F12` or `Ctrl+Click` |
| Show suggestions | `Ctrl+Space` (also after `.` and other trigger characters); `↑`/`↓`, `Enter`/`Tab` to accept, `Esc` to close |
| Format document | `Shift+Alt+F` |
| Hover information | rest the mouse on a symbol or an underlined problem |
| Find all references | `Shift+F12` (a list to filter; `Enter` jumps) |
| Rename symbol (across files) | `F2`, type the new name, `Enter`. Changed files open as unsaved tabs, so you can review and undo |
| Quick fixes and refactorings | `Ctrl+.` |
| Parameter hints | shown after `(` and `,`; `Ctrl+Shift+Space` to show, `Esc` to hide |

## Debugging (see debugging.md)
| Action | Keys |
|---|---|
| Run and Debug view | `Ctrl+Shift+D` |
| Start / Continue | `F5` |
| Stop / Restart | `Shift+F5` / `Ctrl+Shift+F5` |
| Step Over / Into / Out | `F10` / `F11` / `Shift+F11` |
| Pause | `F6` |
| Toggle breakpoint | `F9` or click the gutter |

## Selection & cursors
| Action | Keys |
|---|---|
| Select all | `Ctrl+A` |
| Expand selection to line | `Ctrl+L` (or triple-click) |
| Select word | double-click |
| Add next occurrence | `Ctrl+D` |
| Add cursor above / below | `Ctrl+Alt+Up` / `Ctrl+Alt+Down` |
| Add cursor at click | `Alt+Click` |
| Back to a single cursor | `Escape` |
| Move / select by word | `Ctrl+Left/Right`, with `Shift` to select |
| Line start (smart) / end | `Home` / `End` |
| Document start / end | `Ctrl+Home` / `Ctrl+End` |
