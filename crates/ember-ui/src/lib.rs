//! Ember Code's GPUI workbench. This is the only crate (with `ember-app`)
//! that depends on GPUI; everything below it is UI-independent.

mod actions;
mod assets;
mod claude;
mod claude_panel;
mod debug;
mod editor;
mod explorer;
mod extensions_page;
mod find;
mod git;
mod input;
mod keybindings_page;
mod keymap;
mod lsp;
mod marketplace;
mod outline;
mod palette;
mod perf;
mod plugins;
mod problem_matchers;
mod problems;
mod search;
mod settings_page;
mod tasks;
mod terminal;
mod theme;
mod ui_kit;
mod updates;
mod workspace;

#[cfg(test)]
mod ui_tests;

use ember_settings::{Settings, SettingsError};
use gpui::{App, Application, Bounds, Focusable, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use std::path::{Path, PathBuf};
use theme::{SettingsState, ThemeState};
use workspace::Workspace;

pub(crate) fn user_settings_path() -> Option<PathBuf> {
    // Tests must never read or write the developer's real settings.
    if cfg!(test) {
        return None;
    }
    ember_settings::config_dir().map(|d| d.join("settings.toml"))
}

/// `keybindings.toml`; None in tests.
pub(crate) fn user_keybindings_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    ember_settings::keybindings::keybindings_path()
}

/// Applies the user's shortcuts over the defaults; returns problems to show.
pub(crate) fn load_keybindings(cx: &mut App) -> Vec<String> {
    let user = match user_keybindings_path().map(|p| ember_settings::keybindings::load(&p)) {
        Some(Ok(user)) => user,
        Some(Err(e)) => {
            let mut errors = keymap::apply(Vec::new(), cx);
            errors.push(e.to_string());
            return errors;
        }
        None => Vec::new(),
    };
    keymap::apply(user, cx)
}

pub(crate) fn load_settings(workspace_root: Option<&Path>) -> (Settings, Vec<SettingsError>) {
    let ws = workspace_root.map(ember_settings::workspace_settings_path);
    match user_settings_path() {
        Some(user) => ember_settings::load(&user, ws.as_deref()),
        None => (Settings::default(), Vec::new()),
    }
}

/// Starts the application. `paths` are folders or files from the command line.
pub fn run(paths: Vec<PathBuf>) {
    perf::init(std::time::Instant::now());
    // May restart into the previous version if a fresh update keeps failing.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let update_startup = updates::early_startup(&args);
    Application::new().with_assets(assets::Assets).run(move |cx: &mut App| {
        let (settings, errors) = load_settings(None);
        ember_i18n::set_language(&settings.workbench.language);
        cx.set_global(ThemeState(ember_theme::builtin_theme(&settings.workbench.theme)));
        cx.set_global(SettingsState(settings));
        let key_errors = load_keybindings(cx);

        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Ember Code".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            window_min_size: Some(size(px(480.), px(320.))),
            app_id: Some("ember-code".into()),
            ..Default::default()
        };
        let window = cx
            .open_window(options, |window, cx| {
                cx.new(|cx| {
                    let mut ws = Workspace::new(window, cx);
                    for e in errors {
                        ws.notify(e.to_string(), true, cx);
                    }
                    for e in key_errors {
                        ws.notify(e, true, cx);
                    }
                    if let Some((msg, is_error)) = update_startup.as_ref().and_then(updates::startup_message) {
                        ws.notify(msg, is_error, cx);
                    }
                    for p in paths {
                        ws.open_path(p, window, cx);
                    }
                    ws
                })
            })
            .expect("failed to open the main window");

        // Guard against losing unsaved work when the window is closed.
        window
            .update(cx, |ws, window, cx| {
                window.focus(&ws.focus_handle(cx));
                let handle = cx.entity();
                window.on_window_should_close(cx, move |window, cx| {
                    let dirty = handle.read(cx).dirty_count(cx);
                    if dirty == 0 {
                        cx.quit();
                        return true;
                    }
                    window.dispatch_action(Box::new(actions::Quit), cx);
                    false
                });
            })
            .ok();
        // Debug builds only: `EMBER_DEV_OPEN=terminal,replace,diff,history,split,split-down,settings,extensions,keys,debug,term-split,commit,problems,diff-side,task=NAME` opens panels at startup, so
        // the UI can be checked with screenshots without sending keystrokes.
        #[cfg(debug_assertions)]
        if let Ok(what) = std::env::var("EMBER_DEV_OPEN") {
            window
                .update(cx, |ws, window, cx| {
                    for w in what.split(',').map(str::trim) {
                        match w {
                            "terminal" => window.dispatch_action(Box::new(actions::ToggleTerminal), cx),
                            "problems" => window.dispatch_action(Box::new(actions::ToggleProblems), cx),
                            // Opens the terminal, then splits it once the shell is up.
                            "term-split" => {
                                window.dispatch_action(Box::new(actions::ToggleTerminal), cx);
                                window
                                    .spawn(cx, async move |cx| {
                                        cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                                        cx.update(|window, cx| {
                                            window.dispatch_action(Box::new(crate::terminal::SplitTerminal), cx)
                                        })
                                        .ok();
                                    })
                                    .detach()
                            }
                            "replace" => window.dispatch_action(Box::new(actions::ReplaceInFiles), cx),
                            "settings" => window.dispatch_action(Box::new(actions::OpenSettings), cx),
                            "extensions" => window.dispatch_action(Box::new(actions::ShowExtensions), cx),
                            "keys" => window.dispatch_action(Box::new(actions::OpenKeyboardShortcuts), cx),
                            "claude" => window.dispatch_action(Box::new(actions::ShowClaude), cx),
                            // Starts the folder's first debug configuration once it has loaded.
                            "debug" => window
                                .spawn(cx, async move |cx| {
                                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                    cx.update(|window, cx| {
                                        window.dispatch_action(Box::new(actions::StartDebugging), cx)
                                    })
                                    .ok();
                                })
                                .detach(),
                            // Splits the opened file once it has loaded (`split-down`: right, then down).
                            "split" | "split-down" => {
                                let down = w == "split-down";
                                window
                                    .spawn(cx, async move |cx| {
                                        cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                        cx.update(|window, cx| {
                                            window.dispatch_action(Box::new(actions::SplitEditorRight), cx);
                                            if down {
                                                window.dispatch_action(Box::new(actions::SplitEditorDown), cx);
                                            }
                                        })
                                        .ok();
                                    })
                                    .detach()
                            }
                            // After the folder and file have loaded.
                            "history" => window
                                .spawn(cx, async move |cx| {
                                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                    cx.update(|window, cx| {
                                        window.dispatch_action(Box::new(actions::GitFileHistory), cx)
                                    })
                                    .ok();
                                })
                                .detach(),
                            "diff" => window
                                .spawn(cx, async move |cx| {
                                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                    cx.update(|window, cx| {
                                        window.dispatch_action(Box::new(actions::GitOpenChanges), cx)
                                    })
                                    .ok();
                                })
                                .detach(),
                            "diff-side" => window
                                .spawn(cx, async move |cx| {
                                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                    cx.update(|window, cx| {
                                        window.dispatch_action(Box::new(actions::GitOpenChangesSideBySide), cx)
                                    })
                                    .ok();
                                })
                                .detach(),
                            // Source Control with a sample multi-line commit message.
                            "commit" => {
                                let ws = cx.entity();
                                window
                                    .spawn(cx, async move |cx| {
                                        cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                        cx.update(|window, cx| {
                                            window.dispatch_action(Box::new(actions::ShowSourceControl), cx);
                                            ws.update(cx, |ws, cx| {
                                                ws.dev_set_commit_message(
                                                    "Add side-by-side diff

Both sides scroll together.
- filler rows keep changes aligned",
                                                    cx,
                                                )
                                            });
                                        })
                                        .ok();
                                    })
                                    .detach()
                            }
                            // `task=NAME`: runs the folder's task of that name.
                            w if w.starts_with("task=") => ws.run_task_named(&w["task=".len()..], window, cx),
                            _ => {}
                        }
                    }
                })
                .ok();
        }
        cx.activate(true);
    });
}
