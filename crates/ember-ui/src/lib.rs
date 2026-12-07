//! Ember Code's GPUI workbench. This is the only crate (with `ember-app`)
//! that depends on GPUI; everything below it is UI-independent.

mod actions;
mod assets;
mod debug;
mod editor;
mod explorer;
mod extensions_page;
mod find;
mod git;
mod input;
mod lsp;
mod marketplace;
mod palette;
mod plugins;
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

pub(crate) fn load_settings(workspace_root: Option<&Path>) -> (Settings, Vec<SettingsError>) {
    let ws = workspace_root.map(ember_settings::workspace_settings_path);
    match user_settings_path() {
        Some(user) => ember_settings::load(&user, ws.as_deref()),
        None => (Settings::default(), Vec::new()),
    }
}

/// Starts the application. `paths` are folders or files from the command line.
pub fn run(paths: Vec<PathBuf>) {
    // May restart into the previous version if a fresh update keeps failing.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let update_startup = updates::early_startup(&args);
    Application::new().with_assets(assets::Assets).run(move |cx: &mut App| {
        let (settings, errors) = load_settings(None);
        ember_i18n::set_language(&settings.workbench.language);
        cx.set_global(ThemeState(ember_theme::builtin_theme(&settings.workbench.theme)));
        cx.set_global(SettingsState(settings));
        actions::bind_keys(cx);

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
        // Debug builds only: `EMBER_DEV_OPEN=terminal,replace,diff,split,settings,extensions,debug` opens panels at startup, so
        // the UI can be checked with screenshots without sending keystrokes.
        #[cfg(debug_assertions)]
        if let Ok(what) = std::env::var("EMBER_DEV_OPEN") {
            window
                .update(cx, |_, window, cx| {
                    for w in what.split(',').map(str::trim) {
                        match w {
                            "terminal" => window.dispatch_action(Box::new(actions::ToggleTerminal), cx),
                            "replace" => window.dispatch_action(Box::new(actions::ReplaceInFiles), cx),
                            "settings" => window.dispatch_action(Box::new(actions::OpenSettings), cx),
                            "extensions" => window.dispatch_action(Box::new(actions::ShowExtensions), cx),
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
                            // Splits the opened file once it has loaded.
                            "split" => window
                                .spawn(cx, async move |cx| {
                                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                    cx.update(|window, cx| {
                                        window.dispatch_action(Box::new(actions::SplitEditorRight), cx)
                                    })
                                    .ok();
                                })
                                .detach(),
                            // After the folder and file have loaded.
                            "diff" => window
                                .spawn(cx, async move |cx| {
                                    cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                                    cx.update(|window, cx| {
                                        window.dispatch_action(Box::new(actions::GitOpenChanges), cx)
                                    })
                                    .ok();
                                })
                                .detach(),
                            _ => {}
                        }
                    }
                })
                .ok();
        }
        cx.activate(true);
    });
}
