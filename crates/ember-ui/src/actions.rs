//! Actions, the default keymap and the command-palette catalogue. One table
//! drives both the bindings and the palette, so they can't drift apart.

use gpui::{Action, App, KeyBinding, actions};

actions!(
    editor,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveWordLeft,
        MoveWordRight,
        MoveLineStart,
        MoveLineEnd,
        MoveDocStart,
        MoveDocEnd,
        PageUp,
        PageDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectLineStart,
        SelectLineEnd,
        SelectDocStart,
        SelectDocEnd,
        SelectPageUp,
        SelectPageDown,
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Newline,
        Indent,
        Outdent,
        Undo,
        Redo,
        SelectAll,
        SelectLine,
        SelectNextOccurrence,
        AddCursorAbove,
        AddCursorBelow,
        ToggleComment,
        Copy,
        Cut,
        Paste,
        Cancel,
        Save,
    ]
);

actions!(
    workspace,
    [
        OpenFolder,
        OpenFile,
        NewFile,
        CloseTab,
        NextTab,
        PrevTab,
        ToggleSidebar,
        CommandPalette,
        QuickOpen,
        SelectTheme,
        Quit,
        Find,
        FindReplace,
        FindInFiles,
        ToggleTerminal,
        ShowSourceControl,
        InstallPluginFromFolder,
        ShowPlugins,
        OpenPluginsFolder,
        GitSwitchBranch,
        GitPull,
        GitPush,
        GitFetch,
        GitRefresh,
        NewTerminal,
        KillTerminal,
        CheckForUpdates,
        RestartToUpdate,
        ShowReleaseNotes,
    ]
);

actions!(palette, [Confirm, SelectPrev, SelectNext, Dismiss, DeleteChar]);

/// A command as shown in the palette.
pub struct Command {
    pub label: &'static str,
    pub keys: Option<&'static str>,
    pub action: fn() -> Box<dyn Action>,
}

macro_rules! cmd {
    ($label:literal, $keys:expr, $action:expr) => {
        Command { label: $label, keys: $keys, action: || Box::new($action) }
    };
}

/// Every command reachable from the palette.
pub fn commands() -> Vec<Command> {
    vec![
        cmd!("File: Open Folder…", Some("ctrl-k ctrl-o"), OpenFolder),
        cmd!("File: Open File…", Some("ctrl-o"), OpenFile),
        cmd!("File: New Untitled File", Some("ctrl-n"), NewFile),
        cmd!("File: Save", Some("ctrl-s"), Save),
        cmd!("File: Close Editor", Some("ctrl-w"), CloseTab),
        cmd!("Go to File…", Some("ctrl-p"), QuickOpen),
        cmd!("View: Toggle Sidebar", Some("ctrl-b"), ToggleSidebar),
        cmd!("View: Next Editor", Some("ctrl-tab"), NextTab),
        cmd!("View: Previous Editor", Some("ctrl-shift-tab"), PrevTab),
        cmd!("Preferences: Color Theme", Some("ctrl-k ctrl-t"), SelectTheme),
        cmd!("Find", Some("ctrl-f"), Find),
        cmd!("Replace", Some("ctrl-h"), FindReplace),
        cmd!("Search: Find in Files", Some("ctrl-shift-f"), FindInFiles),
        cmd!("View: Toggle Terminal", Some("ctrl-`"), ToggleTerminal),
        cmd!("View: Source Control", Some("ctrl-shift-g"), ShowSourceControl),
        cmd!("Plugins: Install from Folder…", None, InstallPluginFromFolder),
        cmd!("Plugins: Show Running Plugins", None, ShowPlugins),
        cmd!("Plugins: Open Plugins Folder", None, OpenPluginsFolder),
        cmd!("Git: Switch Branch…", None, GitSwitchBranch),
        cmd!("Git: Pull", None, GitPull),
        cmd!("Git: Push", None, GitPush),
        cmd!("Git: Fetch", None, GitFetch),
        cmd!("Git: Refresh", None, GitRefresh),
        cmd!("Terminal: New Terminal", Some("ctrl-shift-`"), NewTerminal),
        cmd!("Terminal: Kill the Active Terminal", None, KillTerminal),
        cmd!("Go to Definition", Some("f12"), crate::editor::GoToDefinition),
        cmd!("Format Document", Some("shift-alt-f"), crate::editor::FormatDocument),
        cmd!("Trigger Suggest", Some("ctrl-space"), crate::editor::TriggerCompletion),
        cmd!("Edit: Undo", Some("ctrl-z"), Undo),
        cmd!("Edit: Redo", Some("ctrl-y"), Redo),
        cmd!("Edit: Toggle Line Comment", Some("ctrl-/"), ToggleComment),
        cmd!("Selection: Select All", Some("ctrl-a"), SelectAll),
        cmd!("Selection: Expand to Line", Some("ctrl-l"), SelectLine),
        cmd!("Selection: Add Next Occurrence", Some("ctrl-d"), SelectNextOccurrence),
        cmd!("Selection: Add Cursor Above", Some("ctrl-alt-up"), AddCursorAbove),
        cmd!("Selection: Add Cursor Below", Some("ctrl-alt-down"), AddCursorBelow),
        cmd!("Indent Line", Some("tab"), Indent),
        cmd!("Outdent Line", Some("shift-tab"), Outdent),
        cmd!("Ember Code: Check for Updates", None, CheckForUpdates),
        cmd!("Ember Code: Restart to Update", None, RestartToUpdate),
        cmd!("Ember Code: Release Notes", None, ShowReleaseNotes),
        cmd!("Ember Code: Quit", Some("ctrl-q"), Quit),
    ]
}

pub fn bind_keys(cx: &mut App) {
    let e = Some("Editor");
    let p = Some("Palette");
    cx.bind_keys([
        // Workspace (global)
        KeyBinding::new("ctrl-shift-p", CommandPalette, None),
        KeyBinding::new("f1", CommandPalette, None),
        KeyBinding::new("ctrl-p", QuickOpen, None),
        KeyBinding::new("ctrl-k ctrl-o", OpenFolder, None),
        KeyBinding::new("ctrl-o", OpenFile, None),
        KeyBinding::new("ctrl-n", NewFile, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-k ctrl-t", SelectTheme, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-f", Find, None),
        KeyBinding::new("ctrl-h", FindReplace, None),
        KeyBinding::new("ctrl-shift-f", FindInFiles, None),
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        KeyBinding::new("ctrl-shift-g", ShowSourceControl, None),
        KeyBinding::new("ctrl-shift-`", NewTerminal, None),
        // Editor
        KeyBinding::new("left", MoveLeft, e),
        KeyBinding::new("right", MoveRight, e),
        KeyBinding::new("up", MoveUp, e),
        KeyBinding::new("down", MoveDown, e),
        KeyBinding::new("ctrl-left", MoveWordLeft, e),
        KeyBinding::new("ctrl-right", MoveWordRight, e),
        KeyBinding::new("home", MoveLineStart, e),
        KeyBinding::new("end", MoveLineEnd, e),
        KeyBinding::new("ctrl-home", MoveDocStart, e),
        KeyBinding::new("ctrl-end", MoveDocEnd, e),
        KeyBinding::new("pageup", PageUp, e),
        KeyBinding::new("pagedown", PageDown, e),
        KeyBinding::new("shift-left", SelectLeft, e),
        KeyBinding::new("shift-right", SelectRight, e),
        KeyBinding::new("shift-up", SelectUp, e),
        KeyBinding::new("shift-down", SelectDown, e),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, e),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, e),
        KeyBinding::new("shift-home", SelectLineStart, e),
        KeyBinding::new("shift-end", SelectLineEnd, e),
        KeyBinding::new("ctrl-shift-home", SelectDocStart, e),
        KeyBinding::new("ctrl-shift-end", SelectDocEnd, e),
        KeyBinding::new("shift-pageup", SelectPageUp, e),
        KeyBinding::new("shift-pagedown", SelectPageDown, e),
        KeyBinding::new("backspace", Backspace, e),
        KeyBinding::new("shift-backspace", Backspace, e),
        KeyBinding::new("delete", Delete, e),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, e),
        KeyBinding::new("ctrl-delete", DeleteWordRight, e),
        KeyBinding::new("enter", Newline, e),
        KeyBinding::new("shift-enter", Newline, e),
        KeyBinding::new("tab", Indent, e),
        KeyBinding::new("shift-tab", Outdent, e),
        KeyBinding::new("ctrl-z", Undo, e),
        KeyBinding::new("ctrl-y", Redo, e),
        KeyBinding::new("ctrl-shift-z", Redo, e),
        KeyBinding::new("ctrl-a", SelectAll, e),
        KeyBinding::new("ctrl-l", SelectLine, e),
        KeyBinding::new("ctrl-d", SelectNextOccurrence, e),
        KeyBinding::new("ctrl-alt-up", AddCursorAbove, e),
        KeyBinding::new("ctrl-alt-down", AddCursorBelow, e),
        KeyBinding::new("ctrl-/", ToggleComment, e),
        KeyBinding::new("ctrl-c", Copy, e),
        KeyBinding::new("ctrl-insert", Copy, e),
        KeyBinding::new("ctrl-x", Cut, e),
        KeyBinding::new("shift-delete", Cut, e),
        KeyBinding::new("ctrl-v", Paste, e),
        KeyBinding::new("shift-insert", Paste, e),
        KeyBinding::new("escape", Cancel, e),
        KeyBinding::new("ctrl-s", Save, e),
        KeyBinding::new("f12", crate::editor::GoToDefinition, e),
        KeyBinding::new("ctrl-space", crate::editor::TriggerCompletion, e),
        KeyBinding::new("shift-alt-f", crate::editor::FormatDocument, e),
        // While the completion menu is open (later bindings take precedence).
        KeyBinding::new("up", crate::editor::CompletionPrev, Some("Editor && showing_completions")),
        KeyBinding::new("down", crate::editor::CompletionNext, Some("Editor && showing_completions")),
        KeyBinding::new("enter", crate::editor::CompletionAccept, Some("Editor && showing_completions")),
        KeyBinding::new("tab", crate::editor::CompletionAccept, Some("Editor && showing_completions")),
        KeyBinding::new("escape", crate::editor::CompletionDismiss, Some("Editor && showing_completions")),
        // Palette
        KeyBinding::new("enter", Confirm, p),
        KeyBinding::new("up", SelectPrev, p),
        KeyBinding::new("down", SelectNext, p),
        KeyBinding::new("escape", Dismiss, p),
        KeyBinding::new("backspace", DeleteChar, p),
    ]);
    crate::input::bind_keys(cx);
    crate::explorer::bind_keys(cx);
    crate::find::bind_keys(cx);
    crate::search::bind_keys(cx);
    crate::terminal::bind_keys(cx);
    crate::git::bind_keys(cx);
}

/// Formats a GPUI keystroke string for display: `ctrl-shift-p` → `Ctrl+Shift+P`.
pub fn display_keys(keys: &str) -> String {
    keys.split(' ')
        .map(|chord| {
            chord
                .split('-')
                .map(|k| match k {
                    "ctrl" => "Ctrl".to_string(),
                    "shift" => "Shift".to_string(),
                    "alt" => "Alt".to_string(),
                    "pageup" => "PgUp".to_string(),
                    "pagedown" => "PgDn".to_string(),
                    k if k.len() == 1 => k.to_uppercase(),
                    k => {
                        let mut c = k.chars();
                        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                    }
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_display() {
        assert_eq!(display_keys("ctrl-shift-p"), "Ctrl+Shift+P");
        assert_eq!(display_keys("ctrl-k ctrl-o"), "Ctrl+K Ctrl+O");
        assert_eq!(display_keys("ctrl-alt-up"), "Ctrl+Alt+Up");
        assert_eq!(display_keys("ctrl-/"), "Ctrl+/");
    }
}
