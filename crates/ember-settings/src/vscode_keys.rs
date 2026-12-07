//! Importing a VS Code `keybindings.json`: shortcuts for commands Ember Code
//! has are translated to `keybindings.toml` entries; the rest are listed as
//! skipped. `when` clauses are ignored (each command keeps its own context).

use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// VS Code command id → Ember Code action name.
const COMMANDS: &[(&str, &str)] = &[
    ("workbench.action.showCommands", "workspace::CommandPalette"),
    ("workbench.action.quickOpen", "workspace::QuickOpen"),
    ("workbench.action.gotoSymbol", "workspace::GoToSymbol"),
    ("workbench.action.showAllSymbols", "workspace::GoToWorkspaceSymbol"),
    ("workbench.action.files.openFolder", "workspace::OpenFolder"),
    ("workbench.action.files.openFile", "workspace::OpenFile"),
    ("workbench.action.files.openFileFolder", "workspace::OpenFile"),
    ("workbench.action.files.newUntitledFile", "workspace::NewFile"),
    ("workbench.action.files.save", "editor::Save"),
    ("workbench.action.closeActiveEditor", "workspace::CloseTab"),
    ("workbench.action.nextEditor", "workspace::NextTab"),
    ("workbench.action.previousEditor", "workspace::PrevTab"),
    ("workbench.action.toggleSidebarVisibility", "workspace::ToggleSidebar"),
    ("editor.action.toggleMinimap", "workspace::ToggleMinimap"),
    ("editor.action.toggleWordWrap", "workspace::ToggleWordWrap"),
    ("workbench.action.splitEditor", "workspace::SplitEditorRight"),
    ("workbench.action.splitEditorRight", "workspace::SplitEditorRight"),
    ("workbench.action.splitEditorDown", "workspace::SplitEditorDown"),
    ("workbench.action.splitEditorOrthogonal", "workspace::SplitEditorDown"),
    ("workbench.action.focusNextGroup", "workspace::FocusNextGroup"),
    ("workbench.action.focusPreviousGroup", "workspace::FocusPreviousGroup"),
    ("workbench.action.moveEditorToNextGroup", "workspace::MoveEditorToNextGroup"),
    ("workbench.action.moveEditorToPreviousGroup", "workspace::MoveEditorToPreviousGroup"),
    ("workbench.action.selectTheme", "workspace::SelectTheme"),
    ("workbench.action.openSettings", "workspace::OpenSettings"),
    ("workbench.action.openSettings2", "workspace::OpenSettings"),
    ("workbench.action.openSettingsJson", "workspace::OpenSettingsFile"),
    ("workbench.action.openGlobalKeybindings", "workspace::OpenKeyboardShortcuts"),
    ("workbench.action.openGlobalKeybindingsFile", "workspace::OpenKeybindingsFile"),
    ("actions.find", "workspace::Find"),
    ("editor.action.startFindReplaceAction", "workspace::FindReplace"),
    ("workbench.action.findInFiles", "workspace::FindInFiles"),
    ("workbench.view.search", "workspace::FindInFiles"),
    ("workbench.action.replaceInFiles", "workspace::ReplaceInFiles"),
    ("workbench.action.terminal.toggleTerminal", "workspace::ToggleTerminal"),
    ("workbench.actions.view.problems", "workspace::ToggleProblems"),
    ("workbench.action.togglePanel", "workspace::ToggleTerminal"),
    ("workbench.action.terminal.new", "workspace::NewTerminal"),
    ("workbench.action.terminal.kill", "workspace::KillTerminal"),
    ("workbench.action.terminal.split", "terminal::SplitTerminal"),
    ("workbench.action.terminal.focusNextPane", "terminal::FocusNextPane"),
    ("workbench.action.terminal.focusPreviousPane", "terminal::FocusPreviousPane"),
    ("workbench.action.terminal.focusFind", "terminal::FindInTerminal"),
    ("merge-conflict.accept.current", "editor::AcceptCurrentChange"),
    ("merge-conflict.accept.incoming", "editor::AcceptIncomingChange"),
    ("merge-conflict.accept.both", "editor::AcceptBothChanges"),
    ("merge-conflict.next", "editor::NextConflict"),
    ("merge-conflict.previous", "editor::PreviousConflict"),
    ("workbench.action.tasks.build", "workspace::RunTask"),
    ("workbench.action.tasks.runTask", "workspace::RunTask"),
    ("workbench.action.tasks.reRunTask", "workspace::RerunTask"),
    ("workbench.view.explorer", "workspace::ShowExplorer"),
    ("workbench.view.extensions", "workspace::ShowExtensions"),
    ("workbench.view.debug", "workspace::ShowRunAndDebug"),
    ("workbench.view.scm", "workspace::ShowSourceControl"),
    ("workbench.action.debug.start", "workspace::StartDebugging"),
    ("workbench.action.debug.continue", "workspace::StartDebugging"),
    ("workbench.action.debug.stop", "workspace::StopDebugging"),
    ("workbench.action.debug.restart", "workspace::RestartDebugging"),
    ("workbench.action.debug.pause", "workspace::PauseDebugging"),
    ("workbench.action.debug.stepOver", "workspace::StepOver"),
    ("workbench.action.debug.stepInto", "workspace::StepInto"),
    ("workbench.action.debug.stepOut", "workspace::StepOut"),
    ("editor.debug.action.toggleBreakpoint", "workspace::ToggleBreakpoint"),
    ("editor.debug.action.conditionalBreakpoint", "workspace::EditBreakpoint"),
    ("editor.action.revealDefinition", "editor::GoToDefinition"),
    ("editor.action.goToDeclaration", "editor::GoToDefinition"),
    ("editor.action.formatDocument", "editor::FormatDocument"),
    ("editor.action.goToReferences", "editor::FindReferences"),
    ("editor.action.referenceSearch.trigger", "editor::FindReferences"),
    ("editor.action.rename", "editor::RenameSymbol"),
    ("editor.action.quickFix", "editor::QuickFix"),
    ("editor.action.triggerParameterHints", "editor::TriggerParameterHints"),
    ("editor.action.triggerSuggest", "editor::TriggerCompletion"),
    ("undo", "editor::Undo"),
    ("redo", "editor::Redo"),
    ("editor.action.commentLine", "editor::ToggleComment"),
    ("editor.action.selectAll", "editor::SelectAll"),
    ("expandLineSelection", "editor::SelectLine"),
    ("editor.action.addSelectionToNextFindMatch", "editor::SelectNextOccurrence"),
    ("editor.action.insertCursorAbove", "editor::AddCursorAbove"),
    ("editor.action.insertCursorBelow", "editor::AddCursorBelow"),
    ("claude-vscode.focus", "workspace::ShowClaude"),
    ("claude-code.focusInput", "workspace::ShowClaude"),
];

/// Every Ember Code action a VS Code command maps to (for checks).
pub fn ember_actions() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|(_, e)| *e)
}

/// Where VS Code (and its common builds) keep the user's keybindings.
pub fn keybindings_files() -> Vec<PathBuf> {
    super::vscode::settings_files()
        .into_iter()
        .filter_map(|p| Some(p.parent()?.join("keybindings.json")))
        .filter(|p| p.is_file())
        .collect()
}

/// VS Code key syntax (`ctrl+shift+p`, `ctrl+k ctrl+s`, `cmd+=`) → Ember's
/// (`ctrl-shift-p`, `ctrl-k ctrl-s`, `cmd-=`). None for keys Ember can't express.
pub fn translate_keys(keys: &str) -> Option<String> {
    let mut chords = Vec::new();
    for chord in keys.split_whitespace() {
        // A trailing "+" key appears as "ctrl++".
        let (mods, key) = match chord.strip_suffix("++") {
            Some(m) => (m, "+"),
            None => match chord.rsplit_once('+') {
                Some((m, k)) => (m, k),
                None => ("", chord),
            },
        };
        let mut parts: Vec<String> = Vec::new();
        for m in mods.split('+').filter(|m| !m.is_empty()) {
            parts.push(
                match m.to_ascii_lowercase().as_str() {
                    "ctrl" => "ctrl",
                    "shift" => "shift",
                    "alt" | "option" => "alt",
                    "cmd" | "win" | "meta" => "cmd",
                    _ => return None,
                }
                .to_string(),
            );
        }
        let key = key.to_ascii_lowercase();
        let key = match key.as_str() {
            "pageup" | "pagedown" | "home" | "end" | "insert" | "delete" | "backspace" | "tab" | "enter" | "escape"
            | "space" | "up" | "down" | "left" | "right" => key,
            k if k.chars().count() == 1 => key,
            k if k.starts_with('f') && k[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) => key,
            _ => return None,
        };
        parts.push(key);
        chords.push(parts.join("-"));
    }
    (!chords.is_empty() && chords.len() <= 2).then(|| chords.join(" "))
}

/// The result: new shortcuts per Ember command (an empty list means "no
/// shortcut": VS Code only removed its defaults), and what was skipped.
#[derive(Debug, Default, PartialEq)]
pub struct KeyImport {
    pub commands: BTreeMap<&'static str, Vec<String>>,
    pub skipped: Vec<String>,
}

pub fn translate_keybindings(json: &Json) -> KeyImport {
    let mut import = KeyImport::default();
    let mut removed: Vec<&'static str> = Vec::new();
    for entry in json.as_array().into_iter().flatten() {
        let (Some(key), Some(command)) =
            (entry.get("key").and_then(Json::as_str), entry.get("command").and_then(Json::as_str))
        else {
            continue;
        };
        let (removal, id) = match command.strip_prefix('-') {
            Some(id) => (true, id),
            None => (false, command),
        };
        let Some(&(_, ember)) = COMMANDS.iter().find(|(v, _)| *v == id) else {
            import.skipped.push(format!("{key} → {command}"));
            continue;
        };
        if removal {
            removed.push(ember);
            continue;
        }
        match translate_keys(key) {
            Some(keys) => {
                let list = import.commands.entry(ember).or_default();
                if !list.contains(&keys) {
                    list.push(keys);
                }
            }
            None => import.skipped.push(format!("{key} → {command}")),
        }
    }
    // Defaults VS Code removed without a replacement: no shortcut in Ember either.
    for ember in removed {
        import.commands.entry(ember).or_insert_with(|| vec![String::new()]);
    }
    import
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_syntax() {
        assert_eq!(translate_keys("ctrl+shift+p").as_deref(), Some("ctrl-shift-p"));
        assert_eq!(translate_keys("ctrl+k ctrl+s").as_deref(), Some("ctrl-k ctrl-s"));
        assert_eq!(translate_keys("Cmd+Alt+Up").as_deref(), Some("cmd-alt-up"));
        assert_eq!(translate_keys("ctrl++").as_deref(), Some("ctrl-+"));
        assert_eq!(translate_keys("ctrl+`").as_deref(), Some("ctrl-`"));
        assert_eq!(translate_keys("f12").as_deref(), Some("f12"));
        assert_eq!(translate_keys("ctrl+numpad_add"), None);
        assert_eq!(translate_keys("hyper+x"), None);
        assert_eq!(translate_keys("a b c"), None, "at most two steps");
    }

    #[test]
    fn translates_entries_and_lists_the_rest() {
        let json = super::super::vscode::parse_jsonc(
            r#"[
            // mine
            { "key": "ctrl+e", "command": "workbench.action.quickOpen" },
            { "key": "ctrl+k p", "command": "workbench.action.quickOpen" },
            { "key": "ctrl+p", "command": "-workbench.action.quickOpen" },
            { "key": "ctrl+b", "command": "-workbench.action.toggleSidebarVisibility" },
            { "key": "alt+enter", "command": "editor.action.quickFix", "when": "editorTextFocus" },
            { "key": "ctrl+shift+l", "command": "gitlens.toggleFileBlame" },
            { "key": "ctrl+numpad_add", "command": "workbench.action.zoomIn" },
        ]"#,
        )
        .unwrap();
        let import = translate_keybindings(&json);
        assert_eq!(import.commands["workspace::QuickOpen"], ["ctrl-e", "ctrl-k p"]);
        assert_eq!(import.commands["workspace::ToggleSidebar"], [""], "removed without a replacement");
        assert_eq!(import.commands["editor::QuickFix"], ["alt-enter"]);
        assert_eq!(
            import.skipped,
            ["ctrl+shift+l → gitlens.toggleFileBlame", "ctrl+numpad_add → workbench.action.zoomIn"]
        );
    }
}
