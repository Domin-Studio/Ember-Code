//! The keymap in use: the default bindings, with the user's shortcuts
//! (`keybindings.toml`) replacing those of the commands they name.

use ember_settings::keybindings::UserBinding;
use gpui::{Action, App, DummyKeyboardMapper, Global, KeyBinding};
use std::collections::HashSet;

/// The user's shortcuts currently applied.
#[derive(Default)]
pub struct UserKeybindings(pub Vec<UserBinding>);

impl Global for UserKeybindings {}

/// Rebuilds the keymap from the defaults and `user`. Returns a message for
/// each entry that could not be used (unknown command, bad keys).
pub fn apply(user: Vec<UserBinding>, cx: &mut App) -> Vec<String> {
    cx.clear_key_bindings();
    crate::actions::bind_keys(cx);
    let mut errors = Vec::new();
    if !user.is_empty() {
        let defaults: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
        let replaced: HashSet<&str> = user.iter().map(|b| b.command.as_str()).collect();
        let mut bindings: Vec<KeyBinding> =
            defaults.iter().filter(|b| !replaced.contains(b.action().name())).cloned().collect();
        for entry in &user {
            if entry.keys.trim().is_empty() {
                continue;
            }
            let action = match cx.build_action(&entry.command, None) {
                Ok(a) => a,
                Err(_) => {
                    errors.push(ember_i18n::tf("keys.unknown_command", &[("command", &entry.command)]));
                    continue;
                }
            };
            // Same context as the command's default binding (e.g. only in the editor).
            let context = defaults.iter().find(|b| b.action().name() == entry.command).and_then(|b| b.predicate());
            match KeyBinding::load(&entry.keys, action, context, false, None, &DummyKeyboardMapper) {
                Ok(b) => bindings.push(b),
                Err(_) => errors
                    .push(ember_i18n::tf("keys.invalid_keys", &[("keys", &entry.keys), ("command", &entry.command)])),
            }
        }
        cx.clear_key_bindings();
        cx.bind_keys(bindings);
    }
    cx.set_global(UserKeybindings(user));
    errors
}

/// The shortcut shown for an action: its last binding (the one that wins), as
/// `ctrl-k ctrl-t`. None when it has no binding.
pub fn keys_for(action: &dyn Action, cx: &App) -> Option<String> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let binding = keymap.bindings_for_action(action).last()?;
    Some(binding.keystrokes().iter().map(|k| k.inner().unparse()).collect::<Vec<_>>().join(" "))
}

/// Whether the user changed this command's shortcut.
pub fn is_customized(command: &str, cx: &App) -> bool {
    cx.try_global::<UserKeybindings>().is_some_and(|u| u.0.iter().any(|b| b.command == command))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{NewFile, QuickOpen, ToggleSidebar};

    fn b(command: &str, keys: &str) -> UserBinding {
        UserBinding { command: command.into(), keys: keys.into() }
    }

    #[gpui::test]
    fn user_shortcuts_replace_defaults(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let errors = apply(Vec::new(), cx);
            assert!(errors.is_empty());
            assert_eq!(keys_for(&QuickOpen, cx).as_deref(), Some("ctrl-p"));

            let errors = apply(
                vec![
                    b("workspace::QuickOpen", "ctrl-e"),
                    b("workspace::ToggleSidebar", ""),
                    b("workspace::NoSuchThing", "ctrl-9"),
                    b("workspace::NewFile", "ctrl-nonsense-x"),
                ],
                cx,
            );
            assert_eq!(keys_for(&QuickOpen, cx).as_deref(), Some("ctrl-e"));
            assert_eq!(keys_for(&ToggleSidebar, cx), None, "removed");
            assert!(is_customized("workspace::QuickOpen", cx));
            assert!(!is_customized("workspace::CommandPalette", cx));
            assert_eq!(errors.len(), 2, "{errors:?}");
            // Bad keys leave the command without its default too (the user asked to replace it).
            assert_eq!(keys_for(&NewFile, cx), None);

            // Back to the defaults.
            apply(Vec::new(), cx);
            assert_eq!(keys_for(&QuickOpen, cx).as_deref(), Some("ctrl-p"));
            assert_eq!(keys_for(&ToggleSidebar, cx).as_deref(), Some("ctrl-b"));
        });
    }
}
