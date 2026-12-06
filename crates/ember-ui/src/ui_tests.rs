//! Headless UI tests: real keystrokes go through the real keymap into the real
//! views, on GPUI's test platform (no window on the user's desktop).

use crate::actions;
use crate::editor::Editor;
use crate::theme::{SettingsState, ThemeState};
use crate::workspace::Workspace;
use ember_text::Buffer;
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(SettingsState(ember_settings::Settings::default()));
        cx.set_global(ThemeState(ember_theme::ember_dark()));
        actions::bind_keys(cx);
    });
}

fn editor_window<'a>(text: &str, cx: &'a mut TestAppContext) -> (Entity<Editor>, &'a mut VisualTestContext) {
    init(cx);
    let text = text.to_string();
    let (editor, vcx) = cx.add_window_view(|_, cx| Editor::new(Buffer::from_text(&text), None, cx));
    vcx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    (editor, vcx)
}

fn text(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> String {
    editor.read_with(cx, |e, _| e.state.buffer.text())
}

#[gpui::test]
fn typing_newline_indent_and_undo(cx: &mut TestAppContext) {
    let (editor, cx) = editor_window("fn main() {\n    let name = 1;\n}", cx);
    cx.simulate_keystrokes("down end enter");
    cx.simulate_input("// typed");
    assert_eq!(text(&editor, cx), "fn main() {\n    let name = 1;\n    // typed\n}");
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&editor, cx), "fn main() {\n    let name = 1;\n    \n}");
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&editor, cx), "fn main() {\n    let name = 1;\n}");
    cx.simulate_keystrokes("ctrl-y ctrl-y");
    assert_eq!(text(&editor, cx), "fn main() {\n    let name = 1;\n    // typed\n}");
}

#[gpui::test]
fn ctrl_d_renames_all_occurrences(cx: &mut TestAppContext) {
    let (editor, cx) = editor_window("let name = 1;\nprint(name);", cx);
    cx.simulate_keystrokes("right right right right right ctrl-d ctrl-d");
    cx.simulate_input("flame");
    assert_eq!(text(&editor, cx), "let flame = 1;\nprint(flame);");
}

#[gpui::test]
fn multi_cursor_and_comment_toggle(cx: &mut TestAppContext) {
    let (editor, cx) = editor_window("a\nb\nc", cx);
    cx.simulate_keystrokes("ctrl-alt-down ctrl-alt-down");
    cx.simulate_input("x");
    assert_eq!(text(&editor, cx), "xa\nxb\nxc");
    cx.simulate_keystrokes("escape ctrl-a ctrl-/");
    // Untitled buffers are plain text: no comment syntax, so nothing changes.
    assert_eq!(text(&editor, cx), "xa\nxb\nxc");
}

#[gpui::test]
fn clipboard_roundtrip(cx: &mut TestAppContext) {
    let (editor, cx) = editor_window("one\ntwo", cx);
    cx.simulate_keystrokes("ctrl-x");
    assert_eq!(text(&editor, cx), "two");
    cx.simulate_keystrokes("end ctrl-v");
    assert_eq!(text(&editor, cx), "twoone\n");
}

#[gpui::test]
fn open_folder_quick_open_edit_and_save(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/lib.rs"), "pub fn a() {}\r\n").unwrap();
    std::fs::write(dir.path().join("README.md"), "# demo\n").unwrap();
    let root = dir.path().to_path_buf();

    let (ws, cx) = cx.add_window_view(Workspace::new);
    // Same as `run()`: the workspace has focus at startup.
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();

    // Quick open, fuzzy-find lib.rs, open it.
    assert_eq!(ws.read_with(cx, |ws, _| ws.files_for_test()), Some(2), "files indexed");
    cx.simulate_keystrokes("ctrl-p");
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test()).expect("ctrl-p opens quick open");
    cx.simulate_input("lib");
    let (query, items, matches, loading) = palette.read_with(cx, |p, _| p.debug_state());
    assert_eq!((query.as_str(), items, matches, loading), ("lib", 2, 1, false));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().expect("an editor is open"));
    assert_eq!(editor.read_with(cx, |e, _| e.path().map(|p| p.to_path_buf())), Some(root.join("src/lib.rs")));

    // Edit and save; CRLF line endings must survive.
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("// end");
    assert!(editor.read_with(cx, |e, _| e.state.is_dirty()));
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert!(!editor.read_with(cx, |e, _| e.state.is_dirty()));
    let saved = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
    assert_eq!(saved, "pub fn a() {}\r\n// end");
}

#[gpui::test]
fn check_for_updates_explains_why_a_dev_build_cannot_update(cx: &mut TestAppContext) {
    init(cx);
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.dispatch_action(actions::CheckForUpdates);
    cx.run_until_parked();
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    // Test builds are never official release builds, so nothing is downloaded.
    assert!(
        notices.iter().any(|n| n.contains("can't update itself: this is not an official release build")
            || n.contains("no data folder")),
        "{notices:?}"
    );
}

#[gpui::test]
fn check_for_updates_respects_channel_none(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        let mut settings = ember_settings::Settings::default();
        settings.update.channel = ember_settings::UpdateChannel::None;
        cx.set_global(SettingsState(settings));
    });
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.dispatch_action(actions::CheckForUpdates);
    cx.run_until_parked();
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n.contains("turned off")), "{notices:?}");
}
