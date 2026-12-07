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
        SplitEditorRight,
        SplitEditorDown,
        FocusNextGroup,
        FocusPreviousGroup,
        MoveEditorToNextGroup,
        MoveEditorToPreviousGroup,
        ToggleSidebar,
        ToggleMinimap,
        ToggleWordWrap,
        CommandPalette,
        QuickOpen,
        GoToSymbol,
        GoToWorkspaceSymbol,
        SelectTheme,
        SelectLanguage,
        OpenSettings,
        OpenSettingsFile,
        OpenKeyboardShortcuts,
        OpenKeybindingsFile,
        ImportVsCodeSettings,
        ImportVsCodeKeybindings,
        Quit,
        Find,
        FindReplace,
        FindInFiles,
        ReplaceInFiles,
        ToggleTerminal,
        ToggleProblems,
        RunTask,
        RerunTask,
        ShowSourceControl,
        ShowExplorer,
        ShowExtensions,
        ShowRunAndDebug,
        ShowClaude,
        ShowAiChat,
        StartDebugging,
        StopDebugging,
        RestartDebugging,
        PauseDebugging,
        StepOver,
        StepInto,
        StepOut,
        ToggleBreakpoint,
        EditBreakpoint,
        InstallPluginFromFolder,
        InstallPluginFromPackage,
        InstallPluginFromUrl,
        ShowPlugins,
        OpenPluginsFolder,
        GitSwitchBranch,
        GitPull,
        GitPush,
        GitFetch,
        GitOpenChanges,
        GitFileHistory,
        GitOpenChangesSideBySide,
        GitStash,
        GitStashPop,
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

/// `$key` is a translation key; the label is looked up in the current language.
macro_rules! cmd {
    ($key:literal, $keys:expr, $action:expr) => {
        Command { label: ember_i18n::t($key), keys: $keys, action: || Box::new($action) }
    };
}

/// Every command reachable from the palette.
pub fn commands() -> Vec<Command> {
    vec![
        cmd!("cmd.open_folder", Some("ctrl-k ctrl-o"), OpenFolder),
        cmd!("cmd.open_file", Some("ctrl-o"), OpenFile),
        cmd!("cmd.new_file", Some("ctrl-n"), NewFile),
        cmd!("cmd.save", Some("ctrl-s"), Save),
        cmd!("cmd.close_editor", Some("ctrl-w"), CloseTab),
        cmd!("cmd.go_to_file", Some("ctrl-p"), QuickOpen),
        cmd!("cmd.go_to_symbol", Some("ctrl-shift-o"), GoToSymbol),
        cmd!("cmd.go_to_workspace_symbol", Some("ctrl-t"), GoToWorkspaceSymbol),
        cmd!("cmd.toggle_sidebar", Some("ctrl-b"), ToggleSidebar),
        cmd!("cmd.toggle_minimap", None, ToggleMinimap),
        cmd!("cmd.toggle_word_wrap", Some("alt-z"), ToggleWordWrap),
        cmd!("cmd.next_editor", Some("ctrl-tab"), NextTab),
        cmd!("cmd.prev_editor", Some("ctrl-shift-tab"), PrevTab),
        cmd!("cmd.split_editor", Some("ctrl-\\"), SplitEditorRight),
        cmd!("cmd.split_editor_down", Some("ctrl-k ctrl-\\"), SplitEditorDown),
        cmd!("cmd.focus_next_group", Some("ctrl-k ctrl-right"), FocusNextGroup),
        cmd!("cmd.focus_prev_group", Some("ctrl-k ctrl-left"), FocusPreviousGroup),
        cmd!("cmd.move_editor_next_group", Some("ctrl-alt-right"), MoveEditorToNextGroup),
        cmd!("cmd.move_editor_prev_group", Some("ctrl-alt-left"), MoveEditorToPreviousGroup),
        cmd!("cmd.color_theme", Some("ctrl-k ctrl-t"), SelectTheme),
        cmd!("cmd.language", None, SelectLanguage),
        cmd!("cmd.open_settings", Some("ctrl-,"), OpenSettings),
        cmd!("cmd.open_settings_file", None, OpenSettingsFile),
        cmd!("cmd.keyboard_shortcuts", Some("ctrl-k ctrl-s"), OpenKeyboardShortcuts),
        cmd!("cmd.show_claude", Some("alt-y"), ShowClaude),
        cmd!("cmd.show_ai_chat", None, ShowAiChat),
        cmd!("cmd.open_keybindings_file", None, OpenKeybindingsFile),
        cmd!("cmd.import_vscode_settings", None, ImportVsCodeSettings),
        cmd!("cmd.import_vscode_keybindings", None, ImportVsCodeKeybindings),
        cmd!("cmd.find", Some("ctrl-f"), Find),
        cmd!("cmd.replace", Some("ctrl-h"), FindReplace),
        cmd!("cmd.find_in_files", Some("ctrl-shift-f"), FindInFiles),
        cmd!("cmd.replace_in_files", Some("ctrl-shift-h"), ReplaceInFiles),
        cmd!("cmd.toggle_terminal", Some("ctrl-`"), ToggleTerminal),
        cmd!("cmd.toggle_problems", Some("ctrl-shift-m"), ToggleProblems),
        cmd!("cmd.run_task", Some("ctrl-shift-b"), RunTask),
        cmd!("cmd.rerun_task", None, RerunTask),
        cmd!("cmd.explorer", Some("ctrl-shift-e"), ShowExplorer),
        cmd!("cmd.show_extensions", Some("ctrl-shift-x"), ShowExtensions),
        cmd!("cmd.debug_show", Some("ctrl-shift-d"), ShowRunAndDebug),
        cmd!("cmd.debug_start", Some("f5"), StartDebugging),
        cmd!("cmd.debug_stop", Some("shift-f5"), StopDebugging),
        cmd!("cmd.debug_restart", Some("ctrl-shift-f5"), RestartDebugging),
        cmd!("cmd.debug_pause", Some("f6"), PauseDebugging),
        cmd!("cmd.debug_step_over", Some("f10"), StepOver),
        cmd!("cmd.debug_step_into", Some("f11"), StepInto),
        cmd!("cmd.debug_step_out", Some("shift-f11"), StepOut),
        cmd!("cmd.debug_toggle_breakpoint", Some("f9"), ToggleBreakpoint),
        cmd!("cmd.debug_edit_breakpoint", Some("shift-f9"), EditBreakpoint),
        cmd!("cmd.source_control", Some("ctrl-shift-g"), ShowSourceControl),
        cmd!("cmd.plugin_install", None, InstallPluginFromFolder),
        cmd!("cmd.plugin_install_package", None, InstallPluginFromPackage),
        cmd!("cmd.plugin_install_url", None, InstallPluginFromUrl),
        cmd!("cmd.plugin_show", None, ShowPlugins),
        cmd!("cmd.plugin_folder", None, OpenPluginsFolder),
        cmd!("cmd.git_branch", None, GitSwitchBranch),
        cmd!("cmd.git_pull", None, GitPull),
        cmd!("cmd.git_push", None, GitPush),
        cmd!("cmd.git_fetch", None, GitFetch),
        cmd!("cmd.git_open_changes", None, GitOpenChanges),
        cmd!("cmd.git_file_history", None, GitFileHistory),
        cmd!("cmd.git_open_changes_side", None, GitOpenChangesSideBySide),
        cmd!("cmd.git_stash", None, GitStash),
        cmd!("cmd.git_stash_pop", None, GitStashPop),
        cmd!("cmd.git_refresh", None, GitRefresh),
        cmd!("cmd.terminal_new", Some("ctrl-shift-`"), NewTerminal),
        cmd!("cmd.terminal_kill", None, KillTerminal),
        cmd!("cmd.go_to_definition", Some("f12"), crate::editor::GoToDefinition),
        cmd!("cmd.format", Some("shift-alt-f"), crate::editor::FormatDocument),
        cmd!("cmd.conflict_accept_current", None, crate::editor::AcceptCurrentChange),
        cmd!("cmd.conflict_accept_incoming", None, crate::editor::AcceptIncomingChange),
        cmd!("cmd.conflict_accept_both", None, crate::editor::AcceptBothChanges),
        cmd!("cmd.conflict_next", None, crate::editor::NextConflict),
        cmd!("cmd.conflict_previous", None, crate::editor::PreviousConflict),
        cmd!("cmd.find_references", Some("shift-f12"), crate::editor::FindReferences),
        cmd!("cmd.rename_symbol", Some("f2"), crate::editor::RenameSymbol),
        cmd!("cmd.quick_fix", Some("ctrl-."), crate::editor::QuickFix),
        cmd!("cmd.parameter_hints", Some("ctrl-shift-space"), crate::editor::TriggerParameterHints),
        cmd!("cmd.suggest", Some("ctrl-space"), crate::editor::TriggerCompletion),
        cmd!("cmd.undo", Some("ctrl-z"), Undo),
        cmd!("cmd.redo", Some("ctrl-y"), Redo),
        cmd!("cmd.toggle_comment", Some("ctrl-/"), ToggleComment),
        cmd!("cmd.select_all", Some("ctrl-a"), SelectAll),
        cmd!("cmd.expand_line", Some("ctrl-l"), SelectLine),
        cmd!("cmd.add_next", Some("ctrl-d"), SelectNextOccurrence),
        cmd!("cmd.cursor_above", Some("ctrl-alt-up"), AddCursorAbove),
        cmd!("cmd.cursor_below", Some("ctrl-alt-down"), AddCursorBelow),
        cmd!("cmd.indent", Some("tab"), Indent),
        cmd!("cmd.outdent", Some("shift-tab"), Outdent),
        cmd!("cmd.check_updates", None, CheckForUpdates),
        cmd!("cmd.restart_update", None, RestartToUpdate),
        cmd!("cmd.release_notes", None, ShowReleaseNotes),
        cmd!("cmd.quit", Some("ctrl-q"), Quit),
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
        KeyBinding::new("ctrl-shift-o", GoToSymbol, None),
        KeyBinding::new("ctrl-t", GoToWorkspaceSymbol, None),
        KeyBinding::new("ctrl-k ctrl-o", OpenFolder, None),
        KeyBinding::new("ctrl-o", OpenFile, None),
        KeyBinding::new("ctrl-n", NewFile, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("ctrl-\\", SplitEditorRight, None),
        KeyBinding::new("ctrl-k ctrl-\\", SplitEditorDown, None),
        KeyBinding::new("ctrl-k ctrl-right", FocusNextGroup, None),
        KeyBinding::new("ctrl-k ctrl-left", FocusPreviousGroup, None),
        KeyBinding::new("ctrl-alt-right", MoveEditorToNextGroup, None),
        KeyBinding::new("ctrl-alt-left", MoveEditorToPreviousGroup, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-k ctrl-t", SelectTheme, None),
        KeyBinding::new("ctrl-k ctrl-s", OpenKeyboardShortcuts, None),
        KeyBinding::new("alt-y", ShowClaude, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-f", Find, None),
        KeyBinding::new("ctrl-h", FindReplace, None),
        KeyBinding::new("ctrl-shift-f", FindInFiles, None),
        KeyBinding::new("ctrl-shift-h", ReplaceInFiles, None),
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        KeyBinding::new("ctrl-shift-m", ToggleProblems, None),
        KeyBinding::new("ctrl-shift-g", ShowSourceControl, None),
        KeyBinding::new("ctrl-shift-e", ShowExplorer, None),
        KeyBinding::new("ctrl-shift-x", ShowExtensions, None),
        KeyBinding::new("ctrl-shift-d", ShowRunAndDebug, None),
        KeyBinding::new("f5", StartDebugging, None),
        KeyBinding::new("shift-f5", StopDebugging, None),
        KeyBinding::new("ctrl-shift-f5", RestartDebugging, None),
        KeyBinding::new("f6", PauseDebugging, None),
        KeyBinding::new("f10", StepOver, None),
        KeyBinding::new("f11", StepInto, None),
        KeyBinding::new("shift-f11", StepOut, None),
        KeyBinding::new("f9", ToggleBreakpoint, Some("Editor")),
        KeyBinding::new("shift-f9", EditBreakpoint, Some("Editor")),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-shift-b", RunTask, None),
        KeyBinding::new("alt-z", ToggleWordWrap, None),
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
        KeyBinding::new("shift-f12", crate::editor::FindReferences, e),
        KeyBinding::new("f2", crate::editor::RenameSymbol, e),
        KeyBinding::new("ctrl-.", crate::editor::QuickFix, e),
        KeyBinding::new("ctrl-shift-space", crate::editor::TriggerParameterHints, e),
        KeyBinding::new("escape", crate::editor::SignatureDismiss, Some("Editor && showing_signature")),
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
    crate::debug::bind_keys(cx);
    crate::claude_panel::bind_keys(cx);
    crate::ai_panel::bind_keys(cx);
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
