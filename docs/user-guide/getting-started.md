# Getting started

> Ember Code is **pre-alpha**. This page describes only what works today.

## Install
There are no release builds yet. Build from source:

```sh
git clone https://github.com/Domin-Studio/Ember-Code
cd Ember-Code
cargo run --release -p ember-app
```

Once releases start, downloads will be on the [Releases page](https://github.com/Domin-Studio/Ember-Code/releases), and Ember Code will update itself from there.

## Open a project
- **Open Folder:** `Ctrl+K Ctrl+O`, the button in the empty sidebar, or pass a path: `ember path/to/project`
- **Open File:** `Ctrl+O`, or `ember path/to/file.rs`
- **Go to File:** `Ctrl+P` and type part of a name. Matching is fuzzy and respects `.gitignore`.

## Edit
Multiple cursors are built in: `Ctrl+D` selects the next occurrence, `Ctrl+Alt+Up/Down` adds a cursor above or below, and `Alt+Click` adds a cursor anywhere. See [Keyboard shortcuts](keyboard-shortcuts.md).

Files are saved atomically (a crash mid-save can't truncate the original) and keep their line endings (LF or CRLF).

## Customize
- **Theme:** `Ctrl+K Ctrl+T`, then use ↑/↓ to preview Ember Dark, Ember Light and Ember Midnight.
- **Settings:** see [Settings](settings.md).

## Not available yet
Syntax highlighting, language servers (completion, go to definition), the terminal, Git, debugging, search across files, split editors and plugins are planned. See the [roadmap](../../ROADMAP.md).
