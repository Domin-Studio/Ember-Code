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
fn dragging_the_scrollbar_scrolls(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let long: String = (0..500).map(|i| format!("line {i}\n")).collect();
    let (editor, cx) = editor_window(&long, cx);
    cx.run_until_parked();
    let (scroll, sb) = editor.read_with(cx, |e, _| e.scrollbar_for_test());
    let track = sb.expect("a 500-line file has a scrollbar");
    assert_eq!(scroll, 0.);

    // Click near the bottom of the track: the thumb jumps there.
    let x = track.center().x;
    cx.simulate_mouse_down(point(x, track.bottom() - px(2.)), MouseButton::Left, Modifiers::none());
    let (scroll, _) = editor.read_with(cx, |e, _| e.scrollbar_for_test());
    assert!(scroll > 0., "track click scrolled ({scroll})");

    // Drag back to the top (keeps dragging even far outside the editor).
    cx.simulate_mouse_move(point(x - px(400.), track.top() - px(300.)), MouseButton::Left, Modifiers::none());
    let (scroll, _) = editor.read_with(cx, |e, _| e.scrollbar_for_test());
    assert_eq!(scroll, 0., "dragged to the top");
    cx.simulate_mouse_up(point(x, track.top()), MouseButton::Left, Modifiers::none());

    // A click in the text still places the cursor (not a scrollbar drag).
    cx.simulate_click(point(track.left() - px(300.), track.top() + px(5.)), Modifiers::none());
    let (scroll, _) = editor.read_with(cx, |e, _| e.scrollbar_for_test());
    assert_eq!(scroll, 0.);
}

#[gpui::test]
fn minimap_follows_the_setting(cx: &mut TestAppContext) {
    let (editor, cx) = editor_window("fn main() {}\n", cx);
    cx.run_until_parked();
    let mm = editor.read_with(cx, |e, _| e.minimap_for_test());
    assert!(mm.is_some(), "on by default in a wide editor");

    cx.update(|_, cx| gpui::BorrowAppContext::update_global::<SettingsState, _>(cx, |s, _| s.0.editor.minimap = false));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |e, _| e.minimap_for_test()), None);
}

#[gpui::test]
fn word_wrap_splits_long_lines_into_rows(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    let word = "word ".repeat(200);
    let (editor, cx) = editor_window(&format!("short\n{word}\nend"), cx);
    cx.run_until_parked();
    let rows = editor.read_with(cx, |e, _| e.rows_for_test());
    assert_eq!(rows.iter().filter(|r| r.0 == 1).count(), 1, "no wrapping by default");

    cx.update(|_, cx| {
        gpui::BorrowAppContext::update_global::<SettingsState, _>(cx, |s, _| s.0.editor.word_wrap = true)
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let rows = editor.read_with(cx, |e, _| e.rows_for_test());
    let long: Vec<_> = rows.iter().filter(|r| r.0 == 1).collect();
    assert!(long.len() > 3, "the long line wraps: {long:?}");
    for pair in long.windows(2) {
        assert_eq!(pair[0].2, pair[1].1, "rows continue where the previous one ended");
        assert_eq!(pair[0].2 % 5, 0, "breaks fall after a blank (between words)");
    }

    // Down from "short" lands on the first row of the long line, then the second row.
    cx.simulate_keystrokes("ctrl-home end down");
    let head = editor.read_with(cx, |e, _| e.state.selections().primary().head);
    assert_eq!(head, 6 + 5, "same column on the next visual row");
    cx.simulate_keystrokes("down");
    let head = editor.read_with(cx, |e, _| e.state.selections().primary().head);
    assert_eq!(head, 6 + long[1].1 + 5, "moved one visual row, not to the next line");

    // Clicking a wrapped row puts the cursor on that row.
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let target = 6 + long[2].1 + 2;
    let p = editor.read_with(cx, |e, _| e.point_for_test(target)).expect("third row visible");
    cx.simulate_click(p, Modifiers::none());
    let head = editor.read_with(cx, |e, _| e.state.selections().primary().head);
    assert_eq!(head, target);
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
fn ctrl_shift_e_shows_and_focuses_the_explorer(cx: &mut TestAppContext) {
    init(cx);
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    // No folder, so no repository: Source Control shows a message and no
    // commit box. Regression: focus went to the hidden box and Ctrl+B died.
    cx.simulate_keystrokes("ctrl-shift-g");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (true, false));
    cx.simulate_keystrokes("ctrl-b");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (false, false));
    // Without a folder the explorer isn't shown either (regression: focus
    // went to it anyway), so the next shortcut must still work.
    cx.simulate_keystrokes("ctrl-shift-e");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (true, true));
    cx.simulate_keystrokes("ctrl-shift-f");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (true, false));
    cx.simulate_keystrokes("ctrl-b");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (false, false));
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

/// A workspace with one file open and focused in the editor.
fn workspace_with_file<'a>(
    content: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, Entity<Editor>, tempfile::TempDir, &'a mut VisualTestContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, content).unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().expect("file opened"));
    (ws, editor, dir, cx)
}

const FIRE: &str = "fire one\nfire two\nFIRE three\nfirefly\n";

fn find_state(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> (usize, Option<usize>, Option<String>) {
    let bar = ws.read_with(cx, |ws, _| ws.find_bar_for_test()).expect("find bar is open");
    bar.read_with(cx, |b, _| b.debug_state())
}

fn selection(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> std::ops::Range<usize> {
    editor.read_with(cx, |e, _| e.state.selections().primary().range())
}

#[gpui::test]
fn find_steps_through_matches_and_toggles_options(cx: &mut TestAppContext) {
    let (ws, editor, _dir, cx) = workspace_with_file(FIRE, cx);
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("fire");
    assert_eq!(find_state(&ws, cx), (4, Some(0), None), "case-insensitive, includes 'firefly'");
    assert_eq!(selection(&editor, cx), 0..4);

    cx.simulate_keystrokes("enter");
    assert_eq!(find_state(&ws, cx).1, Some(1));
    assert_eq!(selection(&editor, cx), 9..13);
    cx.simulate_keystrokes("shift-enter shift-enter");
    assert_eq!(find_state(&ws, cx).1, Some(3), "wraps backwards to the last match");

    cx.simulate_keystrokes("alt-c");
    assert_eq!(find_state(&ws, cx).0, 3, "Match Case drops FIRE");
    cx.simulate_keystrokes("alt-w");
    assert_eq!(find_state(&ws, cx).0, 2, "Whole Word drops firefly");

    cx.simulate_keystrokes("escape");
    assert!(ws.read_with(cx, |ws, _| ws.find_bar_for_test()).is_none(), "Escape closes the bar");
    assert!(cx.update(|window, cx| editor.focus_handle(cx).is_focused(window)), "focus returns to the editor");
}

#[gpui::test]
fn replace_all_is_one_undo_step_from_the_editor(cx: &mut TestAppContext) {
    let (ws, editor, _dir, cx) = workspace_with_file(FIRE, cx);
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("fire");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("ember");
    cx.simulate_keystrokes("ctrl-alt-enter");
    assert_eq!(text(&editor, cx), "ember one\nember two\nember three\nemberfly\n");
    assert_eq!(find_state(&ws, cx).0, 0, "matches are recomputed after the edit");

    cx.simulate_keystrokes("escape ctrl-z");
    assert_eq!(text(&editor, cx), FIRE);
}

#[gpui::test]
fn replace_next_with_regex_groups(cx: &mut TestAppContext) {
    let (ws, editor, _dir, cx) = workspace_with_file(FIRE, cx);
    cx.simulate_keystrokes("ctrl-h alt-r alt-c");
    cx.simulate_input(r"fire (\w+)");
    assert_eq!(find_state(&ws, cx), (2, Some(0), None));
    cx.simulate_keystrokes("tab");
    cx.simulate_input("$1 fire");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&editor, cx), "one fire\nfire two\nFIRE three\nfirefly\n");
    assert_eq!(selection(&editor, cx), 9..17, "moved to the next match");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&editor, cx), "one fire\ntwo fire\nFIRE three\nfirefly\n");
}

#[gpui::test]
fn invalid_regex_is_reported_not_fatal(cx: &mut TestAppContext) {
    let (ws, _editor, _dir, cx) = workspace_with_file(FIRE, cx);
    cx.simulate_keystrokes("ctrl-f alt-r");
    cx.simulate_input("fire(");
    let (n, active, error) = find_state(&ws, cx);
    assert_eq!((n, active), (0, None));
    assert!(error.is_some_and(|e| e.contains("unclosed")));
}

#[gpui::test]
fn find_is_seeded_from_the_selection(cx: &mut TestAppContext) {
    let (ws, editor, _dir, cx) = workspace_with_file(FIRE, cx);
    cx.update(|_, cx| editor.update(cx, |e, cx| e.reveal_range(9..13, cx)));
    cx.simulate_keystrokes("ctrl-f");
    assert_eq!(find_state(&ws, cx), (4, Some(1), None), "query 'fire' from the selection, current match kept");
}

/// A workspace on a temp folder (`src/lib.rs`, `README.md`) with the explorer focused.
fn workspace_with_explorer(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, Entity<crate::explorer::Explorer>, tempfile::TempDir, &mut VisualTestContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/lib.rs"), "").unwrap();
    std::fs::write(dir.path().join("README.md"), "").unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root, window, cx)));
    cx.run_until_parked();
    let explorer = ws.read_with(cx, |ws, _| ws.explorer_for_test());
    cx.update(|window, cx| window.focus(&explorer.focus_handle(cx)));
    (ws, explorer, dir, cx)
}

fn rows(explorer: &Entity<crate::explorer::Explorer>, cx: &mut VisualTestContext) -> Vec<String> {
    explorer.read_with(cx, |e, _| e.debug_rows())
}

#[gpui::test]
fn explorer_creates_and_renames_files_and_tabs_follow(cx: &mut TestAppContext) {
    let (ws, explorer, dir, cx) = workspace_with_explorer(cx);
    assert_eq!(rows(&explorer, cx), ["src", "README.md"]);

    cx.dispatch_action(crate::explorer::NewFile);
    assert!(explorer.read_with(cx, |e, _| e.is_editing()));
    cx.simulate_input("notes.md");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(dir.path().join("notes.md").is_file(), "file created on disk");
    assert_eq!(rows(&explorer, cx), ["src", "notes.md", "README.md"]);
    let paths = ws.read_with(cx, |ws, cx| ws.editor_paths_for_test(cx));
    assert_eq!(paths, [Some(dir.path().join("notes.md"))], "new file opens in a tab");

    // F2 renames the selected (new) file; the stem is preselected, so typing replaces it.
    cx.update(|window, cx| window.focus(&explorer.focus_handle(cx)));
    cx.simulate_keystrokes("f2");
    cx.simulate_input("todo");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(dir.path().join("todo.md").is_file() && !dir.path().join("notes.md").exists());
    let paths = ws.read_with(cx, |ws, cx| ws.editor_paths_for_test(cx));
    assert_eq!(paths, [Some(dir.path().join("todo.md"))], "open tab follows the rename");
}

#[gpui::test]
fn explorer_new_folder_inside_selected_folder_and_escape_cancels(cx: &mut TestAppContext) {
    let (_ws, explorer, dir, cx) = workspace_with_explorer(cx);
    // Select "src" (expands it), then create a folder inside it.
    cx.update(|_, cx| explorer.update(cx, |e, cx| e.reveal(&dir.path().join("src"), cx)));
    cx.dispatch_action(crate::explorer::NewFolder);
    cx.simulate_input("util");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(dir.path().join("src/util").is_dir());
    assert_eq!(rows(&explorer, cx), ["src", "  util", "  lib.rs", "README.md"]);

    cx.update(|window, cx| window.focus(&explorer.focus_handle(cx)));
    cx.dispatch_action(crate::explorer::NewFile);
    cx.simulate_input("never.txt");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!explorer.read_with(cx, |e, _| e.is_editing()));
    assert!(!dir.path().join("src/util/never.txt").exists(), "Escape creates nothing");
}

#[gpui::test]
fn explorer_rejects_invalid_names(cx: &mut TestAppContext) {
    let (ws, _explorer, dir, cx) = workspace_with_explorer(cx);
    cx.dispatch_action(crate::explorer::NewFile);
    cx.simulate_input("a/b.txt");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!dir.path().join("a").exists());
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(!notices.is_empty(), "an error is shown");
}

#[gpui::test]
fn explorer_delete_asks_first(cx: &mut TestAppContext) {
    let (_ws, explorer, dir, cx) = workspace_with_explorer(cx);
    let readme = dir.path().join("README.md");
    cx.update(|_, cx| explorer.update(cx, |e, cx| e.reveal(&readme, cx)));
    cx.simulate_keystrokes("delete");
    assert!(cx.has_pending_prompt(), "Delete asks for confirmation");
    // Cancel: the test must never move real files to the user's Recycle Bin.
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(readme.exists());
}

#[gpui::test]
fn files_changed_on_disk_reload_unless_dirty(cx: &mut TestAppContext) {
    let (ws, editor, _dir, cx) = workspace_with_file("one\n", cx);
    let path = editor.read_with(cx, |e, _| e.path().unwrap().to_path_buf());
    let changed =
        |p: &std::path::Path| ember_project::watch::Changes { dirs: vec![], files: vec![p.to_path_buf()], git: false };

    // Clean editor: adopt the new contents and stay clean.
    std::fs::write(&path, "two\r\n").unwrap();
    cx.update(|_, cx| ws.update(cx, |ws, cx| ws.on_disk_changes(changed(&path), cx)));
    cx.run_until_parked();
    assert_eq!(text(&editor, cx), "two\n");
    assert!(!editor.read_with(cx, |e, _| e.state.is_dirty()));
    // The reload is undoable like any edit.
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&editor, cx), "one\n");
    cx.simulate_keystrokes("ctrl-y");

    // Dirty editor: keep the user's text and warn.
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("mine");
    std::fs::write(&path, "theirs\n").unwrap();
    cx.update(|_, cx| ws.update(cx, |ws, cx| ws.on_disk_changes(changed(&path), cx)));
    cx.run_until_parked();
    assert_eq!(text(&editor, cx), "two\nmine");
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n.contains("changed on disk")), "{notices:?}");
}

#[gpui::test]
fn syntax_highlighting_follows_edits_and_language(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    let names = |cx: &mut VisualTestContext| editor.update(cx, |e, _| e.highlight_names_for_test());

    let before = names(cx);
    assert!(before.contains(&("fn".to_string(), "keyword")), "{before:?}");

    // Typing a string literal is picked up by the incremental re-parse.
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("const S: &str = \"ember\";");
    let after = names(cx);
    assert!(after.iter().any(|(t, n)| t == "\"ember\"" && *n == "string"), "{after:?}");
    assert!(after.contains(&("const".to_string(), "keyword")), "{after:?}");

    // Renaming to a language without a grammar turns highlighting off.
    let txt = dir.path().join("main.txt");
    cx.update(|_, cx| editor.update(cx, |e, cx| e.set_path(txt.clone(), cx)));
    assert!(names(cx).is_empty());
}

#[gpui::test]
fn find_in_files_lists_matches_and_opens_them(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn ember() {}\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "nothing here\n").unwrap();
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("docs/d.md"), "Ember\nember again\n").unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();

    cx.simulate_keystrokes("ctrl-shift-f");
    cx.simulate_input("ember");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let search = ws.read_with(cx, |ws, _| ws.search_for_test());
    assert_eq!(search.read_with(cx, |s, _| s.debug_state()), (2, 3, false, None), "2 files, 3 matches");

    cx.simulate_keystrokes("alt-c");
    cx.run_until_parked();
    assert_eq!(search.read_with(cx, |s, _| s.debug_state()).1, 2, "Match Case drops 'Ember'");

    // Results are sorted by path: a.rs first. Row 1 is its first match line.
    cx.update(|_, cx| search.update(cx, |s, cx| s.click_row_for_test(1, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().expect("a.rs opened"));
    assert_eq!(editor.read_with(cx, |e, _| e.path().map(|p| p.to_path_buf())), Some(root.join("a.rs")));
    assert_eq!(selection(&editor, cx), 3..8, "the match is selected");
}

#[gpui::test]
fn replace_in_files_and_file_filters(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("a.txt"),
        "foo bar foo
",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("open.txt"),
        "foo
",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("skip")).unwrap();
    std::fs::write(
        dir.path().join("skip/c.txt"),
        "foo
",
    )
    .unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(root.join("open.txt"), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());

    // Ctrl+Shift+H opens the search panel with the replace field.
    cx.simulate_keystrokes("ctrl-shift-h");
    let search = ws.read_with(cx, |ws, _| ws.search_for_test());
    cx.update(|window, cx| search.update(cx, |s, cx| s.focus_query(Some("foo".into()), window, cx)));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(search.read_with(cx, |s, _| s.debug_state()).0, 3, "three files");

    // Filters: exclude a folder, then include by name.
    cx.update(|_, cx| search.update(cx, |s, cx| s.set_filters_for_test("", "skip/", cx)));
    cx.run_until_parked();
    assert_eq!(search.read_with(cx, |s, _| s.debug_state()).0, 2);
    cx.update(|_, cx| search.update(cx, |s, cx| s.set_filters_for_test("a.*", "", cx)));
    cx.run_until_parked();
    assert_eq!(search.read_with(cx, |s, _| s.result_paths_for_test()), vec![root.join("a.txt")]);
    cx.update(|_, cx| search.update(cx, |s, cx| s.set_filters_for_test("", "skip/", cx)));
    cx.run_until_parked();

    // Replace All (Ctrl+Alt+Enter) asks first; the open file changes in its
    // editor (unsaved), the other on disk; the excluded file is untouched.
    cx.update(|window, cx| search.update(cx, |s, cx| s.show_replace(window, cx)));
    cx.simulate_input("baz");
    cx.simulate_keystrokes("ctrl-alt-enter");
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Replace All");
    wait_until(cx, |_| {
        std::fs::read_to_string(root.join("a.txt")).unwrap()
            == "baz bar baz
"
    });
    assert_eq!(
        text(&editor, cx),
        "baz
"
    );
    assert!(editor.read_with(cx, |e, _| e.state.is_dirty()), "open files stay unsaved");
    assert_eq!(
        std::fs::read_to_string(root.join("open.txt")).unwrap(),
        "foo
"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("skip/c.txt")).unwrap(),
        "foo
"
    );
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n.contains("Replaced 3")), "{notices:?}");
}

#[gpui::test]
fn terminal_opens_routes_keys_to_the_shell_and_hides(cx: &mut TestAppContext) {
    init(cx);
    // A shell that stays alive whatever keys it gets (the default shell may
    // exit on some CI runners, which closes the panel and makes this test flaky).
    cx.update(|cx| {
        let mut settings = ember_settings::Settings::default();
        settings.terminal.shell = if cfg!(windows) { "cmd.exe".into() } else { "/bin/sh".into() };
        cx.set_global(SettingsState(settings));
    });
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).expect("terminal panel shown");
    let view = panel.read_with(cx, |p, _| p.active_view()).expect("a shell started");
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)), "the new terminal has focus");

    // Workbench shortcuts that matter still work from the terminal. Checked
    // before sending any input: the real shell may exit after Ctrl+C on some
    // CI runners, which closes the panel by itself.
    cx.simulate_keystrokes("ctrl-`");
    assert!(ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_none(), "Ctrl+` hides the panel");
    cx.simulate_keystrokes("ctrl-`");
    let shown = ws.read_with(cx, |ws, _| ws.terminal_for_test()).expect("Ctrl+` shows it again");
    assert_eq!(shown.read_with(cx, |p, _| p.active_view()), Some(view.clone()), "same terminal, not a new one");
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)), "and it has focus again");

    // Shell keys reach the shell instead of triggering editor shortcuts.
    cx.simulate_keystrokes("ctrl-w ctrl-b ctrl-k ctrl-c up enter");
    cx.simulate_input("ls");
    let sent: Vec<u8> = view.read_with(cx, |v, _| v.sent.concat());
    // Had the workbench handled Ctrl+W/B/K, they wouldn't have reached the shell.
    assert_eq!(sent, b"\x17\x02\x0b\x03\x1b[A\rls");
    cx.update(|_, cx| panel.update(cx, |p, cx| p.kill_active(cx)));
}

#[gpui::test]
fn side_by_side_diff_aligns_both_sides_and_scrolls_them_together(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollWheelEvent, point, px};
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path())
        .map(|p| {
            let s = p.to_string_lossy().to_string();
            std::path::PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
        })
        .unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Ember Test"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    let file = root.join("a.txt");
    // 200 lines; line 3 is replaced by two lines and line 150 is removed.
    let base: Vec<String> = (1..=200).map(|i| format!("line {i}")).collect();
    std::fs::write(&file, base.join("\n") + "\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "Lines"]);
    let mut current = base.clone();
    current.remove(149);
    current.splice(2..3, ["new 3a".to_string(), "new 3b".to_string()]);
    std::fs::write(&file, current.join("\n") + "\n").unwrap();

    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_diff_side_by_side(file.clone(), window, cx)));
    cx.run_until_parked();

    // HEAD on the left, the working tree in a new column on the right.
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!((groups.len(), focused), (2, 1));
    let left = ws.read_with(cx, |ws, _| ws.group_editor_for_test(0)).unwrap();
    let right = ws.read_with(cx, |ws, _| ws.group_editor_for_test(1)).unwrap();
    assert_eq!(left.read_with(cx, |e, _| e.title()), "a.txt (HEAD)");
    assert_eq!(right.read_with(cx, |e, _| e.title()), "a.txt (working tree)");
    use ember_git::RowKind::*;
    let kinds =
        |e: &Entity<Editor>, cx: &mut VisualTestContext| e.read_with(cx, |e, _| e.diff_kinds_for_test()).unwrap();
    let (lk, rk) = (kinds(&left, cx), kinds(&right, cx));
    assert_eq!(lk.len(), rk.len(), "both sides have the same rows");
    assert_eq!(&lk[..5], &[Same, Same, Removed, Filler, Same]);
    assert_eq!(&rk[..5], &[Same, Same, Added, Added, Same]);
    let removed = lk.iter().rposition(|k| *k == Removed).unwrap();
    assert_eq!(rk[removed], Filler, "a removed line faces a filler row");
    assert!(text(&left, cx).starts_with("line 1\nline 2\nline 3\n\nline 4"));
    assert!(text(&right, cx).starts_with("line 1\nline 2\nnew 3a\nnew 3b\nline 4"));

    // Scrolling one side scrolls the other.
    let scroll = |e: &Entity<Editor>, cx: &mut VisualTestContext| e.read_with(cx, |e, _| e.scrollbar_for_test().0);
    let over = cx.debug_bounds("editor-group-0").unwrap().center();
    cx.simulate_event(ScrollWheelEvent {
        position: over,
        delta: ScrollDelta::Pixels(point(px(0.), px(-600.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let y = scroll(&left, cx);
    assert!(y > 100., "{y}");
    assert_eq!(scroll(&right, cx), y, "the right side followed");
    let over = cx.debug_bounds("editor-group-1").unwrap().center();
    cx.simulate_event(ScrollWheelEvent {
        position: over,
        delta: ScrollDelta::Pixels(point(px(0.), px(300.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let y2 = scroll(&right, cx);
    assert!(y2 < y, "{y2} {y}");
    assert_eq!(scroll(&left, cx), y2, "and the left side follows back");

    // Opening it again replaces both sides.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_diff_side_by_side(file.clone(), window, cx)));
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, cx| ws.editor_paths_for_test(cx)).len(), 2);
}

#[gpui::test]
fn full_screen_programs_get_mouse_clicks_drags_and_the_wheel(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollWheelEvent, point, px};
    init(cx);
    cx.update(|cx| {
        let mut settings = ember_settings::Settings::default();
        settings.terminal.shell = if cfg!(windows) { "cmd.exe".into() } else { "/bin/sh".into() };
        cx.set_global(SettingsState(settings));
    });
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).expect("terminal panel shown");
    let view = panel.read_with(cx, |p, _| p.active_view()).expect("a shell started");
    let at = |cx: &mut VisualTestContext, row, col| view.read_with(cx, |v, _| v.cell_center_for_test(row, col));
    let sent = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.recorded_input_for_test());
    view.read_with(cx, |v, _| v.record_input_for_test());

    // Without mouse mode a drag selects text and nothing is sent.
    view.read_with(cx, |v, _| v.feed_for_test(b"\x1b[1;1Hhello"));
    let (a, b) = (at(cx, 0, 0), at(cx, 0, 3));
    cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    assert!(sent(cx).is_empty());
    assert!(view.read_with(cx, |v, _| v.selection_for_test()).is_some_and(|s| s.starts_with("hel")));

    // A program turns on click + drag reports with SGR coordinates (as vim and htop do).
    view.read_with(cx, |v, _| v.feed_for_test(b"\x1b[?1002h\x1b[?1006h"));
    let (a, b) = (at(cx, 2, 4), at(cx, 3, 6));
    cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(b, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    assert_eq!(sent(cx), [b"\x1b[<0;5;3M".to_vec(), b"\x1b[<32;7;4M".to_vec(), b"\x1b[<0;7;4m".to_vec()]);
    assert_eq!(view.read_with(cx, |v, _| v.selection_for_test()), None, "a click the program gets ends the selection");

    // Right button, and the wheel (one report per line).
    cx.simulate_mouse_down(a, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(a, MouseButton::Right, Modifiers::none());
    assert_eq!(sent(cx), [b"\x1b[<2;5;3M".to_vec(), b"\x1b[<2;5;3m".to_vec()]);
    let line = view.read_with(cx, |v, _| v.cell_for_test().1);
    cx.simulate_event(ScrollWheelEvent {
        position: a,
        delta: ScrollDelta::Pixels(point(px(0.), line * 2.)),
        ..Default::default()
    });
    assert_eq!(sent(cx), [b"\x1b[<64;5;3M".to_vec(), b"\x1b[<64;5;3M".to_vec()]);

    // Shift keeps the mouse for selecting.
    let shift = Modifiers { shift: true, ..Modifiers::none() };
    cx.simulate_mouse_down(a, MouseButton::Left, shift);
    cx.simulate_mouse_up(a, MouseButton::Left, shift);
    assert!(sent(cx).is_empty());
    cx.update(|_, cx| panel.update(cx, |p, cx| p.kill_active(cx)));
}

#[gpui::test]
fn terminals_split_into_panes_and_move_between_them(cx: &mut TestAppContext) {
    use gpui::px;
    init(cx);
    cx.update(|cx| {
        let mut settings = ember_settings::Settings::default();
        settings.terminal.shell = if cfg!(windows) { "cmd.exe".into() } else { "/bin/sh".into() };
        cx.set_global(SettingsState(settings));
    });
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).expect("terminal panel shown");
    let layout = |cx: &mut VisualTestContext| panel.read_with(cx, |p, cx| p.layout_for_test(cx));
    let focused = |cx: &mut VisualTestContext| {
        let view = panel.read_with(cx, |p, _| p.active_view()).unwrap();
        cx.update(|window, cx| view.focus_handle(cx).is_focused(window))
    };
    let full = cx.debug_bounds("term-pane-0").unwrap();

    // Ctrl+Shift+5 splits: two panes in one tab, the new one focused.
    cx.simulate_keystrokes("ctrl-shift-5");
    cx.run_until_parked();
    let (tabs, active) = layout(cx);
    assert_eq!((tabs.len(), tabs[0].len(), active), (1, 2, 1));
    assert!(focused(cx));
    let (a, b) = (cx.debug_bounds("term-pane-0").unwrap(), cx.debug_bounds("term-pane-1").unwrap());
    assert!(b.left() >= a.right() - px(1.), "side by side: {a:?} {b:?}");
    assert!((a.size.width - b.size.width).abs() < px(2.) && a.size.width < full.size.width - px(100.));

    // Alt+Left / Alt+Right move between panes (wrapping).
    cx.simulate_keystrokes("alt-left");
    assert_eq!(layout(cx).1, 0);
    assert!(focused(cx));
    cx.simulate_keystrokes("alt-left");
    assert_eq!(layout(cx).1, 1, "wraps around");
    cx.simulate_keystrokes("alt-right");
    assert_eq!(layout(cx).1, 0);

    // The find bar searches the focused pane, and follows it to the other one.
    cx.simulate_keystrokes("ctrl-f");
    let bar = panel.read_with(cx, |p, _| p.find_bar_for_test()).expect("find bar shown");
    let target = |cx: &mut VisualTestContext| bar.read_with(cx, |b, _| b.terminal_for_test());
    let view = |ix: usize, cx: &mut VisualTestContext| panel.read_with(cx, |p, _| p.view_for_test(ix).entity_id());
    assert_eq!(target(cx), Some(view(0, cx)));
    cx.update(|window, cx| panel.update(cx, |p, cx| p.activate(1, window, cx)));
    assert_eq!(target(cx), Some(view(1, cx)));
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| panel.update(cx, |p, cx| p.activate(0, window, cx)));

    // A new terminal opens its own tab; the split tab keeps both panes.
    cx.update(|window, cx| panel.update(cx, |p, cx| p.new_terminal(None, window, cx)));
    cx.run_until_parked();
    let (tabs, active) = layout(cx);
    assert_eq!((tabs.iter().map(Vec::len).collect::<Vec<_>>(), active), (vec![2, 1], 2));
    // Only the active tab's pane is shown, at full width.
    assert!((cx.debug_bounds("term-pane-2").unwrap().size.width - full.size.width).abs() < px(2.));

    // Back to the first tab, then closing a pane leaves the other one there.
    cx.update(|window, cx| panel.update(cx, |p, cx| p.activate(1, window, cx)));
    cx.update(|_, cx| panel.update(cx, |p, cx| p.kill_active(cx)));
    cx.run_until_parked();
    let (tabs, active) = layout(cx);
    assert_eq!((tabs.iter().map(Vec::len).collect::<Vec<_>>(), active), (vec![1, 1], 0));
    assert!((cx.debug_bounds("term-pane-0").unwrap().size.width - full.size.width).abs() < px(2.));
    for _ in 0..2 {
        cx.update(|_, cx| panel.update(cx, |p, cx| p.kill_active(cx)));
    }
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").current_dir(dir).args(args).output().expect("git is installed");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[gpui::test]
fn git_diff_view_inline_blame_and_stash(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path())
        .map(|p| {
            let s = p.to_string_lossy().to_string();
            std::path::PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
        })
        .unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Ember Test"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    let file = root.join("a.txt");
    std::fs::write(
        &file, "one
two
",
    )
    .unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "First lines"]);
    std::fs::write(
        &file,
        "one
TWO
three
",
    )
    .unwrap();

    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();

    // The diff view: removed and added lines interleaved, read-only.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_diff(file.clone(), window, cx)));
    cx.run_until_parked();
    let diff = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    use ember_git::RowKind::*;
    assert_eq!(diff.read_with(cx, |e, _| e.diff_kinds_for_test()), Some(vec![Same, Removed, Added, Added]));
    assert_eq!(
        text(&diff, cx),
        "one
two
TWO
three"
    );
    assert_eq!(diff.read_with(cx, |e, _| e.title()), "a.txt (changes)");
    cx.simulate_input("typing does nothing");
    cx.simulate_keystrokes("backspace ctrl-z");
    assert_eq!(
        text(&diff, cx),
        "one
two
TWO
three"
    );
    // Opening it again replaces the tab instead of adding another.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_diff(file.clone(), window, cx)));
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, cx| ws.editor_paths_for_test(cx)).len(), 1);

    // Inline blame: a committed line shows its author, a changed one says so.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.simulate_keystrokes("ctrl-home");
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.annotation_for_test()).is_some());
    let blame = editor.read_with(cx, |e, _| e.annotation_for_test().unwrap());
    assert!(blame.starts_with("Ember Test, ") && blame.ends_with(" • First lines"), "{blame}");
    cx.simulate_keystrokes("down");
    assert_eq!(editor.read_with(cx, |e, _| e.annotation_for_test()), None, "moving clears it");
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.annotation_for_test()).is_some());
    assert_eq!(editor.read_with(cx, |e, _| e.annotation_for_test()).unwrap(), "You • Uncommitted changes");

    // Stash and pop.
    cx.dispatch_action(actions::GitStash);
    wait_until(cx, |_| {
        std::fs::read_to_string(&file).unwrap()
            == "one
two
"
    });
    cx.run_until_parked();
    cx.dispatch_action(actions::GitStashPop);
    wait_until(cx, |_| {
        std::fs::read_to_string(&file).unwrap()
            == "one
TWO
three
"
    });
}

#[gpui::test]
fn git_status_markers_and_commit(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path())
        .map(|p| {
            let s = p.to_string_lossy().to_string();
            std::path::PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
        })
        .unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Ember Test"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    std::fs::write(root.join("b.txt"), "new file\n").unwrap();

    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();

    let model = ws.read_with(cx, |ws, _| ws.git_for_test());
    let (branch, untracked) = model.read_with(cx, |g, _| (g.branch_label(), g.change_for(&root.join("b.txt"), false)));
    assert_eq!(branch.as_deref(), Some("main"));
    assert_eq!(untracked, Some(ember_git::Change::Untracked), "explorer badge source");

    // Gutter markers follow typing, against the committed text.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(root.join("a.txt"), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    assert!(editor.update(cx, |e, _| e.hunks_for_test()).is_empty());
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("three");
    let hunks = editor.update(cx, |e, _| e.hunks_for_test());
    assert_eq!(hunks, vec![ember_git::Hunk { kind: ember_git::HunkKind::Added, lines: 2..3 }]);

    // Commit from the Source Control panel (nothing staged = commit all).
    // The message box takes several lines: Enter starts a new line (it doesn't
    // commit), Up/End/Ctrl+Home move around, Ctrl+Enter commits.
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.simulate_input("Add b.txt");
    cx.simulate_keystrokes("enter enter");
    cx.simulate_input("Body line one");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("two");
    cx.run_until_parked();
    assert_eq!(git(&root, &["log", "-1", "--format=%s"]).trim(), "init", "Enter didn't commit");
    cx.simulate_keystrokes("up end");
    cx.simulate_input(" extra");
    cx.simulate_keystrokes("ctrl-home");
    cx.simulate_input("[ui] ");
    cx.simulate_keystrokes("down down home");
    cx.simulate_input("> ");
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    assert_eq!(git(&root, &["log", "-1", "--format=%s"]).trim(), "[ui] Add b.txt");
    assert_eq!(
        git(&root, &["log", "-1", "--format=%B"]).trim_end(),
        "[ui] Add b.txt

> Body line one extra
two"
    );
    assert!(git(&root, &["status", "--porcelain"]).is_empty(), "b.txt committed; a.txt edits are unsaved");
    let entries = model.read_with(cx, |g, _| g.status.as_ref().map(|s| s.entries.len()));
    assert_eq!(entries, Some(0));
}

/// Pumps the executor until `done` holds (real threads deliver LSP replies).
fn wait_until(cx: &mut VisualTestContext, done: impl FnMut(&mut VisualTestContext) -> bool) {
    wait_until_for(cx, 10, done)
}

/// [`wait_until`] with a longer limit, for real processes such as shells.
fn wait_until_for(cx: &mut VisualTestContext, seconds: u64, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "timed out");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// An in-process language server speaking real JSON-RPC over OS pipes.
fn fake_language_server() -> crate::lsp::Launcher {
    fake_language_server_with(Default::default())
}

/// The fake server; `log` collects the edits it is sent (`didChange`) and the
/// client's answers to its own requests.
fn fake_language_server_with(
    log: std::sync::Arc<std::sync::Mutex<Vec<ember_lsp::serde_json::Value>>>,
) -> crate::lsp::Launcher {
    use ember_lsp::serde_json::{Value, json};
    std::sync::Arc::new(move |_config, _root, on_event| {
        let (client_read, server_write) = std::io::pipe()?;
        let (server_read, client_write) = std::io::pipe()?;
        let log = log.clone();
        std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(server_read);
            let mut out = server_write;
            let mut doc_uri = Value::Null;
            let mut token_requests = 0;
            let mut hint_requests = 0;
            while let Ok(Some(msg)) = ember_lsp::read_message(&mut reader) {
                let id = msg.get("id").cloned();
                let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
                let uri = msg["params"]["textDocument"]["uri"].clone();
                let send = |out: &mut std::io::PipeWriter, v: Value| ember_lsp::write_message(out, &v).unwrap();
                let range = |l1, c1, l2, c2| json!({"start": {"line": l1, "character": c1}, "end": {"line": l2, "character": c2}});
                if msg.get("method").is_none() {
                    // The client answering us (not the hint refresh, which every test triggers).
                    if msg["id"] != 98 {
                        log.lock().unwrap().push(msg.clone());
                    }
                    continue;
                }
                match msg["method"].as_str().unwrap_or("") {
                    "initialize" => send(
                        &mut out,
                        reply(json!({"capabilities": {
                            "positionEncoding": "utf-16",
                            "textDocumentSync": 2,
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "referencesProvider": true,
                            "renameProvider": true,
                            "codeActionProvider": true,
                            "signatureHelpProvider": {"triggerCharacters": ["("], "retriggerCharacters": [","]},
                            "executeCommandProvider": {"commands": ["fake.applyEdit"]},
                            "documentFormattingProvider": true,
                            "documentSymbolProvider": true,
                            "semanticTokensProvider": {
                                "legend": {"tokenTypes": ["function", "keyword", "punctuation", "variable"],
                                           "tokenModifiers": ["declaration", "readonly"]},
                                "full": true
                            },
                            "inlayHintProvider": true,
                            "workspaceSymbolProvider": true,
                            "completionProvider": {"triggerCharacters": ["."]}
                        }})),
                    ),
                    "textDocument/didChange" => log.lock().unwrap().push(msg["params"]["contentChanges"].clone()),
                    "textDocument/references" => send(
                        &mut out,
                        reply(json!([
                            {"uri": uri, "range": range(1, 3, 1, 9)},
                            {"uri": uri, "range": range(0, 3, 0, 7)}
                        ])),
                    ),
                    "textDocument/rename" => {
                        let name = msg["params"]["newName"].clone();
                        send(
                            &mut out,
                            reply(
                                json!({"changes": {uri.as_str().unwrap(): [{"range": range(0, 3, 0, 7), "newText": name}]}}),
                            ),
                        )
                    }
                    "textDocument/codeAction" => send(
                        &mut out,
                        reply(json!([
                            {"title": "Add a semicolon", "edit": {"changes": {uri.as_str().unwrap(): [{"range": range(1, 14, 1, 14), "newText": ";"}]}}},
                            {"title": "Run a server command", "command": {"title": "Run", "command": "fake.applyEdit"}}
                        ])),
                    ),
                    // The command makes the server ask the client to edit.
                    "workspace/executeCommand" => {
                        send(
                            &mut out,
                            json!({"jsonrpc": "2.0", "id": 99, "method": "workspace/applyEdit",
                                "params": {"edit": {"changes": {doc_uri.as_str().unwrap_or(""): [{"range": range(0, 0, 0, 0), "newText": "// cmd\n"}]}}}}),
                        );
                        send(&mut out, reply(Value::Null));
                    }
                    "textDocument/signatureHelp" => send(
                        &mut out,
                        reply(json!({"signatures": [{"label": "fn helper(a: i32, b: i32)",
                            "parameters": [{"label": "a: i32"}, {"label": "b: i32"}]}],
                            "activeSignature": 0, "activeParameter": 0})),
                    ),
                    "textDocument/didOpen" => send(&mut out, {
                        doc_uri = uri.clone();
                        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                        "params": {"uri": uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}},
                        "severity": 1, "message": "unused function"}]}})
                    }),
                    "textDocument/hover" => send(
                        &mut out,
                        reply(json!({"contents": {"kind": "markdown", "value": "```rust\nfn main()\n```"}})),
                    ),
                    "textDocument/definition" => send(
                        &mut out,
                        reply(json!({"uri": uri,
                        "range": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 9}}})),
                    ),
                    "textDocument/completion" => send(
                        &mut out,
                        reply(json!([
                            {"label": "println!", "insertText": "println!(\"$1\")", "insertTextFormat": 2},
                            {"label": "print", "detail": "fn print()"}
                        ])),
                    ),
                    "textDocument/documentSymbol" => send(&mut out, {
                        log.lock().unwrap().push(json!({"documentSymbol": msg["params"]["textDocument"]["uri"]}));
                        reply(json!([
                            {"name": "main", "kind": 12, "range": range(0, 0, 0, 12), "selectionRange": range(0, 3, 0, 7),
                             "children": [{"name": "inner", "kind": 13, "range": range(0, 10, 0, 11), "selectionRange": range(0, 10, 0, 11)}]},
                            {"name": "helper", "kind": 12, "range": range(1, 0, 1, 14), "selectionRange": range(1, 3, 1, 9)}
                        ]))
                    }),
                    // The first answer says the project is still loading.
                    "textDocument/semanticTokens/full" => {
                        token_requests += 1;
                        log.lock().unwrap().push(json!({"semanticTokens": token_requests}));
                        if token_requests == 1 {
                            send(
                                &mut out,
                                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32801, "message": "content modified"}}),
                            );
                        } else {
                            // fn(keyword) main(function) ((punctuation) helper(function) x(readonly variable)
                            send(
                                &mut out,
                                reply(
                                    json!({"data": [0, 0, 2, 1, 0,  0, 3, 4, 0, 1,  0, 4, 1, 2, 0,  1, 3, 6, 0, 0,  0, 7, 1, 3, 2]}),
                                ),
                            );
                        }
                    }
                    // A return-type hint after `helper()` on line 1. Like rust-analyzer, the first
                    // answer is empty (still indexing), then the server asks the client to ask again,
                    // and the next answer is "content modified" (the project is still loading).
                    "textDocument/inlayHint" => {
                        hint_requests += 1;
                        if hint_requests == 1 {
                            send(&mut out, reply(json!([])));
                            send(
                                &mut out,
                                json!({"jsonrpc": "2.0", "id": 98, "method": "workspace/inlayHint/refresh"}),
                            );
                        } else if hint_requests == 2 {
                            send(
                                &mut out,
                                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32801, "message": "content modified"}}),
                            );
                        } else {
                            send(
                                &mut out,
                                reply(json!([{"position": {"line": 1, "character": 11},
                                              "label": [{"value": "-> "}, {"value": "()"}], "paddingLeft": true}])),
                            )
                        }
                    }
                    // Symbols whose names contain the query; the client logs which queries it sent.
                    "workspace/symbol" => {
                        let query = msg["params"]["query"].as_str().unwrap_or("").to_lowercase();
                        log.lock().unwrap().push(json!({"workspaceSymbolQuery": query}));
                        let all = [
                            json!({"name": "main", "kind": 12, "location": {"uri": doc_uri, "range": range(0, 3, 0, 7)}}),
                            json!({"name": "helper", "kind": 12, "containerName": "tools",
                                   "location": {"uri": doc_uri, "range": range(1, 3, 1, 9)}}),
                        ];
                        let found: Vec<Value> =
                            all.into_iter().filter(|s| s["name"].as_str().unwrap().contains(&query)).collect();
                        send(&mut out, reply(Value::Array(found)))
                    }
                    "textDocument/formatting" => send(
                        &mut out,
                        reply(
                            json!([{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "// formatted\n"}]),
                        ),
                    ),
                    "shutdown" => send(&mut out, reply(Value::Null)),
                    _ => {}
                }
            }
        });
        Ok(ember_lsp::Client::connect(client_read, client_write, Default::default(), on_event))
    })
}

/// A minimal server that names itself: it reports "<name> says hi" on open,
/// offers "<name> fix", and logs what the client answers to its
/// `workspace/configuration` request.
fn named_language_servers(
    log: std::sync::Arc<std::sync::Mutex<Vec<(String, ember_lsp::serde_json::Value)>>>,
) -> crate::lsp::Launcher {
    use ember_lsp::serde_json::{Value, json};
    std::sync::Arc::new(move |config, _root, on_event| {
        let (client_read, server_write) = std::io::pipe()?;
        let (server_read, client_write) = std::io::pipe()?;
        let (log, name) = (log.clone(), config.name.clone());
        std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(server_read);
            let mut out = server_write;
            while let Ok(Some(msg)) = ember_lsp::read_message(&mut reader) {
                let id = msg.get("id").cloned();
                let send = |out: &mut std::io::PipeWriter, v: Value| ember_lsp::write_message(out, &v).unwrap();
                let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
                if msg.get("method").is_none() {
                    log.lock().unwrap().push((name.clone(), msg["result"].clone()));
                    continue;
                }
                match msg["method"].as_str().unwrap_or("") {
                    "initialize" => {
                        let options = msg["params"]["initializationOptions"].clone();
                        log.lock().unwrap().push((format!("init:{name}"), options));
                        send(
                            &mut out,
                            reply(json!({"capabilities": {"textDocumentSync": 1, "codeActionProvider": true}})),
                        )
                    }
                    "initialized" => send(
                        &mut out,
                        json!({"jsonrpc": "2.0", "id": 900, "method": "workspace/configuration",
                               "params": {"items": [{"scopeUri": "file:///x"}]}}),
                    ),
                    "textDocument/didOpen" => send(
                        &mut out,
                        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                            "uri": msg["params"]["textDocument"]["uri"],
                            "diagnostics": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}},
                                             "severity": 2, "message": format!("{name} says hi")}]
                        }}),
                    ),
                    "textDocument/codeAction" => send(&mut out, reply(json!([{"title": format!("{name} fix")}]))),
                    "shutdown" => send(&mut out, reply(Value::Null)),
                    _ => {}
                }
            }
        });
        Ok(ember_lsp::Client::connect(client_read, client_write, Default::default(), on_event))
    })
}

/// Writes a data-only plugin (no code) into `plugins`.
fn data_plugin(plugins: &std::path::Path, id: &str, extra: &str) {
    let dir = plugins.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        "manifest_version = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\ndescription = \"d\"\npublisher = \"acme\"\nlicense = \"MIT\"\n{extra}\n[engines]\nember = \">=0.1\"\nplugin_api = \"0.2\"\n"
    );
    // [engines] must come after top-level keys, and arrays of tables after it.
    let (top, tables) = manifest
        .split_once("\n[[")
        .map_or((manifest.clone(), String::new()), |(a, b)| (a.to_string(), format!("\n[[{b}")));
    let (tables, engines) = tables
        .split_once("\n[engines]")
        .map_or((tables.clone(), String::new()), |(a, b)| (a.to_string(), format!("\n[engines]{b}")));
    std::fs::write(dir.join("plugin.toml"), format!("{top}{engines}{tables}")).unwrap();
}

#[gpui::test]
fn a_plugin_language_server_runs_next_to_the_main_one(cx: &mut TestAppContext) {
    init(cx);
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(named_language_servers(log.clone())));
    let plugins = tempfile::tempdir().unwrap();
    data_plugin(
        plugins.path(),
        "acme.lint",
        "permissions = [\"process:fake-lint\"]\n[[language_servers]]\nname = \"Fake Lint\"\ncommand = \"fake-lint\"\nlanguages = [\"rust\"]\nadditional = true\n[language_servers.configuration]\nfolder = \"${rootName}\"\n",
    );
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    std::fs::create_dir(&root).unwrap();
    let file = root.join("main.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let lsp = ws.read_with(cx, |ws, _| ws.lsp_for_test());
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().any(|(_, on)| *on)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());

    // Both servers' problems show, each saying where it came from.
    let messages = |cx: &mut VisualTestContext| {
        let mut m: Vec<String> =
            editor.read_with(cx, |e, _| e.diagnostics_for_test().iter().map(|d| d.message.clone()).collect());
        m.sort();
        m
    };
    wait_until(cx, |cx| messages(cx).len() == 2);
    assert_eq!(messages(cx), ["Fake Lint says hi", "rust-analyzer says hi"]);

    // The plugin's configuration answers its server, with the folder filled in.
    wait_until(cx, |cx| {
        let _ = cx;
        log.lock().unwrap().iter().any(|(n, _)| n == "Fake Lint")
    });
    let answer = log.lock().unwrap().iter().find(|(n, _)| n == "Fake Lint").unwrap().1.clone();
    assert_eq!(answer, ember_lsp::serde_json::json!([{"folder": "proj"}]));
    let main = log.lock().unwrap().iter().find(|(n, _)| n == "rust-analyzer").map(|(_, v)| v.clone());
    assert_eq!(main, Some(ember_lsp::serde_json::json!([null])), "built-in servers get their defaults");

    // Code actions come from both servers.
    cx.update(|_, cx| lsp.update(cx, |l, cx| l.request_code_actions_for_test(editor.clone(), cx)));
    wait_until(cx, |cx| lsp.read_with(cx, |l, _| l.code_action_titles_for_test().len()) == 2);
    let mut titles = lsp.read_with(cx, |l, _| l.code_action_titles_for_test());
    titles.sort();
    assert_eq!(titles, ["Fake Lint fix", "rust-analyzer fix"]);

    // Uninstalling the plugin drops its server and its problems.
    cx.update(|_, cx| store.update(cx, |s, cx| s.uninstall("acme.lint", cx)));
    wait_until(cx, |cx| messages(cx) == ["rust-analyzer says hi"]);
}

#[test]
fn icon_themes_match_names_then_longest_extension() {
    use crate::ui_kit::IconTheme;
    let mut spec = ember_plugin_host::IconThemeSpec { name: "T".into(), ..Default::default() };
    spec.file = Some("file.svg".into());
    spec.folder = Some("folder.svg".into());
    spec.folder_open = Some("folder-open.svg".into());
    spec.extensions = [("ts", "ts.svg"), ("d.ts", "dts.svg")].map(|(k, v)| (k.into(), v.into())).into();
    spec.file_names = [("Package.json", "pkg.svg")].map(|(k, v)| (k.into(), v.into())).into();
    spec.folder_names = [("src", "src.svg")].map(|(k, v)| (k.into(), v.into())).into();
    let t = IconTheme::new("/t".into(), spec);
    let name = |p: Option<std::path::PathBuf>| p.unwrap().file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(name(t.file("main.ts")), "ts.svg");
    assert_eq!(name(t.file("types.d.ts")), "dts.svg", "the longest extension wins");
    assert_eq!(name(t.file("PACKAGE.JSON")), "pkg.svg", "names match case-insensitively");
    assert_eq!(name(t.file("notes.xyz")), "file.svg");
    assert_eq!(name(t.folder("SRC", false)), "src.svg");
    assert_eq!(name(t.folder("src", true)), "src.svg", "open falls back to the closed icon");
    assert_eq!(name(t.folder("other", true)), "folder-open.svg");
}

#[gpui::test]
fn an_icon_theme_plugin_is_picked_in_settings(cx: &mut TestAppContext) {
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    data_plugin(
        plugins.path(),
        "acme.icons",
        "[icon_theme]
name = \"Acme Icons\"
file = \"icons/file.svg\"
[icon_theme.extensions]
rs = \"icons/rust.svg\"
",
    );
    let icons = plugins.path().join("acme.icons/icons");
    std::fs::create_dir_all(&icons).unwrap();
    for f in ["file.svg", "rust.svg"] {
        std::fs::write(icons.join(f), "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"/>").unwrap();
    }
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| !store.read_with(cx, |s, _| s.icon_themes()).is_empty());
    assert_eq!(store.read_with(cx, |s, _| s.icon_themes()), [("acme.icons".to_string(), "Acme Icons".to_string())]);
    assert_eq!(crate::ui_kit::themed_file_icon_for_test("main.rs"), None, "built-in icons until it's picked");

    // Picking it in the Settings page applies it at once.
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-,");
    let page = ws.read_with(cx, |ws, _| ws.settings_page_for_test()).unwrap();
    cx.update(|_, cx| page.update(cx, |p, cx| p.set_choice_for_test("workbench", "icon_theme", "acme.icons", cx)));
    cx.run_until_parked();
    assert_eq!(crate::ui_kit::themed_file_icon_for_test("main.rs"), Some(icons.join("rust.svg")));
    assert_eq!(crate::ui_kit::themed_file_icon_for_test("x.txt"), Some(icons.join("file.svg")));

    // Uninstalling the plugin goes back to the built-in icons.
    cx.update(|_, cx| store.update(cx, |s, cx| s.uninstall("acme.icons", cx)));
    cx.run_until_parked();
    assert_eq!(crate::ui_kit::themed_file_icon_for_test("main.rs"), None);
}

#[gpui::test]
fn plugins_answer_hover_and_go_to_definition(cx: &mut TestAppContext) {
    // The host's language fixture: definitions are `def <word>` lines in .txt files.
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = manifest_dir.join("../ember-plugin-host/tests/fixtures/language");
    let target = manifest_dir.join("../../target/plugin-fixtures");
    let status = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "-q", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(fixture.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success(), "needs `rustup target add wasm32-unknown-unknown`");
    let plugins = tempfile::tempdir().unwrap();
    data_plugin(
        plugins.path(),
        "acme.words",
        "entry = \"plugin.wasm\"
permissions = [\"workspace.read\"]
",
    );
    std::fs::copy(
        target.join("wasm32-unknown-unknown/release/language_plugin.wasm"),
        plugins.path().join("acme.words/plugin.wasm"),
    )
    .unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir(root.join("lib")).unwrap();
    std::fs::write(
        root.join("lib/words.txt"),
        "intro
  def apple here
",
    )
    .unwrap();
    let file = root.join("a.txt");
    std::fs::write(
        &file,
        "eat an apple
",
    )
    .unwrap();

    init(cx);
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().any(|(_, on)| *on)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());

    // Hover over "apple" (plain text has no language server: only the plugin answers).
    cx.update(|_, cx| editor.update(cx, |_, cx| cx.emit(crate::editor::EditorEvent::Hover(9))));
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.hover_text_for_test()).as_deref() == Some("the word apple"));

    // F12 opens where the plugin says "apple" is defined, with the word selected.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-home right right right right right right right right right f12");
    wait_until(cx, |cx| {
        ws.read_with(cx, |ws, cx| ws.active_editor_for_test().and_then(|e| e.read(cx).path().map(|p| p.to_path_buf())))
            == Some(root.join("lib/words.txt"))
    });
    let target_editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    wait_until(cx, |cx| selection(&target_editor, cx) == (12..17));
}

/// The real CSS Peek and Python plugins (built with `ember-plugin build` in
/// EMBER_TEST_PLUGINS_REPO/plugins/<name>) against EMBER_TEST_CSS_DEMO (index.html +
/// styles/site.css) and EMBER_TEST_PY_DEMO (hello.py and a real .venv).
#[gpui::test]
#[ignore]
fn real_css_peek_and_python_plugins(cx: &mut TestAppContext) {
    let env = |k: &str| std::path::PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("set {k}")));
    let (repo, css_demo, py_demo) =
        (env("EMBER_TEST_PLUGINS_REPO"), env("EMBER_TEST_CSS_DEMO"), env("EMBER_TEST_PY_DEMO"));
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    for name in ["css-peek", "python"] {
        let dir = plugins.path().join(format!("ember.{name}"));
        std::fs::create_dir(&dir).unwrap();
        for f in ["plugin.toml", "plugin.wasm"] {
            std::fs::copy(repo.join("plugins").join(name).join(f), dir.join(f)).unwrap();
        }
    }
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    for _ in 0..2 {
        wait_until(cx, |cx| cx.has_pending_prompt());
        cx.simulate_prompt_answer("Allow");
    }
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().filter(|(_, on)| *on).count()) == 2);

    // CSS Peek: hover a class, then jump to its rule.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(css_demo.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(css_demo.join("index.html"), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|_, cx| editor.update(cx, |_, cx| cx.emit(crate::editor::EditorEvent::Hover(14))));
    wait_until(cx, |cx| {
        editor.read_with(cx, |e, _| e.hover_text_for_test()).is_some_and(|t| t.contains("styles/site.css:2"))
    });
    eprintln!(
        "hover:
{}",
        editor.read_with(cx, |e, _| e.hover_text_for_test().unwrap())
    );
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-home");
    for _ in 0..14 {
        cx.simulate_keystrokes("right");
    }
    cx.simulate_keystrokes("f12");
    wait_until(cx, |cx| {
        ws.read_with(cx, |ws, cx| ws.active_editor_for_test().and_then(|e| e.read(cx).path().map(|p| p.to_path_buf())))
            == Some(css_demo.join("styles").join("site.css"))
    });
    let css = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    wait_until(cx, |cx| selection(&css, cx) == (13..18));

    // Python: the status bar names the .venv, and Run Python File runs it there.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(py_demo.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(py_demo.join("hello.py"), window, cx)));
    cx.run_until_parked();
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.statuses()).contains(&"Python: .venv".to_string()));
    cx.update(|_, cx| store.update(cx, |s, cx| s.run_command("ember.python".into(), "run-file".into(), cx)));
    wait_until_for(cx, 30, |cx| ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_some());
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).unwrap();
    wait_until_for(cx, 30, |cx| {
        panel
            .read_with(cx, |p, _| p.active_view())
            .is_some_and(|v| v.read_with(cx, |v, _| v.screen_for_test()).contains("hello from .venv"))
    });
    let view = panel.read_with(cx, |p, _| p.active_view()).unwrap();
    eprintln!(
        "terminal:
{}",
        view.read_with(cx, |v, _| v.screen_for_test()).trim()
    );
}

#[gpui::test]
fn a_plugin_formatter_formats_on_save(cx: &mut TestAppContext) {
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    data_plugin(
        plugins.path(),
        "acme.fmt",
        "permissions = [\"process:fake-fmt\"]\n[[formatters]]\nname = \"Fake Fmt\"\ncommand = \"fake-fmt\"\nargs = [\"${file}\"]\nlanguages = [\"rust\"]\n",
    );
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    // The formatter: a project-local program (as npm installs them) that upper-cases its input.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let bin = root.join("node_modules").join(".bin");
    std::fs::create_dir_all(&bin).unwrap();
    if cfg!(windows) {
        std::fs::write(
            bin.join("fake-fmt.cmd"),
            "@powershell -NoProfile -Command \"[Console]::Out.Write([Console]::In.ReadToEnd().ToUpper())\"\r\n",
        )
        .unwrap();
    } else {
        let script = bin.join("fake-fmt");
        std::fs::write(&script, "#!/bin/sh\ntr a-z A-Z\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let file = root.join("main.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let lsp = ws.read_with(cx, |ws, _| ws.lsp_for_test());
    wait_until(cx, |cx| lsp.read_with(cx, |l, _| l.formatter_for("rust").is_some()));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    // After opening the folder, which reloads settings.
    cx.update(|_, cx| {
        let mut s = crate::theme::ActiveTheme::settings(&*cx).clone();
        s.editor.format_on_save = true;
        cx.set_global(SettingsState(s));
    });
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("// done\n");
    cx.simulate_keystrokes("ctrl-s");
    wait_until_for(cx, 30, |_| std::fs::read_to_string(&file).unwrap() == "FN MAIN() {}\n// DONE\n");
    assert_eq!(text(&editor, cx), "FN MAIN() {}\n// DONE\n");
    assert!(!editor.read_with(cx, |e, _| e.state.is_dirty()), "saved after formatting");
}

/// The real ESLint and Prettier plugins against a project with both installed:
/// EMBER_TEST_JS_DEMO (a folder with eslint, prettier and vscode-langservers-extracted
/// in node_modules, an eslint.config.js and index.js) and EMBER_TEST_PLUGINS_REPO.
#[gpui::test]
#[ignore]
fn real_eslint_and_prettier_plugins(cx: &mut TestAppContext) {
    let demo = std::path::PathBuf::from(std::env::var("EMBER_TEST_JS_DEMO").expect("set EMBER_TEST_JS_DEMO"));
    let repo = std::path::PathBuf::from(std::env::var("EMBER_TEST_PLUGINS_REPO").expect("set EMBER_TEST_PLUGINS_REPO"));
    init(cx);
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(crate::lsp::real_launcher()));
    let plugins = tempfile::tempdir().unwrap();
    for id in ["eslint", "prettier"] {
        let dir = plugins.path().join(format!("ember.{id}"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::copy(repo.join("plugins").join(id).join("plugin.toml"), dir.join("plugin.toml")).unwrap();
    }
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let file = demo.join("index.js");
    std::fs::write(
        &file,
        "var unused = 1
const  answer= {a:1,b:2}
console.log( answer )
",
    )
    .unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    for _ in 0..2 {
        wait_until(cx, |cx| cx.has_pending_prompt());
        cx.simulate_prompt_answer("Allow");
    }
    let lsp = ws.read_with(cx, |ws, _| ws.lsp_for_test());
    wait_until(cx, |cx| lsp.read_with(cx, |l, _| l.formatter_for("javascript").is_some()));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(demo.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());

    // ESLint's problems, from the project's config.
    wait_until_for(cx, 60, |cx| {
        let m: Vec<String> =
            editor.read_with(cx, |e, _| e.diagnostics_for_test().iter().map(|d| d.message.clone()).collect());
        m.iter().any(|m| m.contains("no-var")) && m.iter().any(|m| m.contains("no-unused-vars"))
    });
    eprintln!(
        "diagnostics: {:?}",
        editor.read_with(cx, |e, _| e.diagnostics_for_test().iter().map(|d| d.message.clone()).collect::<Vec<_>>())
    );
    // …and its fixes as code actions.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-home");
    cx.update(|_, cx| lsp.update(cx, |l, cx| l.request_code_actions_for_test(editor.clone(), cx)));
    wait_until_for(cx, 30, |cx| !lsp.read_with(cx, |l, _| l.code_action_titles_for_test()).is_empty());
    let titles = lsp.read_with(cx, |l, _| l.code_action_titles_for_test());
    eprintln!("code actions: {titles:?}");
    assert!(titles.iter().any(|t| t.contains("no-var")), "{titles:?}");

    // Prettier formats the document (Shift+Alt+F), once the code action list is closed.
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("shift-alt-f");
    wait_until_for(cx, 60, |cx| text(&editor, cx).contains("const answer = { a: 1, b: 2 };"));
    eprintln!(
        "formatted:
{}",
        text(&editor, cx)
    );
}

#[gpui::test]
fn problems_panel_lists_problems_by_file_and_opens_them(cx: &mut TestAppContext) {
    init(cx);
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_language_server()));
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    let main = dir.path().join("main.rs");
    let other = dir.path().join("src").join("b.rs");
    std::fs::write(
        &main,
        "fn main() {}
",
    )
    .unwrap();
    std::fs::write(
        &other,
        "fn bbbb() {}
",
    )
    .unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));

    // Ctrl+Shift+M shows the list; with no problems yet it says so.
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-shift-m");
    let panel = ws.read_with(cx, |ws, _| ws.problems_for_test()).expect("the list is shown");
    let rows = |cx: &mut VisualTestContext| panel.read_with(cx, |p, _| p.rows_for_test());
    assert!(rows(cx).is_empty());

    // The server's problems appear as files are opened, grouped by file.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(main.clone(), window, cx)));
    wait_until(cx, |cx| rows(cx).len() == 2);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(other.clone(), window, cx)));
    wait_until(cx, |cx| rows(cx).len() == 4);
    assert_eq!(rows(cx), ["main.rs", "  unused function [1:4]", "src/b.rs", "  unused function [1:4]"]);

    // A file row folds its problems; a problem opens its file there.
    cx.update(|_, cx| panel.update(cx, |p, cx| p.click_row_for_test(0, cx)));
    assert_eq!(rows(cx), ["main.rs", "src/b.rs", "  unused function [1:4]"]);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(main.clone(), window, cx)));
    cx.update(|_, cx| panel.update(cx, |p, cx| p.click_row_for_test(2, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    assert_eq!(editor.read_with(cx, |e, _| e.path().map(|p| p.to_path_buf())), Some(other.clone()));
    assert_eq!(selection(&editor, cx), 3..7);

    // Toggled again, the list is hidden.
    cx.simulate_keystrokes("ctrl-shift-m");
    assert!(ws.read_with(cx, |ws, _| ws.problems_for_test()).is_none());
}

#[gpui::test]
fn semantic_tokens_colour_names_follow_edits_and_retry(cx: &mut TestAppContext) {
    init(cx);
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_language_server_with(log.clone())));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(
        &file,
        "fn main() {}
fn helper(x: u8) {}
",
    )
    .unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    let spans = |cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| {
            e.semantic_spans_for_test().iter().map(|s| (s.range.clone(), s.name)).collect::<Vec<_>>()
        })
    };

    // The first answer is "content modified"; it is asked again and then shown.
    // Punctuation keeps the grammar's colour; a readonly variable is a constant.
    wait_until(cx, |cx| {
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        !spans(cx).is_empty()
    });
    assert_eq!(spans(cx), [(0..2, "keyword"), (3..7, "function"), (16..22, "function"), (23..24, "constant")]);

    // Typing moves the colours with the text before the server answers again.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-home");
    cx.simulate_input(
        "//
",
    );
    assert_eq!(spans(cx), [(3..5, "keyword"), (6..10, "function"), (19..25, "function"), (26..27, "constant")]);

    // Turning the setting off stops the requests.
    let asked = log.lock().unwrap().iter().filter(|v| v.get("semanticTokens").is_some()).count();
    cx.update(|_, cx| {
        gpui::BorrowAppContext::update_global::<SettingsState, _>(cx, |s, _| s.0.editor.semantic_highlighting = false)
    });
    cx.simulate_input("x");
    cx.executor().advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    let after = log.lock().unwrap().iter().filter(|v| v.get("semanticTokens").is_some()).count();
    assert_eq!(asked, after);
}

#[gpui::test]
fn language_server_features(cx: &mut TestAppContext) {
    init(cx);
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_language_server()));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(&file, "fn main() {}\nfn helper() {}\n").unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());

    // Diagnostics arrive after didOpen and land on the right chars.
    wait_until(cx, |cx| !editor.read_with(cx, |e, _| e.diagnostics_for_test().is_empty()));
    let d = editor.read_with(cx, |e, _| e.diagnostics_for_test()[0].clone());
    assert_eq!((d.range, d.severity, d.message.as_str()), (3..7, crate::editor::Severity::Error, "unused function"));

    // Hover combines the diagnostic and the server's text (code fences removed).
    cx.update(|_, cx| editor.update(cx, |_, cx| cx.emit(crate::editor::EditorEvent::Hover(4))));
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.hover_text_for_test().is_some_and(|t| t.contains("fn main()"))));
    let hover = editor.read_with(cx, |e, _| e.hover_text_for_test().unwrap());
    assert_eq!(hover, "unused function\n\nfn main()");

    // F12 jumps to the definition the server returns.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("f12");
    wait_until(cx, |cx| selection(&editor, cx) == (16..22));

    // Typing a trigger character opens completions; filtering and accepting work.
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("x.");
    wait_until(cx, |cx| !editor.read_with(cx, |e, _| e.completion_labels_for_test().is_empty()));
    cx.simulate_input("prin");
    assert_eq!(editor.read_with(cx, |e, _| e.completion_labels_for_test()), ["print", "println!"]);
    cx.simulate_keystrokes("down enter");
    assert!(text(&editor, cx).ends_with("x.println!(\"\")"), "{}", text(&editor, cx));

    // Format applies the server's edits.
    cx.simulate_keystrokes("shift-alt-f");
    wait_until(cx, |cx| text(&editor, cx).starts_with("// formatted\n"));

    // Go to Symbol lists the file's symbols, nested, and jumps to the chosen one.
    cx.simulate_keystrokes("ctrl-shift-o");
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some());
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test()).unwrap();
    assert_eq!(palette.read_with(cx, |p, _| p.labels_for_test()), ["main", "    inner", "helper"]);
    cx.simulate_input("helper");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| selection(&editor, cx).start == 16);
}

#[gpui::test]
fn workspace_symbols_are_searched_as_you_type(cx: &mut TestAppContext) {
    init(cx);
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_language_server_with(log.clone())));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(
        &file,
        "fn main() {}
fn helper() {}
",
    )
    .unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    wait_until(cx, |cx| !editor.read_with(cx, |e, _| e.diagnostics_for_test().is_empty())); // the server is up
    let queries = || -> Vec<String> {
        log.lock().unwrap().iter().filter_map(|m| m["workspaceSymbolQuery"].as_str().map(str::to_string)).collect()
    };

    // Ctrl+T lists what the server finds for an empty query, with kind,
    // container and file.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-t");
    wait_until(cx, |cx| {
        ws.read_with(cx, |ws, cx| ws.palette_for_test().is_some_and(|p| p.read(cx).item_count_for_test() == 2))
    });
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test()).unwrap();
    assert!(palette.read_with(cx, |p, _| p.mode() == crate::palette::PaletteMode::WorkspaceSymbols));
    assert_eq!(palette.read_with(cx, |p, _| p.labels_for_test()), ["main", "helper"]);
    assert_eq!(
        palette.read_with(cx, |p, _| p.details_for_test()),
        [Some("function  main.rs".to_string()), Some("function  tools · main.rs".to_string())]
    );
    assert_eq!(queries(), [""]);

    // Typing asks again once it pauses: one request for the whole word.
    for c in ["h", "e", "l", "p"] {
        cx.simulate_input(c);
    }
    cx.executor().advance_clock(std::time::Duration::from_millis(300));
    wait_until(cx, |cx| palette.read_with(cx, |p, _| p.item_count_for_test() == 1));
    assert_eq!(queries(), ["", "help"]);
    assert_eq!(palette.read_with(cx, |p, _| p.labels_for_test()), ["helper"]);

    // An answer for an older query does not replace the list.
    let stale = vec![("main".to_string(), None, file.clone(), Default::default(), ember_lsp::Encoding::Utf16)];
    assert!(!palette.update(cx, |p, _| p.set_locations("", stale)));
    assert_eq!(palette.read_with(cx, |p, _| p.labels_for_test()), ["helper"]);

    // Enter jumps to the symbol.
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| selection(&editor, cx) == (16..22));
    assert!(ws.read_with(cx, |ws, _| ws.palette_for_test()).is_none());
}

#[gpui::test]
fn plugins_ask_for_permission_then_add_commands_and_status(cx: &mut TestAppContext) {
    // Build the example plugin (cached by cargo across runs).
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let example = manifest_dir.join("../../sdk/examples/word-count");
    let target = manifest_dir.join("../../target/plugin-fixtures");
    let status = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "-q", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(example.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success(), "needs `rustup target add wasm32-unknown-unknown`");
    let plugins = tempfile::tempdir().unwrap();
    let installed = plugins.path().join("ember.word-count");
    std::fs::create_dir(&installed).unwrap();
    std::fs::copy(example.join("plugin.toml"), installed.join("plugin.toml")).unwrap();
    std::fs::copy(target.join("wasm32-unknown-unknown/release/word_count.wasm"), installed.join("plugin.wasm"))
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("notes.txt"), "a b c d e\n").unwrap();

    init(cx);
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(folder.path().to_path_buf(), window, cx)));
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| !store.read_with(cx, |s, _| s.commands().is_empty()));
    let labels: Vec<String> = store.read_with(cx, |s, _| s.commands().into_iter().map(|c| c.label).collect());
    assert_eq!(labels, ["Word Count: Count Words in Active File"]);
    let approvals = std::fs::read_to_string(plugins.path().join("approvals.toml")).unwrap();
    assert!(approvals.contains("allowed = true"), "{approvals}");

    // Opening a file updates the plugin's status-bar text.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(folder.path().join("notes.txt"), window, cx)));
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.statuses()) == ["5 words"]);

    // While a plugin call runs (a `fetch` can take seconds; here the test holds
    // the plugin list), the UI reads what it last knew instead of waiting, and
    // a new folder reaches the plugin without waiting either.
    let other = tempfile::tempdir().unwrap();
    cx.update(|_, cx| {
        store.update(cx, |s, cx| {
            let list = s.plugins_for_test();
            let busy = list.lock().unwrap();
            assert_eq!(s.statuses(), ["5 words"]);
            assert_eq!(s.commands().len(), 1);
            s.set_workspace(Some(other.path().to_path_buf()), cx);
            drop(busy);
        })
    });
    assert_eq!(store.read_with(cx, |s, _| s.plugin_workspaces_for_test()), [Some(other.path().to_path_buf())]);
}

/// Tests run side by side: one switching the language mustn't change another's
/// text (a test once read "2 z 2" instead of "2 of 2").
#[test]
fn a_language_switch_stays_in_its_own_test() {
    std::thread::spawn(|| assert_eq!(ember_i18n::set_language("pl"), "pl")).join().unwrap();
    assert_eq!(ember_i18n::language(), "en");
    assert_eq!(ember_i18n::t("cmd.toggle_terminal"), "View: Toggle Terminal");
}

#[gpui::test]
fn display_language_switches_the_ui(cx: &mut TestAppContext) {
    init(cx);
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    // Pick Polski from Preferences: Display Language.
    cx.dispatch_action(actions::SelectLanguage);
    cx.simulate_input("Polski");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(ember_i18n::language(), "pl");
    let labels: Vec<&str> = actions::commands().iter().map(|c| c.label).collect();
    assert!(labels.contains(&"Plik: Otwórz folder…"), "{labels:?}");
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n == "Język interfejsu: Polski"), "{notices:?}");
    // Back to English for the next test run on this thread.
    ember_i18n::set_language("en");
}

#[gpui::test]
fn plugin_terminal_requests_explain_a_missing_program(cx: &mut TestAppContext) {
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    let effect = ember_plugin_host::Effect::OpenTerminal {
        title: "Tool".into(),
        program: "ember-no-such-program-xyz".into(),
        args: vec![],
    };
    cx.update(|_, cx| store.update(cx, |s, cx| s.apply_for_test(vec![effect], cx)));
    cx.run_until_parked();
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n.contains("ember-no-such-program-xyz")), "{notices:?}");
    assert!(ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_none(), "no terminal for a missing program");
}

#[gpui::test]
fn recent_folders_are_newest_first_without_duplicates(cx: &mut TestAppContext) {
    init(cx);
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (ws, cx) = cx.add_window_view(Workspace::new);
    for dir in [a.path(), b.path(), a.path()] {
        let dir = dir.to_path_buf();
        cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(dir, window, cx)));
    }
    let recent = ws.read_with(cx, |ws, _| ws.recent_for_test());
    assert_eq!(recent, [a.path().to_path_buf(), b.path().to_path_buf()]);
}

#[gpui::test]
fn ctrl_shift_e_focuses_the_explorer_of_an_open_folder(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    let root = dir.path().to_path_buf();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root, window, cx)));
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-f");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (true, false));
    cx.simulate_keystrokes("ctrl-shift-e");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (true, true));
    let explorer = ws.read_with(cx, |ws, _| ws.explorer_for_test());
    assert!(cx.update(|window, cx| explorer.focus_handle(cx).is_focused(window)));
    // Hiding the sidebar hands focus back to the workbench, so shortcuts work.
    cx.simulate_keystrokes("ctrl-b ctrl-b");
    assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_for_test()), (true, true));
}

#[gpui::test]
fn middle_click_closes_a_tab(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.path().join(name), name).unwrap();
    }
    let (ws, cx) = cx.add_window_view(Workspace::new);
    let root = dir.path().to_path_buf();
    cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_folder(root.clone(), window, cx);
            for name in ["a.txt", "b.txt", "c.txt"] {
                ws.open_file(root.join(name), window, cx);
            }
        })
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tab = cx.debug_bounds("tab-1").expect("second tab is drawn");
    let names = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| -> Vec<String> {
        ws.read_with(cx, |ws, cx| ws.editor_paths_for_test(cx))
            .into_iter()
            .map(|p| p.unwrap().file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    let mut expected = names(&ws, cx);
    expected.remove(1);
    cx.simulate_mouse_down(tab.center(), MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(tab.center(), MouseButton::Middle, Modifiers::none());
    assert_eq!(names(&ws, cx), expected, "exactly the middle-clicked tab closes");
}

#[gpui::test]
fn language_server_references_rename_code_actions_and_signatures(cx: &mut TestAppContext) {
    init(cx);
    let log: std::sync::Arc<std::sync::Mutex<Vec<ember_lsp::serde_json::Value>>> = Default::default();
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_language_server_with(log.clone())));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(&file, "fn main() {}\nfn helper() {}\n").unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    wait_until(cx, |cx| !editor.read_with(cx, |e, _| e.diagnostics_for_test().is_empty()));
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));

    // Incremental sync: typing sends just the inserted text with its range.
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("x");
    cx.executor().advance_clock(std::time::Duration::from_millis(200)); // the sync debounce
    // (The log also notes symbol requests from the Outline: changes are the arrays.)
    wait_until(cx, |_| log.lock().unwrap().iter().any(|m| m.is_array()));
    let change = log.lock().unwrap().iter().find(|m| m.is_array()).unwrap()[0].clone();
    assert_eq!(change["text"], "x");
    assert_eq!(change["range"]["start"]["line"], 2, "{change}");
    cx.simulate_keystrokes("backspace");

    // Shift+F12 lists the references (sorted); Enter jumps to the first.
    cx.simulate_keystrokes("ctrl-home right right right shift-f12");
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some());
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test().unwrap());
    assert_eq!(palette.read_with(cx, |p, _| p.debug_state().1), 2);
    cx.simulate_keystrokes("enter");
    assert_eq!(selection(&editor, cx), 3..7, "first reference: main on line 1");

    // F2 renames: the palette starts with the current name.
    cx.simulate_keystrokes("f2");
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test().unwrap());
    assert_eq!(palette.read_with(cx, |p, _| p.debug_state().0), "main");
    cx.simulate_keystrokes("backspace backspace backspace backspace");
    cx.simulate_input("start");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| text(&editor, cx).starts_with("fn start() {}"));

    // Ctrl+. offers code actions; the first applies an edit...
    cx.simulate_keystrokes("ctrl-.");
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some());
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| text(&editor, cx).contains("fn helper() {};"));
    // ...the second runs a command, and the server sends the edit back.
    cx.simulate_keystrokes("ctrl-.");
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some());
    cx.simulate_keystrokes("down enter");
    wait_until(cx, |cx| text(&editor, cx).starts_with("// cmd\n"));
    wait_until(cx, |_| log.lock().unwrap().iter().any(|m| m["id"] == 99));
    let answer = log.lock().unwrap().iter().find(|m| m["id"] == 99).cloned().unwrap();
    assert_eq!(answer["result"]["applied"], true);

    // Typing "(" shows the signature with the current parameter; ")" hides it.
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("helper");
    cx.simulate_input("(");
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.signature_for_test()).is_some());
    let (label, active) = editor.read_with(cx, |e, _| e.signature_for_test().unwrap());
    assert_eq!((label.as_str(), active.as_deref()), ("fn helper(a: i32, b: i32)", Some("a: i32")));
    cx.simulate_input(")");
    assert!(editor.read_with(cx, |e, _| e.signature_for_test()).is_none());
}

#[gpui::test]
fn settings_page_changes_apply_at_once(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    init(cx);
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-,");
    let page = ws.read_with(cx, |ws, _| ws.settings_page_for_test()).expect("settings tab is shown");
    assert_eq!(page.read_with(cx, |p, cx| p.visible_for_test(cx)), 31);

    // Search narrows the list (labels, descriptions and keys).
    cx.update(|_, cx| page.update(cx, |p, cx| p.set_search_for_test("minimap", cx)));
    assert_eq!(page.read_with(cx, |p, cx| p.visible_for_test(cx)), 1);

    // Clicking the switch turns the minimap off right away.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let switch = cx.debug_bounds("switch-editor-minimap").expect("switch drawn");
    cx.simulate_click(switch.center(), Modifiers::none());
    assert!(!cx.update(|_, cx| crate::theme::ActiveTheme::settings(&*cx).editor.minimap));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let switch = cx.debug_bounds("switch-editor-minimap").unwrap();
    cx.simulate_click(switch.center(), Modifiers::none());
    assert!(cx.update(|_, cx| crate::theme::ActiveTheme::settings(&*cx).editor.minimap));

    // Ctrl+W closes the Settings tab.
    cx.simulate_keystrokes("ctrl-w");
    assert!(ws.read_with(cx, |ws, _| ws.settings_page_for_test()).is_none());
}

#[gpui::test]
fn plugin_settings_appear_in_the_settings_page_and_restart_the_plugin(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    // The example plugin, with settings declared in its manifest.
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let example = manifest_dir.join("../../sdk/examples/word-count");
    let target = manifest_dir.join("../../target/plugin-fixtures");
    let status = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "-q", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(example.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success(), "needs `rustup target add wasm32-unknown-unknown`");
    let plugins = tempfile::tempdir().unwrap();
    let installed = plugins.path().join("ember.word-count");
    std::fs::create_dir(&installed).unwrap();
    let manifest = std::fs::read_to_string(example.join("plugin.toml")).unwrap()
        + concat!(
            "\n[[settings]]\nkey = \"show_lines\"\ntype = \"boolean\"\ntitle = \"Show lines\"\n",
            "description = \"Also count lines.\"\n",
            "\n[[settings]]\nkey = \"label\"\ntype = \"string\"\ntitle = \"Label\"\n",
            "\n[[settings]]\nkey = \"mode\"\ntype = \"choice\"\ntitle = \"Mode\"\noptions = [\"words\", \"chars\"]\n",
        );
    std::fs::write(installed.join("plugin.toml"), manifest).unwrap();
    std::fs::copy(target.join("wasm32-unknown-unknown/release/word_count.wasm"), installed.join("plugin.wasm"))
        .unwrap();

    init(cx);
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    let id = "ember.word-count";
    let started = |cx: &mut VisualTestContext| store.read_with(cx, |s, _| s.started_with_for_test(id));
    let config = |pairs: &[(&str, &str)]| {
        Some(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<std::collections::BTreeMap<_, _>>())
    };
    wait_until(cx, |cx| !store.read_with(cx, |s, _| s.commands().is_empty()));
    assert_eq!(started(cx), config(&[("label", ""), ("mode", "words"), ("show_lines", "false")]), "defaults");

    // The Settings page has a Word Count group under Plugins.
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-,");
    let page = ws.read_with(cx, |ws, _| ws.settings_page_for_test()).expect("settings tab is shown");
    assert_eq!(page.read_with(cx, |p, cx| p.visible_for_test(cx)), 31 + 3);
    cx.update(|_, cx| page.update(cx, |p, cx| p.set_search_for_test("word count", cx)));
    assert_eq!(page.read_with(cx, |p, cx| p.visible_for_test(cx)), 3, "the plugin's name finds its settings");

    // Flipping the switch saves the value and restarts the plugin with it.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let switch = cx.debug_bounds("switch-plugin-ember.word-count-show_lines").expect("switch drawn");
    cx.simulate_click(switch.center(), Modifiers::none());
    let saved = cx.update(|_, cx| crate::theme::ActiveTheme::settings(&*cx).plugins[id]["show_lines"].clone());
    assert_eq!(saved, toml::Value::Boolean(true));
    wait_until(cx, |cx| started(cx) == config(&[("label", ""), ("mode", "words"), ("show_lines", "true")]));

    // Typing in a text setting applies once typing pauses.
    let input = page.read_with(cx, |p, _| p.plugin_input_for_test(id, "label")).expect("a text box");
    cx.update(|window, cx| window.focus(&input.focus_handle(cx)));
    cx.simulate_input("hello");
    assert_eq!(started(cx), config(&[("label", ""), ("mode", "words"), ("show_lines", "true")]), "not on every key");
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    wait_until(cx, |cx| started(cx) == config(&[("label", "hello"), ("mode", "words"), ("show_lines", "true")]));
    assert!(!store.read_with(cx, |s, _| s.commands().is_empty()), "still running after restarts");
    assert_eq!(store.read_with(cx, |s, _| s.commands().len()), 1, "the restart replaced the old instance");
}

#[gpui::test]
fn saving_can_trim_whitespace_and_add_a_final_newline(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        let mut settings = ember_settings::Settings::default();
        settings.files.trim_trailing_whitespace = true;
        settings.files.insert_final_newline = true;
        cx.set_global(SettingsState(settings));
    });
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(
        &file, "x  
y",
    )
    .unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-s");
    wait_until(cx, |_| {
        std::fs::read_to_string(&file).unwrap()
            == "x
y
"
    });
    assert_eq!(
        text(&editor, cx),
        "x
y
"
    );
}

#[gpui::test]
fn terminal_output_links_point_at_files_and_addresses(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        let mut settings = ember_settings::Settings::default();
        settings.terminal.shell = if cfg!(windows) { "cmd.exe".into() } else { "/bin/sh".into() };
        cx.set_global(SettingsState(settings));
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "1\n2\n3\n").unwrap();
    // Opening the folder reloads settings: pin the quick shell there too
    // (PowerShell can take longer than the test's patience to start on CI).
    std::fs::create_dir(dir.path().join(".ember")).unwrap();
    let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
    std::fs::write(dir.path().join(".ember/settings.toml"), format!("[terminal]\nshell = \"{shell}\"\n")).unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(dir.path().to_path_buf(), window, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).expect("terminal");
    let view = panel.read_with(cx, |p, _| p.active_view()).expect("shell");
    cx.simulate_input("echo \"a.txt:3 missing.txt:1 https://example.com/x.\"");
    cx.simulate_keystrokes("enter");
    // The echoed line (not the typed command); columns are found in it.
    let line = |cx: &mut VisualTestContext| {
        let screen = view.read_with(cx, |v, _| v.screen_for_test());
        screen
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains("a.txt:3 missing") && !l.contains("echo"))
            .map(|(i, l)| (i, l.to_string()))
    };
    wait_until_for(cx, 30, |cx| line(cx).is_some());
    let (r, text) = line(cx).unwrap();
    let col = |needle: &str| text[..text.find(needle).unwrap()].chars().count() + 1;
    let target = view.read_with(cx, |v, _| v.link_target_for_test(r, col("a.txt"))).expect("the file link");
    assert!(target.ends_with("a.txt:3:0"), "{target}");
    assert_eq!(
        view.read_with(cx, |v, _| v.link_target_for_test(r, col("missing"))),
        None,
        "missing files aren't links"
    );
    let url = view.read_with(cx, |v, _| v.link_target_for_test(r, col("example"))).expect("the address");
    assert_eq!(url, "https://example.com/x", "the sentence's full stop isn't part of it");
    cx.update(|_, cx| panel.update(cx, |p, cx| p.kill_active(cx)));
}

#[gpui::test]
fn dragging_a_file_onto_a_folder_moves_it(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::write(root.join("a.txt"), "a").unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(root.join("a.txt"), window, cx)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let from = cx.debug_bounds("explorer-row-a.txt").expect("file row");
    let to = cx.debug_bounds("explorer-row-src").expect("folder row");
    cx.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(from.center() + point(px(6.), px(6.)), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to.center(), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();

    assert!(root.join("src/a.txt").is_file(), "moved into the folder");
    assert!(!root.join("a.txt").exists());
    let paths = ws.read_with(cx, |ws, cx| ws.editor_paths_for_test(cx));
    assert_eq!(paths, vec![Some(root.join("src/a.txt"))], "the open tab follows the file");
}

#[gpui::test]
fn task_output_problems_go_to_the_problems_list_and_editors(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir_all(root.join(".ember")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join(".ember/tasks.toml"),
        "[[task]]\nname = \"Build\"\ncommand = \"echo build\"\nproblem_matcher = \"$rustc\"\n",
    )
    .unwrap();
    let main = root.join("src").join("main.rs");
    std::fs::write(&main, "fn main() {\n    let total = 1;\n}\n").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(main.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    let run_build = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
        cx.simulate_keystrokes("ctrl-shift-b");
        cx.simulate_input("Build");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).expect("terminal shown");
        panel.read_with(cx, |p, _| p.active_view()).expect("the task's terminal")
    };
    // What the compiler prints arrives in the task's terminal; once it pauses, it is searched.
    let print = |view: &Entity<crate::terminal::TerminalView>, text: &str, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.feed_for_test(text.replace('\n', "\r\n").as_bytes());
                v.output_changed(cx);
            })
        });
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
    };
    let problems = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| ws.lsp_for_test().read(cx).problems())
            .iter()
            .flat_map(|f| f.items.iter().map(|p| (f.path.clone(), p.message.clone())).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };

    let first = run_build(cx);
    print(
        &first,
        "   Compiling demo v0.1.0\nwarning: unused variable: `total`\n --> src/main.rs:2:9\n  |\n\nerror[E0425]: cannot find value `x` in this scope\n --> src/lib.rs:4:5\n",
        cx,
    );
    assert_eq!(
        problems(cx),
        [
            (root.join("src").join("lib.rs"), "cannot find value `x` in this scope (rustc: E0425)".to_string()),
            (main.clone(), "unused variable: `total` (rustc)".to_string()),
        ]
    );
    // The open file shows the warning under the word it is about.
    let marks = editor.read_with(cx, |e, _| e.diagnostics_for_test().to_vec());
    assert_eq!(marks.len(), 1);
    assert_eq!((marks[0].range.clone(), marks[0].severity), (20..25, crate::editor::Severity::Warning));
    // Ctrl+Shift+M swaps the task's terminal for the list (and Ctrl+` back).
    cx.simulate_keystrokes("ctrl-shift-m");
    assert!(ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_none());
    let list = ws.read_with(cx, |ws, _| ws.problems_for_test()).expect("the list is shown");
    assert_eq!(list.read_with(cx, |p, _| p.rows_for_test()).len(), 4);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-`");
    assert!(ws.read_with(cx, |ws, _| ws.problems_for_test()).is_none());
    assert!(ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_some());

    // Running it again replaces them with what the new run prints; the old
    // terminal is no longer searched.
    let second = run_build(cx);
    assert_ne!(first.entity_id(), second.entity_id());
    print(&second, "   Compiling demo v0.1.0\n    Finished dev profile\n", cx);
    assert!(problems(cx).is_empty(), "{:?}", problems(cx));
    assert!(editor.read_with(cx, |e, _| e.diagnostics_for_test().is_empty()));
    print(&first, "error: stale\n --> src/main.rs:1:1\n", cx);
    assert!(problems(cx).is_empty(), "the first run's terminal is not searched any more");
    for _ in 0..2 {
        let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).unwrap();
        cx.update(|_, cx| panel.update(cx, |p, cx| p.kill_active(cx)));
    }
}

#[gpui::test]
fn run_task_types_the_command_into_a_new_terminal(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".ember")).unwrap();
    std::fs::write(
        dir.path().join(".ember/tasks.toml"),
        "[[task]]\nname = \"Say hi\"\ncommand = \"echo ember-task\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(dir.path().to_path_buf(), window, cx)));
    cx.run_until_parked();

    cx.simulate_keystrokes("ctrl-shift-b");
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test()).expect("task list");
    assert_eq!(palette.read_with(cx, |p, _| p.debug_state().1), 6, "Say hi + five cargo tasks");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, _| ws.last_task_for_test()).as_deref(), Some("echo ember-task"));
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).expect("terminal shown");
    let view = panel.read_with(cx, |p, _| p.active_view()).expect("a terminal for the task");
    let sent: Vec<u8> = view.read_with(cx, |v, _| v.sent.concat());
    assert_eq!(sent, b"echo ember-task\r");
    cx.update(|_, cx| panel.update(cx, |p, cx| p.kill_active(cx)));
}

#[gpui::test]
fn a_plugin_program_terminal_stays_open_after_the_program_ends(cx: &mut TestAppContext) {
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    let (program, args): (&str, Vec<String>) = if cfg!(windows) {
        ("cmd.exe", ["/d", "/c", "echo kept-output & exit 3"].map(String::from).to_vec())
    } else {
        ("sh", ["-c", "echo kept-output; exit 3"].map(String::from).to_vec())
    };
    let effect = ember_plugin_host::Effect::OpenTerminal { title: "Run".into(), program: program.into(), args };
    cx.update(|_, cx| store.update(cx, |s, cx| s.apply_for_test(vec![effect], cx)));
    wait_until_for(cx, 30, |cx| ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_some());
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).unwrap();
    let view = panel.read_with(cx, |p, _| p.active_view()).expect("the program's terminal");
    // The program prints and ends at once: the terminal starts it at its shown size, so a
    // Windows console doesn't lose the output to a resize right after the start.
    // (The exit can be reported before the last output is drawn.)
    wait_until_for(cx, 30, |cx| {
        view.read_with(cx, |v, _| v.exited_for_test().is_some() && v.screen_for_test().contains("kept-output"))
    });
    // Still there, with its output and exit code, after the program ended.
    assert_eq!(panel.read_with(cx, |p, _| p.active_view()), Some(view.clone()));
    assert!(view.read_with(cx, |v, _| v.screen_for_test()).contains("kept-output"));
    // ConPTY doesn't report exit codes; elsewhere it's 3.
    let code = view.read_with(cx, |v, _| v.exited_for_test()).unwrap();
    assert!(code.is_none() || code == Some(3), "{code:?}");
    // Enter closes it.
    cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(panel.read_with(cx, |p, _| p.active_view()), None);
}

#[gpui::test]
fn ctrl_f_in_a_terminal_searches_its_output(cx: &mut TestAppContext) {
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    let (program, args): (&str, Vec<String>) = if cfg!(windows) {
        ("cmd.exe", ["/d", "/c", "echo alpha one, beta, Alpha two"].map(String::from).to_vec())
    } else {
        ("sh", ["-c", "echo alpha one, beta, Alpha two"].map(String::from).to_vec())
    };
    let effect = ember_plugin_host::Effect::OpenTerminal { title: "Out".into(), program: program.into(), args };
    cx.update(|_, cx| store.update(cx, |s, cx| s.apply_for_test(vec![effect], cx)));
    wait_until_for(cx, 30, |cx| ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_some());
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).unwrap();
    let view = panel.read_with(cx, |p, _| p.active_view()).unwrap();
    wait_until_for(cx, 30, |cx| view.read_with(cx, |v, _| v.screen_for_test().contains("Alpha two")));

    cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-f");
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.sent.is_empty()), "Ctrl+F isn't sent to the program");
    let bar = panel.read_with(cx, |p, _| p.find_bar_for_test()).expect("the find bar opens over the terminal");
    assert!(cx.debug_bounds("find-expand").is_none(), "no replace in a terminal");
    let status = |cx: &mut VisualTestContext| bar.read_with(cx, |b, cx| b.status_for_test(cx));

    cx.simulate_input("alpha");
    cx.run_until_parked();
    assert_eq!(status(cx), "2 of 2", "starts at the newest match");
    assert_eq!(view.read_with(cx, |v, _| v.selection()).as_deref(), Some("Alpha"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(status(cx), "1 of 2", "Enter goes up to older output");
    assert_eq!(view.read_with(cx, |v, _| v.selection()).as_deref(), Some("alpha"));
    cx.simulate_keystrokes("shift-enter");
    cx.run_until_parked();
    assert_eq!(status(cx), "2 of 2");
    cx.simulate_keystrokes("alt-c");
    cx.run_until_parked();
    assert_eq!(status(cx), "1 of 1", "match case");
    cx.simulate_input("zz");
    cx.run_until_parked();
    assert_eq!(status(cx), "No results");

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, _| p.find_bar_for_test()).is_none());
    assert!(cx.update(|window, cx| view.focus_handle(cx).is_focused(window)), "focus returns to the terminal");
    assert_eq!(view.read_with(cx, |v, _| v.search_status()), None, "the search ended");
}

#[gpui::test]
fn plugin_discord_presence_follows_its_requests_and_uninstall(cx: &mut TestAppContext) {
    use ember_plugin_host::Effect;
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    let apply = |cx: &mut VisualTestContext, e: Effect| {
        cx.update(|_, cx| store.update(cx, |s, cx| s.apply_for_test(vec![e], cx)))
    };
    let presences = |cx: &mut VisualTestContext| store.read_with(cx, |s, _| s.presences_for_test());
    let set = |id: &str| Effect::Discord {
        plugin: "ember.discord-presence".into(),
        client_id: id.into(),
        activity: Some(("Editing".into(), String::new())),
    };
    assert!(presences(cx).is_empty(), "nothing runs until a plugin asks");
    apply(cx, set("1234"));
    assert_eq!(presences(cx), [("ember.discord-presence".to_string(), "1234".to_string())]);
    apply(cx, set("5678"));
    assert_eq!(presences(cx), [("ember.discord-presence".to_string(), "5678".to_string())], "a new id restarts it");
    apply(cx, Effect::Discord { plugin: "ember.discord-presence".into(), client_id: "5678".into(), activity: None });
    assert!(presences(cx).is_empty(), "clearing stops it");
    apply(cx, set("1234"));
    cx.update(|_, cx| store.update(cx, |s, cx| s.uninstall("ember.discord-presence", cx)));
    assert!(presences(cx).is_empty(), "uninstalling stops it");
}

#[gpui::test]
fn installing_a_plugin_package_asks_then_adds_its_commands(cx: &mut TestAppContext) {
    // The example plugin, built for wasm32 (cached by cargo), packed into a .ember-plugin.
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let example = manifest_dir.join("../../sdk/examples/word-count");
    let target = manifest_dir.join("../../target/plugin-fixtures");
    let status = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "-q", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(example.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success(), "needs `rustup target add wasm32-unknown-unknown`");
    let staging = tempfile::tempdir().unwrap();
    std::fs::copy(example.join("plugin.toml"), staging.path().join("plugin.toml")).unwrap();
    std::fs::copy(target.join("wasm32-unknown-unknown/release/word_count.wasm"), staging.path().join("plugin.wasm"))
        .unwrap();
    let (_, bytes) = ember_plugin_host::package::pack(staging.path()).unwrap();
    let package = staging.path().join("word-count.ember-plugin");
    std::fs::write(&package, bytes).unwrap();

    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let folder = tempfile::tempdir().unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(folder.path().to_path_buf(), window, cx)));
    cx.run_until_parked();
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    cx.update(|_, cx| store.update(cx, |s, cx| s.install(crate::plugins::Source::Package(package.clone()), cx)));
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    wait_until(cx, |cx| !store.read_with(cx, |s, _| s.commands().is_empty()));
    assert!(plugins.path().join("ember.word-count/plugin.wasm").is_file(), "unpacked into the plugins folder");
    let labels: Vec<String> = store.read_with(cx, |s, _| s.commands().into_iter().map(|c| c.label).collect());
    assert_eq!(labels, ["Word Count: Count Words in Active File"]);
}

/// The word-count example built for wasm32 and packed as a .ember-plugin.
fn word_count_package() -> Vec<u8> {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let example = manifest_dir.join("../../sdk/examples/word-count");
    let target = manifest_dir.join("../../target/plugin-fixtures");
    let status = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "-q", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(example.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success(), "needs `rustup target add wasm32-unknown-unknown`");
    let staging = tempfile::tempdir().unwrap();
    std::fs::copy(example.join("plugin.toml"), staging.path().join("plugin.toml")).unwrap();
    std::fs::copy(target.join("wasm32-unknown-unknown/release/word_count.wasm"), staging.path().join("plugin.wasm"))
        .unwrap();
    ember_plugin_host::package::pack(staging.path()).unwrap().1
}

#[gpui::test]
fn marketplace_installs_verified_packages_and_uninstalls(cx: &mut TestAppContext) {
    let bytes = word_count_package();
    let url = "https://github.com/Domin-Studio/Ember-Code-Plugins/releases/download/test/word-count.ember-plugin";
    let index = crate::marketplace::parse(
        format!(
            r#"{{"schema_version": 1, "plugins": [{{"id": "ember.word-count", "name": "Word Count", "publisher": "ember",
            "description": "Words in the status bar.", "trust": "official", "versions": [{{"version": "0.1.0", "engines": {{}},
            "download_url": "{url}", "sha256": "{}", "size": {}, "published_at": "2026-12-06T00:00:00Z",
            "permissions": ["ui.statusbar"]}}]}}]}}"#,
            ember_plugin_host::package::sha256_hex(&bytes),
            bytes.len()
        )
        .as_bytes(),
    )
    .unwrap();
    crate::extensions_page::TEST_REGISTRY.with(|r| *r.borrow_mut() = Some(index));
    crate::plugins::TEST_DOWNLOADS.lock().unwrap().insert(url.into(), bytes);

    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-shift-x");
    let page = ws.read_with(cx, |ws, _| ws.extensions_page_for_test()).expect("Extensions tab");
    assert_eq!(page.read_with(cx, |p, cx| p.counts_for_test(cx)), (0, 1), "nothing installed, one available");

    cx.update(|_, cx| page.update(cx, |p, cx| p.install_for_test("ember.word-count", cx)));
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| !store.read_with(cx, |s, _| s.commands().is_empty()));
    assert_eq!(page.read_with(cx, |p, cx| p.counts_for_test(cx)).0, 1);

    cx.update(|_, cx| store.update(cx, |s, cx| s.uninstall("ember.word-count", cx)));
    assert!(store.read_with(cx, |s, _| s.commands().is_empty()), "its commands are gone");
    assert!(!plugins.path().join("ember.word-count").exists(), "its files are gone");
    assert_eq!(page.read_with(cx, |p, cx| p.counts_for_test(cx)).0, 0);
}

#[gpui::test]
fn marketplace_refuses_packages_that_do_not_match_the_registry(cx: &mut TestAppContext) {
    let url = "https://github.com/Domin-Studio/Ember-Code-Plugins/releases/download/test/tampered.ember-plugin";
    let index = crate::marketplace::parse(
        format!(
            r#"{{"schema_version": 1, "plugins": [{{"id": "ember.tampered", "name": "Tampered", "publisher": "ember",
            "description": "d", "trust": "community", "versions": [{{"version": "1.0.0", "engines": {{}},
            "download_url": "{url}", "sha256": "{}", "size": 8, "published_at": "2026-12-06T00:00:00Z", "permissions": []}}]}}]}}"#,
            "0".repeat(64)
        )
        .as_bytes(),
    )
    .unwrap();
    crate::extensions_page::TEST_REGISTRY.with(|r| *r.borrow_mut() = Some(index));
    crate::plugins::TEST_DOWNLOADS.lock().unwrap().insert(url.into(), b"12345678".to_vec());
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-shift-x");
    let page = ws.read_with(cx, |ws, _| ws.extensions_page_for_test()).unwrap();
    cx.update(|_, cx| page.update(cx, |p, cx| p.install_for_test("ember.tampered", cx)));
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.notices_for_test()).iter().any(|n| n.contains("SHA-256")));
    assert!(!plugins.path().join("ember.tampered").exists(), "nothing was installed");
}

#[test]
fn breakpoints_send_only_what_is_set() {
    use crate::debug::Breakpoint;
    assert_eq!(Breakpoint::default().to_dap(3), serde_json::json!({"line": 3}));
    let bp = Breakpoint { condition: " x > 1 ".into(), hit_condition: String::new(), log_message: "x={x}".into() };
    assert_eq!(bp.to_dap(7), serde_json::json!({"line": 7, "condition": "x > 1", "logMessage": "x={x}"}));
    assert_eq!(bp.mark(), crate::editor::BreakpointMark::Log, "a log message makes it a logpoint");
    let bp = Breakpoint { hit_condition: ">= 2".into(), ..Default::default() };
    assert_eq!(bp.mark(), crate::editor::BreakpointMark::Conditional);
    assert_eq!(bp.summary().as_deref(), Some("hit count >= 2"));
    assert_eq!(Breakpoint::default().summary(), None);
}

#[gpui::test]
fn shift_f9_edits_a_breakpoint_condition_and_log_message(cx: &mut TestAppContext) {
    use crate::debug::BreakpointField;
    use crate::editor::BreakpointMark;
    init(cx);
    crate::debug::TEST_DAP_LAUNCHER.with(|l| *l.borrow_mut() = Some(crate::debug::fake_launcher()));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let file = root.join("prog.py");
    std::fs::write(&file, "a = 1\nb = 2\nanswer = 42\nprint(answer)\n").unwrap();
    std::fs::create_dir(root.join(".ember")).unwrap();
    std::fs::write(
        root.join(".ember/launch.toml"),
        "[[configuration]]\nname = \"Fake\"\ntype = \"custom\"\nadapter = [\"fake-adapter\"]\nprogram = \"${file}\"\n",
    )
    .unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    let debug = ws.read_with(cx, |ws, _| ws.debug_for_test());
    let panel = ws.read_with(cx, |ws, _| ws.debug_panel_for_test());

    // Shift+F9 on line 3 adds a breakpoint and opens its condition editor.
    cx.simulate_keystrokes("ctrl-home down down shift-f9");
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, _| p.breakpoint_edit_for_test()),
        Some((file.clone(), 3, BreakpointField::Condition))
    );
    cx.simulate_input("answer > 1");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(panel.read_with(cx, |p, _| p.breakpoint_edit_for_test()), None, "enter saves and closes");
    let bp = debug.read_with(cx, |d, _| d.breakpoint(&file, 3).cloned().unwrap());
    assert_eq!(bp.condition, "answer > 1");
    assert_eq!(editor.read_with(cx, |e, _| e.breakpoint_marks_for_test()), [(2, BreakpointMark::Conditional)]);

    // Starting a session sends the condition to the adapter.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("f5");
    wait_until(cx, |cx| debug.read_with(cx, |d, _| d.console.iter().any(|(_, t)| t.contains("bp 3 if answer > 1"))));

    // A change made straight away, while the session may still be starting, reaches the
    // adapter too (it used to be dropped until the session was running).
    let bp =
        crate::debug::Breakpoint { condition: "answer > 1".into(), hit_condition: "2".into(), ..Default::default() };
    cx.update(|_, cx| debug.update(cx, |d, cx| d.set_breakpoint(file.clone(), 3, bp, cx)));
    wait_until(cx, |cx| debug.read_with(cx, |d, _| d.console.iter().any(|(_, t)| t == "bp 3 if answer > 1 hits 2")));
    wait_until(cx, |cx| debug.read_with(cx, |d, _| d.state == crate::debug::State::Stopped && !d.scopes.is_empty()));

    // Editing again: switch to Log Message; the condition typed before is kept.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("shift-f9");
    cx.run_until_parked();
    let input = panel.read_with(cx, |p, _| p.breakpoint_input_for_test());
    assert_eq!(input.read_with(cx, |i, _| i.text().to_string()), "answer > 1", "opens with the current condition");
    cx.update(|window, cx| {
        panel.update(cx, |p, cx| p.switch_breakpoint_field_for_test(BreakpointField::LogMessage, window, cx))
    });
    cx.simulate_input("answer is {answer}");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| {
        debug.read_with(cx, |d, _| {
            d.console.iter().any(|(_, t)| t == "bp 3 if answer > 1 hits 2 log answer is {answer}")
        })
    });
    assert_eq!(editor.read_with(cx, |e, _| e.breakpoint_marks_for_test()), [(2, BreakpointMark::Log)]);

    // Escape cancels without changing anything.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("shift-f9");
    cx.run_until_parked();
    cx.simulate_input("changed");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(panel.read_with(cx, |p, _| p.breakpoint_edit_for_test()), None);
    assert_eq!(debug.read_with(cx, |d, _| d.breakpoint(&file, 3).unwrap().log_message.clone()), "answer is {answer}");
    cx.update(|_, cx| debug.update(cx, |d, cx| d.stop(cx)));
}

#[gpui::test]
fn debugging_breakpoints_stepping_variables_and_console(cx: &mut TestAppContext) {
    init(cx);
    crate::debug::TEST_DAP_LAUNCHER.with(|l| *l.borrow_mut() = Some(crate::debug::fake_launcher()));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let file = root.join("prog.py");
    std::fs::write(&file, "a = 1\nb = 2\nanswer = 42\nprint(answer)\n").unwrap();
    std::fs::create_dir(root.join(".ember")).unwrap();
    std::fs::write(
        root.join(".ember/launch.toml"),
        "[[configuration]]\nname = \"Fake\"\ntype = \"custom\"\nadapter = [\"fake-adapter\"]\nprogram = \"${file}\"\n",
    )
    .unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    let debug = ws.read_with(cx, |ws, _| ws.debug_for_test());

    // F9 on line 3 sets a breakpoint (shown in the editor's gutter).
    cx.simulate_keystrokes("ctrl-home down down f9");
    assert_eq!(debug.read_with(cx, |d, _| d.lines_for(&file)), vec![(2, crate::editor::BreakpointMark::Plain)]);
    assert_eq!(editor.read_with(cx, |e, _| e.debug_marks_for_test()), (vec![2], None));

    // F5 starts the only configuration; it stops at the breakpoint.
    cx.simulate_keystrokes("f5");
    wait_until(cx, |cx| debug.read_with(cx, |d, _| d.state == crate::debug::State::Stopped && !d.scopes.is_empty()));
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.debug_marks_for_test().1) == Some(2));
    let locals = debug.read_with(cx, |d, _| d.scopes[0].children.clone().unwrap());
    assert_eq!((locals[0].name.as_str(), locals[0].value.as_str()), ("answer", "42"));
    assert!(debug.read_with(cx, |d, _| d.console.iter().any(|(_, t)| t == "program started")));

    // Expanding a variable loads its children; a watch is evaluated.
    cx.update(|_, cx| debug.update(cx, |d, cx| d.toggle_var(vec![0, 1], cx)));
    wait_until(cx, |cx| {
        debug.read_with(cx, |d, _| {
            d.scopes[0].children.as_ref().unwrap()[1].children.as_ref().is_some_and(|c| c.len() == 2)
        })
    });
    cx.update(|_, cx| debug.update(cx, |d, cx| d.add_watch("answer * 2".into(), cx)));
    wait_until(cx, |cx| {
        debug.read_with(cx, |d, _| d.watches.first().and_then(|w| w.1.clone()).as_deref() == Some("84"))
    });

    // F10 steps to the next line.
    cx.simulate_keystrokes("f10");
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.debug_marks_for_test().1) == Some(3));

    // F5 continues to the end: the session closes and the marker goes.
    cx.simulate_keystrokes("f5");
    wait_until(cx, |cx| debug.read_with(cx, |d, _| d.state == crate::debug::State::Idle));
    assert_eq!(editor.read_with(cx, |e, _| e.debug_marks_for_test()), (vec![2], None), "breakpoints stay");
    assert!(debug.read_with(cx, |d, _| d.console.iter().any(|(_, t)| t.contains("code 0"))));
}

#[test]
fn plugin_programs_run_scripts_through_cmd() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("tool.cmd");
    std::fs::write(&script, "@echo off\n").unwrap();
    let path = script.to_string_lossy().into_owned();
    let p = crate::workspace::program_profile("Tool", &path, &["--flag".into()], None).unwrap();
    assert_eq!((p.name.as_str(), p.program.as_str()), ("Tool", "cmd.exe"));
    assert_eq!(p.args, ["/d", "/c", path.as_str(), "--flag"]);
    let exe = dir.path().join("tool.exe");
    let p = crate::workspace::program_profile("Tool", &exe.to_string_lossy(), &["x".into()], None).unwrap();
    // A relative path with folders comes from the open folder (a project's virtual environment).
    std::fs::create_dir_all(dir.path().join(".venv/bin")).unwrap();
    std::fs::write(dir.path().join(".venv/bin/python"), "").unwrap();
    let venv = crate::workspace::program_profile("Py", ".venv/bin/python", &[], Some(dir.path())).unwrap();
    assert_eq!(std::path::PathBuf::from(&venv.program), dir.path().join(".venv/bin/python"));
    assert!(crate::workspace::program_profile("Py", ".venv/bin/missing", &[], Some(dir.path())).is_none());
    assert!(crate::workspace::program_profile("Py", ".venv/bin/python", &[], None).is_none(), "no folder open");
    assert_eq!((p.program.as_str(), p.args.as_slice()), (&*exe.to_string_lossy(), &["x".to_string()][..]));
}

#[gpui::test]
fn importing_vscode_settings_asks_then_writes(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("settings.json");
    let target = dir.path().join("settings.toml");
    std::fs::write(
        &source,
        "{\n  // mine\n  \"editor.fontSize\": 17,\n  \"editor.wordWrap\": \"on\",\n  \"vim.enable\": true,\n}\n",
    )
    .unwrap();
    std::fs::write(&target, "# my notes\n[editor]\ntab_size = 3\n").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);

    // Cancel: nothing is written.
    cx.update(|window, cx| {
        ws.update(cx, |ws, cx| ws.import_vscode_settings(source.clone(), target.clone(), window, cx))
    });
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "# my notes\n[editor]\ntab_size = 3\n");

    // Import: the values join the file, keeping what was there.
    cx.update(|window, cx| {
        ws.update(cx, |ws, cx| ws.import_vscode_settings(source.clone(), target.clone(), window, cx))
    });
    cx.simulate_prompt_answer("Import");
    cx.run_until_parked();
    let written = std::fs::read_to_string(&target).unwrap();
    assert!(written.starts_with("# my notes\n"), "{written}");
    let (settings, errors) = ember_settings::load(&target, None);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(settings.editor.font_size, 17.);
    assert!(settings.editor.word_wrap);
    assert_eq!(settings.editor.tab_size, 3);
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n.contains("Imported 2") && n.contains("1 without")), "{notices:?}");
}

#[gpui::test]
fn split_editor_shows_one_document_in_two_groups(cx: &mut TestAppContext) {
    let (ws, left, _dir, cx) = workspace_with_file("alpha\nbeta\n", cx);
    let path = left.read_with(cx, |e, _| e.path().unwrap().to_path_buf());
    cx.simulate_keystrokes("ctrl-\\");
    cx.run_until_parked();
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups, vec![vec![Some(path.clone())], vec![Some(path.clone())]]);
    assert_eq!(focused, 1, "the new group has focus");
    let right = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    assert_ne!(left, right, "each group has its own view");

    // Typing on the right shows on the left at once; the left cursor stays put.
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("gamma");
    assert_eq!(text(&left, cx), "alpha\nbeta\ngamma");
    assert_eq!(selection(&left, cx), 0..0);
    assert_eq!(ws.read_with(cx, |ws, cx| ws.dirty_count(cx)), 1, "one document, counted once");

    // Undo from the left view undoes the edit made on the right.
    cx.simulate_keystrokes("ctrl-k ctrl-left");
    assert_eq!(ws.read_with(cx, |ws, cx| ws.groups_for_test(cx)).1, 0);
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&left, cx), "alpha\nbeta\n");
    assert_eq!(text(&right, cx), "alpha\nbeta\n");
    cx.simulate_keystrokes("ctrl-y");
    assert_eq!(text(&right, cx), "alpha\nbeta\ngamma");

    // Saving either view saves the document; both become clean.
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n"), "alpha\nbeta\ngamma");
    assert!(!left.read_with(cx, |e, _| e.state.is_dirty()));
    assert!(!right.read_with(cx, |e, _| e.state.is_dirty()));

    // An unsaved change shown elsewhere closes without asking; the empty group goes away.
    cx.simulate_keystrokes("ctrl-k ctrl-right");
    cx.simulate_input("!");
    cx.simulate_keystrokes("ctrl-w");
    assert!(!cx.has_pending_prompt(), "the left group still shows the change");
    cx.run_until_parked();
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups, vec![vec![Some(path.clone())]]);
    assert_eq!(focused, 0);
    assert!(text(&left, cx).contains('!') && left.read_with(cx, |e, _| e.state.is_dirty()));
    // The last view of a dirty document still asks.
    cx.simulate_keystrokes("ctrl-w");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
}

#[gpui::test]
fn moving_editors_between_groups(cx: &mut TestAppContext) {
    let (ws, first, dir, cx) = workspace_with_file("one\n", cx);
    let a = first.read_with(cx, |e, _| e.path().unwrap().to_path_buf());
    let b = dir.path().join("other.txt");
    std::fs::write(&b, "two\n").unwrap();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(b.clone(), window, cx)));
    cx.run_until_parked();

    // Ctrl+Alt+Right: the active tab moves into a new group on the right.
    cx.simulate_keystrokes("ctrl-alt-right");
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups, vec![vec![Some(a.clone())], vec![Some(b.clone())]]);
    assert_eq!(focused, 1);
    // Alone at the right edge: nothing to do.
    cx.simulate_keystrokes("ctrl-alt-right");
    assert_eq!(ws.read_with(cx, |ws, cx| ws.groups_for_test(cx)).0.len(), 2);

    // Opening a file shown in the other group adds a view of the same document here.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(a.clone(), window, cx)));
    cx.run_until_parked();
    let right_a = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    assert_ne!(right_a, first);
    assert!(right_a.read_with(cx, |r, cx| r.is_view_of(first.read(cx))));
    let (groups, _) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups[1], vec![Some(b.clone()), Some(a.clone())]);

    // Moving it back left replaces the view already there; the left group keeps one tab.
    cx.simulate_keystrokes("ctrl-alt-left");
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups, vec![vec![Some(a.clone())], vec![Some(b.clone())]]);
    assert_eq!(focused, 0);
    // Moving the last tab out of a group removes the group.
    cx.simulate_keystrokes("ctrl-k ctrl-right ctrl-alt-left");
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups, vec![vec![Some(a), Some(b)]]);
    assert_eq!(focused, 0);
}

#[gpui::test]
fn split_views_follow_a_reload_from_disk_once(cx: &mut TestAppContext) {
    let (ws, left, _dir, cx) = workspace_with_file("one\n", cx);
    let path = left.read_with(cx, |e, _| e.path().unwrap().to_path_buf());
    cx.simulate_keystrokes("ctrl-\\");
    cx.run_until_parked();
    let right = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    std::fs::write(&path, "one\ntwo\n").unwrap();
    let changes = ember_project::watch::Changes { dirs: vec![], files: vec![path.clone()], git: false };
    cx.update(|_, cx| ws.update(cx, |ws, cx| ws.on_disk_changes(changes, cx)));
    cx.run_until_parked();
    assert_eq!(text(&left, cx), "one\ntwo\n");
    assert_eq!(text(&right, cx), "one\ntwo\n");
    assert!(!right.read_with(cx, |e, _| e.state.is_dirty()));
    // One undo step restores both.
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&left, cx), "one\n");
    assert_eq!(text(&right, cx), "one\n");
}

#[gpui::test]
fn clicking_a_group_focuses_it(cx: &mut TestAppContext) {
    use gpui::{Modifiers, point, px};
    let (ws, left, _dir, cx) = workspace_with_file("one\ntwo\n", cx);
    cx.simulate_keystrokes("ctrl-\\");
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, cx| ws.groups_for_test(cx)).1, 1);
    let bounds = cx.debug_bounds("editor-group-0").expect("left group drawn");
    let right_bounds = cx.debug_bounds("editor-group-1").expect("right group drawn");
    assert!(right_bounds.left() >= bounds.right() - px(1.), "groups sit side by side");
    cx.simulate_click(point(bounds.center().x, bounds.top() + px(80.)), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, cx| ws.groups_for_test(cx)).1, 0);
    // Typing now goes to the left view.
    cx.simulate_input("x");
    assert!(text(&left, cx).contains('x'), "the left view has the keyboard");
}

#[gpui::test]
fn recording_a_shortcut_rebinds_the_command(cx: &mut TestAppContext) {
    use gpui::{Modifiers, px};
    // An open file, so Go to File has something to offer.
    let (ws, _editor, _dir, cx) = workspace_with_file("text\n", cx);
    cx.simulate_keystrokes("ctrl-k ctrl-s");
    cx.run_until_parked();
    let page = ws.read_with(cx, |ws, _| ws.keybindings_page_for_test()).expect("Keyboard Shortcuts opened");

    // Search narrows the list; clicking a row starts recording.
    cx.simulate_input("go to file");
    cx.run_until_parked();
    let row = cx.debug_bounds("keys-workspace::QuickOpen").expect("Go to File is listed");
    cx.simulate_click(row.center() - gpui::point(px(200.), px(0.)), Modifiers::none());
    assert_eq!(page.read_with(cx, |p, _| p.recording_for_test()), Some(("workspace::QuickOpen".into(), vec![])));

    // Keys go to the recorder, not to their commands; Escape cancels.
    cx.simulate_keystrokes("ctrl-p");
    assert!(ws.read_with(cx, |ws, _| ws.palette_for_test()).is_none(), "Ctrl+P did not open Go to File");
    assert_eq!(page.read_with(cx, |p, _| p.recording_for_test()).unwrap().1, ["ctrl-p"]);
    cx.simulate_keystrokes("escape");
    assert!(page.read_with(cx, |p, _| p.recording_for_test()).is_none());

    // A two-step shortcut, saved with Enter.
    cx.simulate_click(row.center() - gpui::point(px(200.), px(0.)), Modifiers::none());
    cx.simulate_keystrokes("ctrl-k ctrl-y enter");
    cx.run_until_parked();
    assert!(page.read_with(cx, |p, _| p.recording_for_test()).is_none());
    let keys = cx.update(|_, cx| crate::keymap::keys_for(&crate::actions::QuickOpen, cx));
    assert_eq!(keys.as_deref(), Some("ctrl-k ctrl-y"));

    // The old keys do nothing now; the new ones open Go to File.
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-p");
    assert!(ws.read_with(cx, |ws, _| ws.palette_for_test()).is_none(), "Ctrl+P is free now");
    cx.simulate_keystrokes("ctrl-k ctrl-y");
    assert!(ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some(), "the new shortcut works");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // Reset restores the default.
    cx.update(|_, cx| page.update(cx, |p, cx| p.set("workspace::QuickOpen", Vec::new(), cx)));
    let keys = cx.update(|_, cx| crate::keymap::keys_for(&crate::actions::QuickOpen, cx));
    assert_eq!(keys.as_deref(), Some("ctrl-p"));
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-p");
    assert!(ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some(), "Ctrl+P works again");
}

#[gpui::test]
fn explorer_rows_span_the_full_width(cx: &mut TestAppContext) {
    let (_ws, _explorer, _dir, cx) = workspace_with_explorer(cx);
    cx.run_until_parked();
    // The highlight (hover / selection) covers the row side to side, not just icon and name.
    let short = cx.debug_bounds("explorer-row-src").expect("src row");
    let long = cx.debug_bounds("explorer-row-README.md").expect("README row");
    assert_eq!(short.size.width, long.size.width, "rows are as wide as the explorer");
    assert!(short.size.width > gpui::px(150.), "{:?}", short.size.width);
}

#[gpui::test]
fn editorconfig_sets_indentation_and_save_rules(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".editorconfig"),
        "root = true\n[*]\nindent_style = space\nindent_size = 2\ntrim_trailing_whitespace = true\ninsert_final_newline = true\n[Makefile]\nindent_style = tab\n",
    )
    .unwrap();
    let file = dir.path().join("app.js");
    std::fs::write(&file, "if (x) {\n}").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    assert_eq!(editor.read_with(cx, |e, _| (e.state.tab_size, e.state.insert_spaces)), (2, true));
    // Enter after "{" indents by two spaces; saving trims and adds the final newline.
    cx.simulate_keystrokes("ctrl-home end enter");
    cx.simulate_input("go();   ");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "if (x) {\n  go();\n}\n");

    let make = dir.path().join("Makefile");
    std::fs::write(&make, "all:\n").unwrap();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(make.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    assert!(!editor.read_with(cx, |e, _| e.state.insert_spaces), "Makefiles use tabs");
}

#[gpui::test]
fn inline_diagnostics_show_the_worst_problem_per_line(cx: &mut TestAppContext) {
    use crate::editor::{DiagnosticMark, Severity};
    let (editor, cx) = editor_window("let a = 1;\nlet b = a +;\nok\n", cx);
    let mark = |range: std::ops::Range<usize>, severity, message: &str| DiagnosticMark {
        range,
        severity,
        message: message.into(),
    };
    cx.update(|_, cx| {
        editor.update(cx, |e, cx| {
            e.set_diagnostics(
                vec![
                    mark(4..5, Severity::Warning, "unused variable `a`"),
                    mark(15..16, Severity::Warning, "unused variable `b`"),
                    mark(21..22, Severity::Error, "expected expression\nfound `;`"),
                    mark(18..19, Severity::Info, "consider a constant"),
                ],
                cx,
            )
        })
    });
    let shown = editor.read_with(cx, |e, _| e.inline_diagnostics());
    let lines: Vec<(usize, Severity, &str)> = shown.iter().map(|(l, (s, m))| (*l, *s, m.as_str())).collect();
    assert_eq!(
        lines,
        [(0, Severity::Warning, "unused variable `a`"), (1, Severity::Error, "expected expression  (+2)")]
    );
    // Drawn without trouble, with the setting on and off.
    cx.run_until_parked();
    cx.update(|_, cx| {
        gpui::BorrowAppContext::update_global::<SettingsState, _>(cx, |s, _| s.0.editor.inline_diagnostics = false)
    });
    cx.update(|_, cx| editor.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
}

#[gpui::test]
fn plugin_locations_open_where_they_point(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.rs"), "fn a() {}\n\n// TODO: tidy\n").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    let root = dir.path().to_path_buf();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root, window, cx)));
    cx.run_until_parked();
    let found =
        |path: &str, line| ember_plugin_host::Found { path: path.into(), line, column: 3, text: "TODO: tidy".into() };
    cx.update(|window, cx| {
        ws.update(cx, |ws, cx| {
            ws.show_plugin_locations("TODOs", &[found("src/a.rs", 2), found("../outside.rs", 0)], window, cx)
        })
    });
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test()).expect("the list is shown");
    assert_eq!(palette.read_with(cx, |p, _| p.item_count_for_test()), 1, "paths leaving the folder are dropped");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test()).expect("file opened");
    assert!(editor.read_with(cx, |e, _| e.path().unwrap().ends_with("src/a.rs")));
    let cursor = editor.read_with(cx, |e, _| e.state.buffer.line_col(e.state.selections().primary().head));
    assert_eq!(cursor, (2, 3));

    // Nothing found: a notice instead of an empty list.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.show_plugin_locations("TODOs", &[], window, cx)));
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n.contains("TODOs: nothing found")), "{notices:?}");
}

/// The Todo Tree and Code Runner plugins from the plugins repo (built `plugin.wasm`), in a real folder.
/// Needs EMBER_TEST_PLUGINS_REPO, `node` and `rustc` on PATH.
#[gpui::test]
#[ignore]
fn real_todo_tree_and_code_runner_plugins(cx: &mut TestAppContext) {
    let repo = std::path::PathBuf::from(std::env::var("EMBER_TEST_PLUGINS_REPO").expect("set EMBER_TEST_PLUGINS_REPO"));
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    for name in ["todo-tree", "code-runner"] {
        let dir = plugins.path().join(format!("ember.{name}"));
        std::fs::create_dir(&dir).unwrap();
        for f in ["plugin.toml", "plugin.wasm"] {
            std::fs::copy(repo.join("plugins").join(name).join(f), dir.join(f)).unwrap();
        }
    }
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("src")).unwrap();
    std::fs::write(project.path().join("src/app.js"), "// TODO: greet properly\nconsole.log('hello from node');\n")
        .unwrap();
    std::fs::write(
        project.path().join("scratch.rs"),
        "fn main() {\n    // FIXME: more\n    println!(\"hello from rustc\");\n}\n",
    )
    .unwrap();
    std::fs::write(project.path().join("notes.txt"), "let TODO = 'not a comment';\n").unwrap();

    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    for _ in 0..2 {
        wait_until(cx, |cx| cx.has_pending_prompt());
        cx.simulate_prompt_answer("Allow");
    }
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().filter(|(_, on)| *on).count()) == 2);
    let root = project.path().to_path_buf();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();

    // Todo Tree: both comments, not the variable in notes.txt; choosing one opens it.
    cx.update(|_, cx| store.update(cx, |s, cx| s.run_command("ember.todo-tree".into(), "folder".into(), cx)));
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some());
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test()).unwrap();
    assert_eq!(palette.read_with(cx, |p, _| p.item_count_for_test()), 2);
    cx.simulate_input("greet");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test()).expect("opened");
    assert!(editor.read_with(cx, |e, _| e.path().unwrap().ends_with("src/app.js")));
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.statuses()).iter().any(|s| s.contains("1 TODO")));

    // Code Runner: node for the JavaScript file.
    cx.update(|_, cx| store.update(cx, |s, cx| s.run_command("ember.code-runner".into(), "run".into(), cx)));
    wait_until_for(cx, 30, |cx| ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_some());
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).unwrap();
    let screen_has = |panel: &Entity<crate::terminal::TerminalPanel>, text: &str, cx: &mut VisualTestContext| {
        panel
            .read_with(cx, |p, _| p.active_view())
            .is_some_and(|v| v.read_with(cx, |v, _| v.screen_for_test()).contains(text))
    };
    wait_until_for(cx, 30, |cx| screen_has(&panel, "hello from node", cx));

    // A lone Rust file: compiled with rustc through the platform shell, then run.
    let rs = root.join("scratch.rs");
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(rs, window, cx)));
    cx.run_until_parked();
    cx.update(|_, cx| store.update(cx, |s, cx| s.run_command("ember.code-runner".into(), "run".into(), cx)));
    wait_until_for(cx, 120, |cx| screen_has(&panel, "hello from rustc", cx));
    let view = panel.read_with(cx, |p, _| p.active_view()).unwrap();
    eprintln!("terminal:\n{}", view.read_with(cx, |v, _| v.screen_for_test()).trim());
}

#[gpui::test]
fn plugin_snippets_expand_with_tab_stops(cx: &mut TestAppContext) {
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    data_plugin(
        plugins.path(),
        "acme.snips",
        "[[snippets]]\nlanguages = [\"javascript\"]\npath = \"snippets/js.json\"\n",
    );
    let snippets = plugins.path().join("acme.snips").join("snippets");
    std::fs::create_dir_all(&snippets).unwrap();
    std::fs::write(
        snippets.join("js.json"),
        r#"{
            "Event handler": {
                "prefix": "dcon",
                "body": ["client.on('${1:ready}', (${2:client}) => {", "\tconsole.log(`${1} as ${2}`);$0", "});"],
                "description": "discord.js event"
            }
        }"#,
    )
    .unwrap();
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bot.js");
    std::fs::write(&file, "").unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().any(|(_, on)| *on)));
    cx.run_until_parked();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));

    // Typing the prefix offers the snippet; Enter inserts it with the first placeholder selected.
    cx.simulate_input("dc");
    assert_eq!(editor.read_with(cx, |e, _| e.completion_labels_for_test()), ["dcon"]);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&editor, cx), "client.on('ready', (client) => {\n    console.log(`ready as client`);\n});");
    assert_eq!(selection(&editor, cx), 11..16, "the first placeholder is selected");
    assert!(editor.read_with(cx, |e, _| e.snippet_active_for_test()));

    // Typing replaces it, and its mirror follows; Tab moves to the next placeholder.
    cx.simulate_input("messageCreate");
    assert!(text(&editor, cx).contains("console.log(`messageCreate as client`)"), "{}", text(&editor, cx));
    cx.simulate_keystrokes("tab");
    cx.simulate_input("msg");
    assert_eq!(
        text(&editor, cx),
        "client.on('messageCreate', (msg) => {\n    console.log(`messageCreate as msg`);\n});"
    );
    // Shift+Tab goes back; Tab twice reaches the end ($0) and the snippet is done.
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(selection(&editor, cx), 11..24);
    cx.simulate_keystrokes("tab tab");
    assert!(!editor.read_with(cx, |e, _| e.snippet_active_for_test()));
    let end = "client.on('messageCreate', (msg) => {\n    console.log(`messageCreate as msg`);".chars().count();
    assert_eq!(selection(&editor, cx), end..end);
    // Tab indents normally again.
    cx.simulate_keystrokes("tab");
    assert!(text(&editor, cx).contains("msg`);    \n"), "{}", text(&editor, cx));
}

/// Every snippet file in the plugins repo loads and parses: placeholders become tab stops and none
/// is left unparsed. Needs EMBER_TEST_PLUGINS_REPO.
#[test]
#[ignore]
fn real_plugin_snippet_files_parse() {
    let repo = std::path::PathBuf::from(std::env::var("EMBER_TEST_PLUGINS_REPO").expect("set EMBER_TEST_PLUGINS_REPO"));
    let mut checked = 0;
    for entry in std::fs::read_dir(repo.join("plugins")).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(text) = std::fs::read_to_string(dir.join("plugin.toml")) else { continue };
        let manifest = ember_plugin_host::Manifest::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        for spec in &manifest.snippets {
            let file = std::fs::read_to_string(dir.join(&spec.path)).unwrap();
            let defs = crate::editor::snippet::load_snippet_file(&file).unwrap();
            assert!(!defs.is_empty(), "{}", spec.path);
            for d in defs {
                let body = crate::editor::snippet::adapt_body(&d.body, "", "    ");
                let s = crate::editor::snippet::parse(&body, &Default::default());
                // A placeholder left unparsed (template literals like `${x}` are fine).
                let unparsed =
                    s.text.match_indices("${").any(|(i, _)| s.text[i + 2..].starts_with(|c: char| c.is_ascii_digit()));
                assert!(!unparsed, "{} `{}`: unparsed placeholder in {:?}", spec.path, d.prefix, s.text);
                assert!(!s.stops.is_empty() || d.body.contains('$'), "{} `{}` has no tab stops", spec.path, d.prefix);
                checked += 1;
            }
        }
    }
    eprintln!("{checked} snippets parsed");
    assert!(checked > 0);
}

/// The Node.js plugin (built plugin.wasm) on a real project with node_modules. Needs
/// EMBER_TEST_PLUGINS_REPO and EMBER_TEST_JS_DEMO (a package.json with a "prettier" devDependency, installed).
#[gpui::test]
#[ignore]
fn real_nodejs_plugin_hover_and_definition(cx: &mut TestAppContext) {
    let env = |k: &str| std::path::PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("set {k}")));
    let (repo, demo) = (env("EMBER_TEST_PLUGINS_REPO"), env("EMBER_TEST_JS_DEMO"));
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    let dir = plugins.path().join("ember.nodejs");
    std::fs::create_dir_all(dir.join("snippets")).unwrap();
    for f in ["plugin.toml", "plugin.wasm", "snippets/node.json"] {
        std::fs::copy(repo.join("plugins/nodejs").join(f), dir.join(f)).unwrap();
    }
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().any(|(_, on)| *on)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(demo.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(demo.join("package.json"), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    let at = editor.read_with(cx, |e, _| e.state.buffer.text().find("prettier").unwrap() + 2);
    cx.update(|_, cx| editor.update(cx, |_, cx| cx.emit(crate::editor::EditorEvent::Hover(at))));
    wait_until(cx, |cx| {
        editor.read_with(cx, |e, _| e.hover_text_for_test()).is_some_and(|t| t.contains("installed (wants"))
    });
    let hover = editor.read_with(cx, |e, _| e.hover_text_for_test().unwrap());
    eprintln!("hover:\n{hover}");
    assert!(hover.starts_with("prettier 3."), "{hover}");

    // F12 opens the dependency's own package.json.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.update(|_, cx| editor.update(cx, |e, cx| e.reveal_range(at..at, cx)));
    cx.simulate_keystrokes("f12");
    let target = demo.join("node_modules").join("prettier").join("package.json");
    wait_until(cx, |cx| {
        ws.read_with(cx, |ws, cx| ws.active_editor_for_test().and_then(|e| e.read(cx).path().map(|p| p.to_path_buf())))
            == Some(target.clone())
    });

    // The plugin's snippets are offered in JavaScript files.
    let js = demo.join("snippet-check.js");
    std::fs::write(&js, "").unwrap();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(js.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_input("expre");
    let labels = editor.read_with(cx, |e, _| e.completion_labels_for_test());
    std::fs::remove_file(&js).ok();
    assert_eq!(labels, ["express"]);
}

/// Go to Symbol with the real rust-analyzer. Needs EMBER_TEST_RS_DEMO (a small Cargo project whose
/// src/main.rs has `struct Job`, `impl Job { fn run }` and `fn main`) and rust-analyzer on PATH.
#[gpui::test]
#[ignore]
fn real_rust_analyzer_symbols(cx: &mut TestAppContext) {
    let demo = std::path::PathBuf::from(std::env::var("EMBER_TEST_RS_DEMO").expect("set EMBER_TEST_RS_DEMO"));
    init(cx);
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(crate::lsp::real_launcher()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(demo.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(demo.join("src").join("main.rs"), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    // Ask until the server has started and answers.
    let mut labels = Vec::new();
    for _ in 0..120 {
        cx.simulate_keystrokes("ctrl-shift-o");
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Some(p) = ws.read_with(cx, |ws, _| ws.palette_for_test()) {
            labels = p.read_with(cx, |p, _| p.labels_for_test());
            if labels.iter().any(|l| l.trim() == "run") {
                break;
            }
            cx.simulate_keystrokes("escape");
        }
    }
    eprintln!("symbols: {labels:?}");
    assert!(labels.iter().any(|l| l == "Job"), "{labels:?}");
    assert!(
        labels.iter().any(|l| l.trim() == "run" && l.starts_with("    ")),
        "methods nest under their impl: {labels:?}"
    );
    assert!(labels.iter().any(|l| l == "main"), "{labels:?}");
}

#[gpui::test]
fn dragging_the_divider_resizes_editor_groups(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let (_ws, _left, _dir, cx) = workspace_with_file("one\n", cx);
    cx.simulate_keystrokes("ctrl-\\");
    cx.run_until_parked();
    let width = |cx: &mut VisualTestContext, g: usize| {
        cx.debug_bounds(if g == 0 { "editor-group-0" } else { "editor-group-1" }).unwrap().size.width
    };
    let (w0, w1) = (width(cx, 0), width(cx, 1));
    assert!((w0 - w1).abs() < px(2.), "equal at first: {w0:?} {w1:?}");

    // Drag the divider 150 px to the left.
    let divider = cx.debug_bounds("group-divider-1").expect("a divider between the groups");
    let start = divider.center();
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(start.x - px(150.), start.y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(start.x - px(150.), start.y), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let (n0, n1) = (width(cx, 0), width(cx, 1));
    assert!((n0 - (w0 - px(150.))).abs() < px(3.), "left group shrank: {n0:?}");
    assert!((n1 - (w1 + px(150.))).abs() < px(3.), "right group grew: {n1:?}");

    // Groups keep a minimum width however far it is dragged.
    let divider = cx.debug_bounds("group-divider-1").unwrap();
    cx.simulate_mouse_down(divider.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(px(0.), divider.center().y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(px(0.), divider.center().y), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(width(cx, 0) >= px(119.), "{:?}", width(cx, 0));

    // A double-click evens them out again.
    let divider = cx.debug_bounds("group-divider-1").unwrap();
    cx.simulate_click(divider.center(), Modifiers::none());
    cx.simulate_event(gpui::MouseDownEvent {
        position: divider.center(),
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(divider.center(), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!((width(cx, 0) - width(cx, 1)).abs() < px(2.));
}

#[gpui::test]
fn splitting_down_stacks_groups_and_the_divider_resizes_them(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, point, px};
    let (ws, _editor, _dir, cx) = workspace_with_file("one\n", cx);
    let path = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx)).0[0][0].clone();
    // Right, then down in the right column: [one] | [one / one].
    cx.simulate_keystrokes("ctrl-\\");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-k ctrl-\\");
    cx.run_until_parked();
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups, vec![vec![path.clone()]; 3]);
    assert_eq!(focused, 2, "the new lower group has focus");
    let b = |cx: &mut VisualTestContext, s: &'static str| cx.debug_bounds(s).unwrap_or_else(|| panic!("{s}"));
    let (left, upper, lower) = (b(cx, "editor-group-0"), b(cx, "editor-group-1"), b(cx, "editor-group-2"));
    assert!((upper.size.width - left.size.width).abs() < px(2.), "the right column keeps its half");
    assert!((upper.left() - lower.left()).abs() < px(1.), "stacked in one column");
    assert!(lower.top() > upper.top() + px(50.), "{upper:?} {lower:?}");
    assert!((upper.size.height - lower.size.height).abs() < px(3.), "equal heights at first");
    assert!(cx.debug_bounds("group-row-divider-1").is_none(), "no divider above a column's top group");

    // Dragging the divider between them moves only that boundary.
    let divider = b(cx, "group-row-divider-2");
    let start = divider.center();
    let to = point(start.x, start.y - px(60.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let (upper2, lower2) = (b(cx, "editor-group-1"), b(cx, "editor-group-2"));
    assert!((upper2.size.height - (upper.size.height - px(60.))).abs() < px(3.), "{upper2:?}");
    assert!((lower2.size.height - (lower.size.height + px(60.))).abs() < px(3.), "{lower2:?}");
    assert!((b(cx, "editor-group-0").size.height - left.size.height).abs() < px(1.), "other column untouched");

    // Groups keep a minimum height however far it is dragged.
    let divider = b(cx, "group-row-divider-2");
    cx.simulate_mouse_down(divider.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(divider.center().x, px(0.)), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(divider.center().x, px(0.)), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(b(cx, "editor-group-1").size.height >= px(79.), "{:?}", b(cx, "editor-group-1"));

    // Closing the lower tab removes its group; the upper one fills the column again.
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    let (groups, _) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!(groups.len(), 2);
    assert!((b(cx, "editor-group-1").size.height - left.size.height).abs() < px(2.));

    // Moving a tab to the next group from the last column opens a new column, not a row.
    cx.simulate_keystrokes("ctrl-k ctrl-\\");
    cx.run_until_parked();
    let left_before = b(cx, "editor-group-0").size.width;
    cx.simulate_keystrokes("ctrl-alt-right");
    cx.run_until_parked();
    let (groups, focused) = ws.read_with(cx, |ws, cx| ws.groups_for_test(cx));
    assert_eq!((groups.len(), focused), (3, 2));
    let (g1, g2) = (b(cx, "editor-group-1"), b(cx, "editor-group-2"));
    assert!(g2.left() > g1.left() + px(50.), "a new column to the right: {g1:?} {g2:?}");
    assert!(b(cx, "editor-group-0").size.width < left_before, "three columns share the width");
}

#[gpui::test]
fn closing_a_split_lets_the_remaining_group_fill_the_width(cx: &mut TestAppContext) {
    use gpui::px;
    let (_ws, _editor, _dir, cx) = workspace_with_file("one\n", cx);
    let full = cx.debug_bounds("editor-group-0").unwrap().size.width;
    cx.simulate_keystrokes("ctrl-\\");
    cx.run_until_parked();
    assert!(cx.debug_bounds("editor-group-0").unwrap().size.width < full - px(100.));
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(cx.debug_bounds("editor-group-1").is_none());
    let w = cx.debug_bounds("editor-group-0").unwrap().size.width;
    assert!((w - full).abs() < px(2.), "{w:?} of {full:?}");
}

/// The Rust & Cargo plugin (built plugin.wasm): hover in a workspace member's Cargo.toml finds the
/// version in the workspace's Cargo.lock, and Cargo: Check runs cargo. Needs EMBER_TEST_PLUGINS_REPO,
/// EMBER_TEST_RUST_REPO (a Cargo workspace whose crates/ember-ui/Cargo.toml has `ropey`) and
/// EMBER_TEST_RS_DEMO (a project whose src/main.rs has a type error), and cargo on PATH.
#[gpui::test]
#[ignore]
fn real_rust_cargo_plugin(cx: &mut TestAppContext) {
    let env = |k: &str| std::path::PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("set {k}")));
    let (repo, rust_repo, rs_demo) =
        (env("EMBER_TEST_PLUGINS_REPO"), env("EMBER_TEST_RUST_REPO"), env("EMBER_TEST_RS_DEMO"));
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    let dir = plugins.path().join("ember.rust-cargo");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["plugin.toml", "plugin.wasm"] {
        std::fs::copy(repo.join("plugins/rust-cargo").join(f), dir.join(f)).unwrap();
    }
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().any(|(_, on)| *on)));

    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(rust_repo.clone(), window, cx)));
    let manifest = rust_repo.join("crates").join("ember-ui").join("Cargo.toml");
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(manifest.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    let at = editor.read_with(cx, |e, _| e.state.buffer.text().find("ropey").unwrap() + 1);
    cx.update(|_, cx| editor.update(cx, |_, cx| cx.emit(crate::editor::EditorEvent::Hover(at))));
    wait_until(cx, |cx| editor.read_with(cx, |e, _| e.hover_text_for_test()).is_some_and(|t| t.contains("locked")));
    let hover = editor.read_with(cx, |e, _| e.hover_text_for_test().unwrap());
    eprintln!("hover:\n{hover}");
    assert!(hover.starts_with("ropey 1.") && hover.contains("docs.rs/ropey/"), "{hover}");

    // Cargo: Check in a project with a type error shows rustc's error in the terminal.
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(rs_demo.clone(), window, cx)));
    cx.run_until_parked();
    cx.update(|_, cx| store.update(cx, |s, cx| s.run_command("ember.rust-cargo".into(), "check".into(), cx)));
    wait_until_for(cx, 30, |cx| ws.read_with(cx, |ws, _| ws.terminal_for_test()).is_some());
    let panel = ws.read_with(cx, |ws, _| ws.terminal_for_test()).unwrap();
    wait_until_for(cx, 300, |cx| {
        panel
            .read_with(cx, |p, _| p.active_view())
            .is_some_and(|v| v.read_with(cx, |v, _| v.screen_for_test()).contains("E0308"))
    });
    let view = panel.read_with(cx, |p, _| p.active_view()).unwrap();
    eprintln!("terminal:\n{}", view.read_with(cx, |v, _| v.screen_for_test()).trim());
}

/// The CMake plugin (built plugin.wasm) configures, builds and runs a real C++ project. Needs
/// EMBER_TEST_PLUGINS_REPO, EMBER_TEST_CPP_DEMO (CMakeLists.txt with one add_executable printing
/// "hello from cmake"), cmake and a C++ compiler.
#[gpui::test]
#[ignore]
fn real_cmake_plugin(cx: &mut TestAppContext) {
    let env = |k: &str| std::path::PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("set {k}")));
    let (repo, demo) = (env("EMBER_TEST_PLUGINS_REPO"), env("EMBER_TEST_CPP_DEMO"));
    std::fs::remove_dir_all(demo.join("build")).ok();
    init(cx);
    let plugins = tempfile::tempdir().unwrap();
    let dir = plugins.path().join("ember.cmake");
    std::fs::create_dir_all(dir.join("snippets")).unwrap();
    for f in ["plugin.toml", "plugin.wasm", "snippets/cmake.json"] {
        std::fs::copy(repo.join("plugins/cmake").join(f), dir.join(f)).unwrap();
    }
    crate::workspace::TEST_PLUGINS_DIR.with(|d| *d.borrow_mut() = Some(plugins.path().to_path_buf()));
    let (ws, cx) = cx.add_window_view(Workspace::new);
    wait_until(cx, |cx| cx.has_pending_prompt());
    cx.simulate_prompt_answer("Allow");
    let store = ws.read_with(cx, |ws, _| ws.plugins_for_test());
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.installed_plugins().iter().any(|(_, on)| *on)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(demo.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(demo.join("CMakeLists.txt"), window, cx)));
    cx.run_until_parked();
    wait_until(cx, |cx| store.read_with(cx, |s, _| s.statuses()).contains(&"CMake: Debug".to_string()));

    let screen = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| ws.terminal_for_test())
            .and_then(|p| p.read_with(cx, |p, _| p.active_view()))
            .map(|v| v.read_with(cx, |v, _| v.screen_for_test()))
            .unwrap_or_default()
    };
    cx.update(|_, cx| store.update(cx, |s, cx| s.run_command("ember.cmake".into(), "configure".into(), cx)));
    wait_until_for(cx, 300, |cx| screen(cx).contains("Build files have been written"));
    cx.update(|_, cx| store.update(cx, |s, cx| s.run_command("ember.cmake".into(), "run".into(), cx)));
    wait_until_for(cx, 300, |cx| screen(cx).contains("hello from cmake"));
    eprintln!("terminal:\n{}", screen(cx).trim());
}

/// A stand-in Claude Code speaking the stream-json protocol (shapes taken from the real CLI):
/// the first message asks to Write a file, the second to run a command. It logs what it receives.
fn fake_claude(
    log: std::sync::Arc<std::sync::Mutex<Vec<ember_lsp::serde_json::Value>>>,
) -> crate::claude_panel::Launcher {
    use ember_lsp::serde_json::{Value, json};
    use std::io::{BufRead, Write};
    std::sync::Arc::new(move |_cwd, args| {
        let (client_read, mut server_write) = std::io::pipe()?;
        let (server_read, client_write) = std::io::pipe()?;
        let log = log.clone();
        log.lock().unwrap().push(json!({"args": args}));
        std::thread::spawn(move || {
            let send = |w: &mut std::io::PipeWriter, v: Value| {
                writeln!(w, "{v}").unwrap();
                w.flush().unwrap();
            };
            let mut turn = 0;
            for line in std::io::BufReader::new(server_read).lines().map_while(Result::ok) {
                let msg: Value = ember_lsp::serde_json::from_str(&line).unwrap();
                log.lock().unwrap().push(msg.clone());
                match msg["type"].as_str() {
                    Some("user") => {
                        turn += 1;
                        if turn == 1 {
                            send(
                                &mut server_write,
                                json!({"type": "system", "subtype": "init", "session_id": "s-1", "model": "claude-test"}),
                            );
                            send(
                                &mut server_write,
                                json!({"type": "assistant", "message": {"content": [
                                {"type": "text", "text": "I'll write the note."},
                                {"type": "tool_use", "id": "t1", "name": "Write", "input": {"file_path": "note.txt", "content": "hello\nworld"}}]}}),
                            );
                            send(
                                &mut server_write,
                                json!({"type": "control_request", "request_id": "r1", "request": {
                                "subtype": "can_use_tool", "tool_name": "Write", "input": {"file_path": "note.txt", "content": "hello\nworld"},
                                "description": "note.txt", "tool_use_id": "t1",
                                "permission_suggestions": [{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]}}),
                            );
                        } else {
                            send(
                                &mut server_write,
                                json!({"type": "assistant", "message": {"content": [
                                {"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "rm -rf build"}}]}}),
                            );
                            send(
                                &mut server_write,
                                json!({"type": "control_request", "request_id": "r2", "request": {
                                "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "rm -rf build"}, "description": "Delete build", "tool_use_id": "t2"}}),
                            );
                        }
                    }
                    Some("control_response") => {
                        let allowed = msg["response"]["response"]["behavior"] == "allow";
                        let (id, ok) =
                            if msg["response"]["request_id"] == "r1" { ("t1", "File created") } else { ("t2", "ran") };
                        let content = if allowed { ok.to_string() } else { "The user denied this.".to_string() };
                        send(
                            &mut server_write,
                            json!({"type": "user", "message": {"content": [
                            {"type": "tool_result", "tool_use_id": id, "content": content, "is_error": !allowed}]}}),
                        );
                        send(
                            &mut server_write,
                            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": if allowed { "Created note.txt." } else { "OK, I won't." }}]}}),
                        );
                        send(
                            &mut server_write,
                            json!({"type": "result", "subtype": "success", "is_error": false, "result": "", "duration_ms": 1500}),
                        );
                    }
                    _ => {}
                }
            }
        });
        Ok(crate::claude_panel::Transport {
            writer: Box::new(client_write),
            reader: Box::new(std::io::BufReader::new(client_read)),
            stderr: None,
            child: None,
        })
    })
}

#[gpui::test]
fn claude_panel_conversation_with_permissions(cx: &mut TestAppContext) {
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    crate::claude_panel::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_claude(log.clone())));
    let (ws, _editor, _dir, cx) = workspace_with_file("fn main() {}\n", cx);
    let root = _dir.path().to_path_buf();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(root.join("notes.txt"), window, cx)));
    cx.run_until_parked();
    let panel = ws.read_with(cx, |ws, _| ws.claude_for_test());

    // Alt+Y shows the panel with the message box focused; Enter sends.
    cx.simulate_keystrokes("alt-y");
    assert!(ws.read_with(cx, |ws, _| ws.chat_visible_for_test()));
    cx.run_until_parked();
    let chat = cx.debug_bounds("chat-panel").expect("chat panel drawn");
    let editors = cx.debug_bounds("editor-group-0").expect("editors drawn");
    assert!(chat.left() >= editors.right(), "the chat is on the right of the editors");
    cx.simulate_input("write a note");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| p.transcript_for_test().iter().any(|l| l.starts_with("ask:"))));
    assert_eq!(
        panel.read_with(cx, |p, _| p.transcript_for_test()),
        ["you: write a note", "claude: I'll write the note.", "tool: Write note.txt", "ask: Write None"]
    );
    let sent = log.lock().unwrap().clone();
    let args: Vec<String> = ember_lsp::serde_json::from_value(sent[0]["args"].clone()).unwrap();
    assert!(args.windows(2).any(|w| w == ["--permission-prompt-tool", "stdio"]), "{args:?}");
    let message = sent[1]["message"]["content"][0]["text"].as_str().unwrap().to_string();
    assert_eq!(message, "write a note\n\n(The user has `notes.txt` open in the editor.)");

    // Allow: the tool runs and the turn ends.
    cx.update(|_, cx| panel.update(cx, |p, cx| p.answer_for_test(3, true, cx)));
    wait_until(cx, |cx| !panel.read_with(cx, |p, _| p.running_for_test()));
    assert_eq!(
        panel.read_with(cx, |p, _| p.transcript_for_test())[2..],
        ["tool: Write note.txt -> File created", "ask: Write Some(Allowed)", "claude: Created note.txt.", "done"]
    );
    let reply = log.lock().unwrap().iter().find(|m| m["type"] == "control_response").cloned().unwrap();
    assert_eq!(reply["response"]["response"]["behavior"], "allow");
    assert_eq!(reply["response"]["response"]["updatedInput"]["content"], "hello\nworld");

    // The same process takes the next message; Deny tells Claude no.
    cx.update(|window, cx| panel.update(cx, |p, cx| p.focus_input(window, cx)));
    cx.simulate_input("clean the build");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| p.transcript_for_test().last().unwrap().starts_with("ask: Bash")));
    let ix = panel.read_with(cx, |p, _| p.transcript_for_test().len() - 1);
    cx.update(|_, cx| panel.update(cx, |p, cx| p.answer_for_test(ix, false, cx)));
    wait_until(cx, |cx| !panel.read_with(cx, |p, _| p.running_for_test()));
    let tail = panel.read_with(cx, |p, _| p.transcript_for_test());
    assert!(tail.contains(&"tool: Bash: rm -rf build -> error: The user denied this.".to_string()), "{tail:?}");
    assert!(tail.contains(&"claude: OK, I won't.".to_string()));
    assert_eq!(
        log.lock().unwrap().iter().filter(|m| m.get("args").is_some()).count(),
        1,
        "one process for the conversation"
    );
}

/// The Claude panel with the real Claude Code (signed in): asks it to create a file, allows the
/// write when asked, and checks the file. Needs EMBER_TEST_CLAUDE_DIR (an empty scratch folder);
/// uses the user's Claude plan, so it never runs by default.
#[gpui::test]
#[ignore]
fn real_claude_panel_session(cx: &mut TestAppContext) {
    let dir = std::path::PathBuf::from(std::env::var("EMBER_TEST_CLAUDE_DIR").expect("set EMBER_TEST_CLAUDE_DIR"));
    std::fs::remove_file(dir.join("from-ember.txt")).ok();
    init(cx);
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(dir.clone(), window, cx)));
    cx.run_until_parked();
    let panel = ws.read_with(cx, |ws, _| ws.claude_for_test());
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.simulate_keystrokes("alt-y");
    cx.simulate_input("Create a file named from-ember.txt containing exactly: made in Ember. Then reply done.");
    cx.simulate_keystrokes("enter");
    let transcript = |cx: &mut VisualTestContext| panel.read_with(cx, |p, _| p.transcript_for_test());
    wait_until_for(cx, 240, |cx| transcript(cx).iter().any(|l| l.starts_with("ask: Write") || l.starts_with("done")));
    let ix = transcript(cx).iter().position(|l| l == "ask: Write None").expect("Claude asked before writing");
    cx.update(|_, cx| panel.update(cx, |p, cx| p.answer_for_test(ix, true, cx)));
    wait_until_for(cx, 240, |cx| !panel.read_with(cx, |p, _| p.running_for_test()));
    eprintln!("transcript:\n{}", transcript(cx).join("\n"));
    let written = std::fs::read_to_string(dir.join("from-ember.txt")).unwrap();
    assert!(written.contains("made in Ember"), "{written:?}");
    assert_eq!(transcript(cx).iter().filter(|l| l.starts_with("done")).count(), 1, "one end per turn");
}

#[gpui::test]
fn every_vscode_command_maps_to_a_real_action(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        for name in ember_settings::vscode_keys::ember_actions() {
            assert!(cx.build_action(name, None).is_ok(), "{name} is not an Ember Code action");
        }
    });
}

#[gpui::test]
fn importing_vscode_keybindings_asks_then_rebinds(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("keybindings.json");
    let target = dir.path().join("keybindings.toml");
    std::fs::write(
        &source,
        r#"[
            { "key": "ctrl+e", "command": "workbench.action.quickOpen" },
            { "key": "ctrl+p", "command": "-workbench.action.quickOpen" },
            { "key": "ctrl+shift+l", "command": "gitlens.toggleFileBlame" }
        ]"#,
    )
    .unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);

    cx.update(|window, cx| {
        ws.update(cx, |ws, cx| ws.import_vscode_keybindings(source.clone(), Some(target.clone()), window, cx))
    });
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Import");
    cx.run_until_parked();
    let keys = cx.update(|_, cx| crate::keymap::keys_for(&crate::actions::QuickOpen, cx));
    assert_eq!(keys.as_deref(), Some("ctrl-e"), "the imported shortcut is live");
    let saved = ember_settings::keybindings::load(&target).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!((saved[0].command.as_str(), saved[0].keys.as_str()), ("workspace::QuickOpen", "ctrl-e"));
    let notices = ws.read_with(cx, |ws, _| ws.notices_for_test());
    assert!(notices.iter().any(|n| n.contains("1 commands") && n.contains("1 left out")), "{notices:?}");
}

#[gpui::test]
fn inlay_hints_are_drawn_inside_the_text_and_follow_edits(cx: &mut TestAppContext) {
    init(cx);
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_language_server()));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(&file, "fn main() {}\nfn helper() {}\n").unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    let hints = |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.inlay_hints_for_test().to_vec());

    // The hint arrives once the server is ready (after a refresh and a retry) and is
    // drawn in the row's text.
    wait_until(cx, |cx| {
        cx.executor().advance_clock(std::time::Duration::from_millis(600));
        !hints(cx).is_empty()
    });
    assert_eq!(hints(cx), [crate::editor::InlayHint { pos: 24, label: " -> ()".into() }]);
    cx.run_until_parked();
    let rows = editor.read_with(cx, |e, _| e.row_texts_for_test());
    assert_eq!(rows[1], "fn helper() -> () {}");
    // The cursor after `)` is drawn past the hint; before it, where the text is.
    let x = |pos: usize, cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.point_for_test(pos).unwrap().x);
    let char_w = x(14, cx) - x(13, cx);
    assert!(x(24, cx) - x(23, cx) > char_w * 6., "the hint takes room");

    // Typing earlier on the line moves the hint with the text right away.
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.update(|_, cx| editor.update(cx, |e, cx| e.reveal_range(16..16, cx)));
    cx.simulate_input("ab");
    assert_eq!(hints(cx)[0].pos, 26);
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |e, _| e.row_texts_for_test())[1], "fn abhelper() -> () {}");

    // Switched off, hints are not drawn.
    cx.update(|_, cx| {
        gpui::BorrowAppContext::update_global::<SettingsState, _>(cx, |s, _| s.0.editor.inlay_hints = false)
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |e, _| e.row_texts_for_test())[1], "fn abhelper() {}");
}

#[gpui::test]
fn merge_conflicts_resolve_from_inline_actions_and_commands(cx: &mut TestAppContext) {
    use crate::editor::{AcceptBothChanges, AcceptCurrentChange, AcceptIncomingChange, NextConflict, PreviousConflict};
    use ember_git::Resolution;
    use gpui::{Modifiers, MouseButton};
    let original = "top\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nmiddle\n<<<<<<< HEAD\na\n||||||| base\nold\n=======\nb\n>>>>>>> other\nend";
    let (editor, cx) = editor_window(original, cx);
    let line = |cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| e.state.buffer.char_to_line(e.state.selections().primary().head))
    };
    cx.run_until_parked();
    // Three actions after each `<<<<<<<` line.
    let lenses = editor.read_with(cx, |e, _| e.lenses_for_test());
    assert_eq!(
        lenses.iter().map(|l| (l.1, l.2)).collect::<Vec<_>>(),
        [
            (0, Resolution::Current),
            (0, Resolution::Incoming),
            (0, Resolution::Both),
            (1, Resolution::Current),
            (1, Resolution::Incoming),
            (1, Resolution::Both),
        ]
    );

    // A command keeps one side of the conflict below the cursor; undo restores it.
    cx.dispatch_action(AcceptIncomingChange);
    assert_eq!(
        text(&editor, cx),
        "top\ntheirs\nmiddle\n<<<<<<< HEAD\na\n||||||| base\nold\n=======\nb\n>>>>>>> other\nend"
    );
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&editor, cx), original);

    // Next / Previous Conflict, wrapping around.
    cx.simulate_keystrokes("ctrl-home");
    cx.dispatch_action(NextConflict);
    assert_eq!(line(cx), 1);
    cx.dispatch_action(NextConflict);
    assert_eq!(line(cx), 7);
    cx.dispatch_action(NextConflict);
    assert_eq!(line(cx), 1, "wraps to the first");
    cx.dispatch_action(PreviousConflict);
    assert_eq!(line(cx), 7, "and back to the last");

    // Clicking "Accept Both Changes" on the second conflict: ours then theirs, no base.
    cx.run_until_parked();
    let lenses = editor.read_with(cx, |e, _| e.lenses_for_test());
    let both = lenses.iter().find(|l| l.1 == 1 && l.2 == Resolution::Both).unwrap().0.center();
    cx.simulate_mouse_down(both, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(both, MouseButton::Left, Modifiers::none());
    assert_eq!(text(&editor, cx), "top\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nmiddle\na\nb\nend");

    // With the cursor inside the first conflict, Accept Current keeps ours.
    cx.simulate_keystrokes("ctrl-home down down");
    cx.dispatch_action(AcceptCurrentChange);
    assert_eq!(text(&editor, cx), "top\nours\nmiddle\na\nb\nend");
    cx.run_until_parked();
    assert!(editor.read_with(cx, |e, _| e.lenses_for_test()).is_empty(), "no conflicts left");
    cx.dispatch_action(AcceptBothChanges);
    assert_eq!(text(&editor, cx), "top\nours\nmiddle\na\nb\nend", "nothing to do");
}

#[gpui::test]
fn merge_conflict_at_the_end_of_the_file(cx: &mut TestAppContext) {
    // The end marker is the last line, with no newline after it.
    let (editor, cx) = editor_window("x\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature", cx);
    cx.dispatch_action(crate::editor::AcceptIncomingChange);
    assert_eq!(text(&editor, cx), "x\ntheirs");
}

#[gpui::test]
fn git_file_history_lists_commits_and_opens_their_changes(cx: &mut TestAppContext) {
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path())
        .map(|p| {
            let s = p.to_string_lossy().to_string();
            std::path::PathBuf::from(s.strip_prefix(r"\?\").unwrap_or(&s))
        })
        .unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.name", "Ember Test"]);
    git(&root, &["config", "user.email", "test@example.invalid"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    let file = root.join("a.txt");
    std::fs::write(&file, "one\ntwo\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "First lines"]);
    std::fs::write(&file, "one\nTWO\nthree\n").unwrap();
    git(&root, &["commit", "-q", "-am", "Shout and add"]);
    let older = git(&root, &["rev-parse", "--short", "HEAD~1"]).trim().to_string();

    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| window.focus(&ws.focus_handle(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();

    // The commits that changed the file, newest first, from the palette.
    cx.dispatch_action(actions::GitFileHistory);
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some());
    let palette = ws.read_with(cx, |ws, _| ws.palette_for_test().unwrap());
    assert_eq!(palette.read_with(cx, |p, _| p.labels_for_test()), ["Shout and add", "First lines"]);

    // Choosing the older one shows what it changed: the whole file, added.
    cx.simulate_keystrokes("down enter");
    wait_until(cx, |cx| {
        ws.read_with(cx, |ws, _| ws.active_editor_for_test())
            .is_some_and(|e| e.read_with(cx, |e, _| e.title()) == format!("a.txt ({older})"))
    });
    let diff = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    use ember_git::RowKind::*;
    assert_eq!(diff.read_with(cx, |e, _| e.diff_kinds_for_test()), Some(vec![Added, Added]));
    assert_eq!(text(&diff, cx), "one\ntwo");

    // The newer one: the changed line and the added one.
    cx.dispatch_action(actions::GitFileHistory);
    wait_until(cx, |cx| ws.read_with(cx, |ws, _| ws.palette_for_test()).is_some());
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| {
        ws.read_with(cx, |ws, _| ws.active_editor_for_test())
            .is_some_and(|e| e.read_with(cx, |e, _| e.diff_kinds_for_test()) == Some(vec![Same, Removed, Added, Added]))
    });
}

#[gpui::test]
fn multiline_input_moves_between_lines_and_keeps_pasted_newlines(cx: &mut TestAppContext) {
    init(cx);
    // In a 400 px wide box, as in a panel (on its own it would be 0 px wide).
    struct Holder(Entity<crate::input::TextInput>);
    impl gpui::Render for Holder {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            use gpui::{ParentElement, Styled};
            gpui::div().w(gpui::px(400.)).child(self.0.clone())
        }
    }
    let (holder, cx) = cx
        .add_window_view(|_, cx| Holder(gpui::AppContext::new(cx, |cx| crate::input::TextInput::multiline("", 5, cx))));
    let input = holder.read_with(cx, |h, _| h.0.clone());
    cx.update(|window, cx| window.focus(&input.focus_handle(cx)));
    cx.simulate_input("one");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("two");
    // Up then Home: the start of the first line; Up again on the first row: the very start.
    cx.simulate_keystrokes("up home");
    cx.simulate_input(">");
    cx.simulate_keystrokes("up");
    assert_eq!(input.read_with(cx, |i, _| i.selection_for_test()), (0..0, false));
    // Ctrl+End, then a paste with Windows line endings keeps its lines (as \n).
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("a\r\nb".into()));
    cx.simulate_keystrokes("ctrl-end ctrl-v");
    assert_eq!(input.read_with(cx, |i, _| i.text().to_string()), ">one\ntwoa\nb");
    // Shift+Up selects back to the line above.
    cx.simulate_keystrokes("shift-up shift-home");
    let (sel, reversed) = input.read_with(cx, |i, _| i.selection_for_test());
    assert_eq!((sel.end, reversed), (11, true));
    assert_eq!(&">one\ntwoa\nb"[sel.start..], "twoa\nb");

    // A line longer than the box wraps: Down from its start goes to the
    // second row of the same line, not past it.
    let long = "word ".repeat(30);
    cx.update(|_, cx| input.update(cx, |i, cx| i.set_text(&long, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-home down");
    let (sel, _) = input.read_with(cx, |i, _| i.selection_for_test());
    assert!(sel.is_empty() && sel.start > 20 && sel.start < 80, "{sel:?}");
    cx.simulate_keystrokes("up");
    assert_eq!(input.read_with(cx, |i, _| i.selection_for_test()).0, 0..0);
}

#[gpui::test]
fn lsp_settings_change_disable_and_add_servers(cx: &mut TestAppContext) {
    use ember_lsp::serde_json::json;
    init(cx);
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let launches = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String, Vec<String>)>::new()));
    let inner = named_language_servers(log.clone());
    let recorded = launches.clone();
    let launcher: crate::lsp::Launcher = std::sync::Arc::new(move |config, root, on_event| {
        recorded.lock().unwrap().push((config.name.clone(), config.command.clone(), config.args.clone()));
        inner(config, root, on_event)
    });
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(launcher));
    let set_lsp = |cx: &mut VisualTestContext, toml_text: &str| {
        let table: std::collections::BTreeMap<String, ember_settings::LspServerSettings> =
            toml::from_str(toml_text).unwrap();
        cx.update(|_, cx| gpui::BorrowAppContext::update_global::<SettingsState, _>(cx, |s, _| s.0.lsp = table));
        cx.run_until_parked();
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    std::fs::create_dir(&root).unwrap();
    let file = root.join("main.rs");
    std::fs::write(
        &file,
        "fn main() {}
",
    )
    .unwrap();
    let (ws, cx) = cx.add_window_view(Workspace::new);

    // (Opening a folder reads its settings, so they are set after.)
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    cx.run_until_parked();
    // The built-in rust-analyzer with other arguments, settings and startup options.
    set_lsp(
        cx,
        r#"
        [rust-analyzer]
        args = ["--log", "x"]
        initialization_options = { cargo = { features = "all" } }
        settings = { rust-analyzer = { checkOnSave = false } }
        "#,
    );
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    cx.run_until_parked();
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());
    let messages = |cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| e.diagnostics_for_test().iter().map(|d| d.message.clone()).collect::<Vec<_>>())
    };
    let logged = |key: &str| log.lock().unwrap().iter().find(|(n, _)| n == key).map(|(_, v)| v.clone());
    wait_until(cx, |cx| messages(cx) == ["rust-analyzer says hi"]);
    assert_eq!(
        launches.lock().unwrap()[0],
        ("rust-analyzer".to_string(), "rust-analyzer".to_string(), vec!["--log".to_string(), "x".to_string()])
    );
    assert_eq!(logged("init:rust-analyzer"), Some(json!({"cargo": {"features": "all"}})));
    wait_until(cx, |_| logged("rust-analyzer").is_some());
    assert_eq!(logged("rust-analyzer"), Some(json!([{"rust-analyzer": {"checkOnSave": false}}])));

    // Switched off, it stops and its problems go.
    set_lsp(
        cx,
        "[rust-analyzer]
enabled = false
",
    );
    wait_until(cx, |cx| messages(cx).is_empty());

    // A server of one's own for the language starts in its place.
    set_lsp(
        cx,
        r#"
        [rust-analyzer]
        enabled = false
        [my-rust]
        command = "my-rust-ls"
        args = ["--stdio"]
        languages = ["rust"]
        "#,
    );
    wait_until(cx, |cx| messages(cx) == ["my-rust says hi"]);
    let last = launches.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last, ("my-rust".to_string(), "my-rust-ls".to_string(), vec!["--stdio".to_string()]));
    assert_eq!(launches.lock().unwrap().len(), 2, "rust-analyzer wasn't started again");
}

#[gpui::test]
fn outline_lists_symbols_follows_the_cursor_and_reveals(cx: &mut TestAppContext) {
    init(cx);
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    crate::lsp::TEST_LAUNCHER.with(|t| *t.borrow_mut() = Some(fake_language_server_with(log.clone())));
    let symbol_requests = move || log.lock().unwrap().iter().filter(|m| m.get("documentSymbol").is_some()).count();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    std::fs::write(
        &file,
        "fn main() {}
fn helper() {}
",
    )
    .unwrap();
    let root = dir.path().to_path_buf();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_folder(root.clone(), window, cx)));
    let outline = ws.read_with(cx, |ws, _| ws.outline_for_test());
    let rows = |cx: &mut VisualTestContext| outline.read_with(cx, |o, _| o.rows_for_test());
    let current = |cx: &mut VisualTestContext| outline.read_with(cx, |o, _| o.current_for_test());

    // Opening a file fills the outline once its server is up (it may start after
    // the outline first asks).
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    wait_until(cx, |cx| !rows(cx).is_empty());
    assert_eq!(rows(cx), ["main", "  inner", "helper"]);
    let editor = ws.read_with(cx, |ws, _| ws.active_editor_for_test().unwrap());

    // The symbol the cursor is in is highlighted, the innermost one first.
    assert_eq!(current(cx).as_deref(), Some("inner"), "the cursor starts on line 0");
    cx.update(|_, cx| editor.update(cx, |e, cx| e.reveal_range(16..16, cx)));
    cx.run_until_parked();
    assert_eq!(current(cx).as_deref(), Some("helper"));

    // Clicking a symbol selects its name.
    cx.update(|_, cx| editor.update(cx, |e, cx| e.reveal_range(0..0, cx)));
    cx.update(|_, cx| outline.update(cx, |o, cx| o.reveal_for_test("helper", cx)));
    cx.run_until_parked();
    assert_eq!(selection(&editor, cx), 16..22);

    // Typing asks again once it pauses: one request for several keys.
    let before = symbol_requests();
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_input("a");
    cx.simulate_input("b");
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    wait_until(cx, |_| symbol_requests() > before);
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(symbol_requests(), before + 1);

    // Closed, the section asks for nothing; opened again, it catches up.
    cx.update(|_, cx| outline.update(cx, |o, cx| o.toggle_for_test(cx)));
    let before = symbol_requests();
    cx.simulate_input("c");
    cx.executor().advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(symbol_requests(), before, "closed: no request");
    cx.update(|_, cx| outline.update(cx, |o, cx| o.toggle_for_test(cx)));
    cx.update(|_, cx| outline.update(cx, |o, cx| o.toggle_for_test(cx)));
    cx.update(|window, cx| window.focus(&editor.focus_handle(cx)));
    cx.simulate_keystrokes("ctrl-s"); // saved, so it closes without asking
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(rows(cx).is_empty(), "no file, no symbols");
    cx.update(|_, cx| outline.update(cx, |o, cx| o.toggle_for_test(cx)));
    cx.update(|window, cx| ws.update(cx, |ws, cx| ws.open_file(file.clone(), window, cx)));
    wait_until(cx, |cx| rows(cx).len() == 3);
}

/// A fake provider for the API chat: checks the request like the real client,
/// records it, then streams `pieces` or fails with `fail`.
type ChatLog = std::sync::Arc<std::sync::Mutex<Vec<(ember_ai::Endpoint, Vec<ember_ai::Message>)>>>;
/// Keys whose account is out of credit, for the fake provider.
type OutOfCredit = std::sync::Arc<std::sync::Mutex<Vec<String>>>;
fn fake_ai(log: ChatLog, fail: std::sync::Arc<std::sync::Mutex<Option<ember_ai::Error>>>) -> crate::ai_panel::Backend {
    fake_ai_with(log, fail, Default::default())
}
fn fake_ai_with(
    log: ChatLog,
    fail: std::sync::Arc<std::sync::Mutex<Option<ember_ai::Error>>>,
    out_of_credit: OutOfCredit,
) -> crate::ai_panel::Backend {
    use crate::ai_panel::Progress;
    use std::sync::Arc;
    crate::ai_panel::Backend {
        keys: Arc::new(crate::ai_panel::MemoryKeys::default()),
        // The real key-switching logic over a fake provider.
        chat: Arc::new(move |job, cancel, report| {
            let report = std::cell::RefCell::new(report);
            let send = |endpoint: &ember_ai::Endpoint,
                        _: &std::sync::atomic::AtomicBool,
                        on_text: &mut dyn FnMut(&str)|
             -> Result<String, ember_ai::Error> {
                ember_ai::chat_request(endpoint, job.system.as_deref(), &job.messages)?;
                log.lock().unwrap().push((endpoint.clone(), job.messages.clone()));
                if endpoint.api_key.as_ref().is_some_and(|k| out_of_credit.lock().unwrap().contains(k)) {
                    return Err(ember_ai::Error::QuotaExhausted("credit balance too low".into()));
                }
                if let Some(e) = fail.lock().unwrap().take() {
                    return Err(e);
                }
                for piece in ["Hel", "lo"] {
                    on_text(piece);
                }
                Ok("Hello".into())
            };
            ember_ai::chat_with_keys(
                &send,
                &job.endpoint,
                &job.keys,
                job.start,
                cancel,
                &mut |t| (report.borrow_mut())(Progress::Text(t)),
                &mut |to, _| (report.borrow_mut())(Progress::Switched { to }),
            )
        }),
        models: Arc::new(|endpoint| {
            ember_ai::models_request(endpoint)?;
            Ok(vec!["m1".into(), "m2".into()])
        }),
    }
}

#[gpui::test]
fn the_api_chat_keeps_the_key_out_of_sight_and_streams_replies(cx: &mut TestAppContext) {
    use ember_ai::{Error, Provider, Role};
    let log: ChatLog = Default::default();
    let fail = std::sync::Arc::new(std::sync::Mutex::new(None));
    crate::ai_panel::TEST_BACKEND.with(|t| *t.borrow_mut() = Some(fake_ai(log.clone(), fail.clone())));
    let (ws, _editor, _dir, cx) = workspace_with_file("fn main() {}\n", cx);
    let panel = ws.read_with(cx, |ws, _| ws.ai_chat_for_test());

    // The command shows the right panel on the API chat tab.
    cx.update(|window, cx| window.dispatch_action(Box::new(actions::ShowAiChat), cx));
    cx.run_until_parked();
    assert!(ws.read_with(cx, |ws, _| ws.chat_visible_for_test() && ws.chat_tab_api_for_test()));
    let chat = cx.debug_bounds("chat-panel").expect("chat panel drawn");
    let editors = cx.debug_bounds("editor-group-0").expect("editors drawn");
    assert!(chat.left() >= editors.right(), "the chat is on the right of the editors");
    assert!(cx.debug_bounds("ai-provider-openai").is_some(), "providers are offered");

    // Choosing OpenAI asks for a key; Enter saves it, and it can't be copied back out.
    cx.update(|window, cx| {
        panel.update(cx, |p, cx| p.select_for_test(Provider::OpenAi, cx));
        panel.read(cx).focus_input(window, cx);
    });
    assert_eq!(panel.read_with(cx, |p, _| p.state_for_test()), (Some(Provider::OpenAi), false, String::new()));
    cx.simulate_input("sk-test");
    let key_box = panel.read_with(cx, |p, _| p.key_input_for_test());
    assert_eq!(key_box.read_with(cx, |i, _| i.shown().into_owned()), "*******", "the key is drawn as stars");
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("before"), "a key is never copied");
    cx.simulate_keystrokes("enter");
    assert!(panel.read_with(cx, |p, _| p.state_for_test().1), "the key is stored");
    assert_eq!(key_box.read_with(cx, |i, _| i.text().to_string()), "", "the key box is emptied");

    // No model yet: sending explains what is missing.
    cx.simulate_input("hello");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| !p.streaming_for_test()));
    assert!(panel.read_with(cx, |p, _| p.error_for_test()).is_some_and(|e| e.contains("model")));
    assert_eq!(panel.read_with(cx, |p, _| p.transcript_for_test()), [(Role::User, "hello".to_string())]);

    // The model list comes from the provider; picking one saves it.
    cx.update(|_, cx| panel.update(cx, |p, cx| p.toggle_models_for_test(cx)));
    wait_until(cx, |cx| panel.read_with(cx, |p, _| p.models_for_test().is_some()));
    assert_eq!(panel.read_with(cx, |p, _| p.models_for_test()), Some(Ok(vec!["m1".into(), "m2".into()])));
    cx.update(|_, cx| panel.update(cx, |p, cx| p.set_model_for_test("m2", cx)));
    assert_eq!(cx.update(|_, cx| crate::theme::ActiveTheme::settings(cx).ai.openai.model.clone()), "m2");

    // The reply streams in, with the whole conversation sent.
    let input = panel.read_with(cx, |p, _| p.input_for_test());
    cx.update(|window, cx| window.focus(&input.focus_handle(cx)));
    cx.simulate_input("again");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| !p.streaming_for_test()));
    assert_eq!(
        panel.read_with(cx, |p, _| p.transcript_for_test()),
        [(Role::User, "hello".into()), (Role::User, "again".into()), (Role::Assistant, "Hello".into())]
    );
    let (endpoint, sent) = log.lock().unwrap().last().cloned().unwrap();
    assert_eq!((endpoint.api_key.as_deref(), endpoint.model.as_str()), (Some("sk-test"), "m2"));
    assert_eq!(sent.len(), 2);
    assert_eq!(panel.read_with(cx, |p, _| p.error_for_test()), None);

    // A rate limit says how long to wait, and the empty reply is dropped.
    *fail.lock().unwrap() = Some(Error::RateLimited { message: "slow".into(), retry_after_secs: Some(7) });
    cx.simulate_input("more");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| !p.streaming_for_test()));
    assert!(panel.read_with(cx, |p, _| p.error_for_test()).is_some_and(|e| e.contains('7')));
    assert_eq!(panel.read_with(cx, |p, _| p.transcript_for_test()).last().unwrap(), &(Role::User, "more".into()));

    // Forgetting the key asks for it again; Claude Code is one click away.
    cx.update(|_, cx| panel.update(cx, |p, cx| p.forget_key_for_test(0, cx)));
    assert!(!panel.read_with(cx, |p, _| p.state_for_test().1));
    cx.update(|window, cx| window.dispatch_action(Box::new(actions::ShowClaude), cx));
    assert!(!ws.read_with(cx, |ws, _| ws.chat_tab_api_for_test()));
}

#[gpui::test]
fn the_api_chat_moves_to_the_next_key_only_when_an_account_is_out_of_credit(cx: &mut TestAppContext) {
    use ember_ai::{Error, Provider, Role};
    let log: ChatLog = Default::default();
    let fail = std::sync::Arc::new(std::sync::Mutex::new(None));
    let out_of_credit: OutOfCredit = Default::default();
    crate::ai_panel::TEST_BACKEND
        .with(|t| *t.borrow_mut() = Some(fake_ai_with(log.clone(), fail.clone(), out_of_credit.clone())));
    let (ws, _editor, _dir, cx) = workspace_with_file("fn main() {}\n", cx);
    let panel = ws.read_with(cx, |ws, _| ws.ai_chat_for_test());
    cx.update(|window, cx| window.dispatch_action(Box::new(actions::ShowAiChat), cx));
    cx.update(|window, cx| {
        panel.update(cx, |p, cx| p.select_for_test(Provider::Anthropic, cx));
        panel.read(cx).focus_input(window, cx);
    });

    // Two keys: the first saved, then another added.
    cx.simulate_input("sk-ant-first-1111");
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        panel.update(cx, |p, cx| p.add_key_for_test(cx));
        panel.read(cx).focus_input(window, cx);
    });
    cx.simulate_input("sk-ant-second-2222");
    cx.simulate_keystrokes("enter");
    assert_eq!(panel.read_with(cx, |p, _| p.keys_for_test()), (vec!["1111".into(), "2222".into()], 0, None));

    // A rate limit on the first key is waited out, not switched around.
    *fail.lock().unwrap() = Some(Error::RateLimited { message: "slow".into(), retry_after_secs: None });
    cx.simulate_input("one");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| !p.streaming_for_test()));
    assert_eq!(panel.read_with(cx, |p, _| p.keys_for_test().1), 0, "still the first key");
    assert_eq!(log.lock().unwrap().len(), 1, "no second attempt");

    // The first account runs out of credit: the second key answers, and the chat says so.
    out_of_credit.lock().unwrap().push("sk-ant-first-1111".into());
    cx.simulate_input("two");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| !p.streaming_for_test()));
    let used: Vec<Option<String>> = log.lock().unwrap().iter().map(|(e, _)| e.api_key.clone()).collect();
    assert_eq!(used[1..], [Some("sk-ant-first-1111".into()), Some("sk-ant-second-2222".into())]);
    let (_, active, notice) = panel.read_with(cx, |p, _| p.keys_for_test());
    assert_eq!(active, 1);
    assert!(notice.is_some_and(|n| n.contains('1') && n.contains('2')), "the switch is announced");
    assert_eq!(panel.read_with(cx, |p, _| p.transcript_for_test()).last().unwrap(), &(Role::Assistant, "Hello".into()));
    assert_eq!(panel.read_with(cx, |p, _| p.error_for_test()), None);

    // The used-up key isn't tried again this session.
    cx.simulate_input("three");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| !p.streaming_for_test()));
    assert_eq!(log.lock().unwrap().last().unwrap().0.api_key.as_deref(), Some("sk-ant-second-2222"));

    // When every account is out of credit, the error is shown.
    out_of_credit.lock().unwrap().push("sk-ant-second-2222".into());
    cx.simulate_input("four");
    cx.simulate_keystrokes("enter");
    wait_until(cx, |cx| panel.read_with(cx, |p, _| !p.streaming_for_test()));
    assert!(panel.read_with(cx, |p, _| p.error_for_test()).is_some_and(|e| e.contains("credit")));

    // Forgetting the first key moves the second up and keeps it in use.
    cx.update(|_, cx| panel.update(cx, |p, cx| p.forget_key_for_test(0, cx)));
    assert_eq!(panel.read_with(cx, |p, _| p.keys_for_test()).0, vec!["2222".to_string()]);
    assert_eq!(panel.read_with(cx, |p, _| p.keys_for_test()).1, 0);
}
