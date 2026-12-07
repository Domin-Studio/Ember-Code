//! The Keyboard Shortcuts page: every command with its shortcut, a search
//! box, and a recorder. Changes are saved to `keybindings.toml` and applied
//! at once.

use crate::actions::{self, display_keys};
use crate::input::{InputEvent, TextInput};
use crate::theme::{ActiveTheme, c};
use ember_i18n::{t, tf};
use ember_settings::keybindings::UserBinding;
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, KeystrokeEvent, SharedString, Subscription,
    Window, div, prelude::*, px, svg,
};

/// The shortcuts changed; the messages are problems to show (bad entries).
pub enum KeybindingsPageEvent {
    Changed(Vec<String>),
}

/// Keys being recorded for a command.
struct Recording {
    command: &'static str,
    keys: Vec<String>,
}

pub struct KeybindingsPage {
    search: Entity<TextInput>,
    recording: Option<Recording>,
    interceptor: Option<Subscription>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<KeybindingsPageEvent> for KeybindingsPage {}

impl Focusable for KeybindingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// One command as listed.
struct Row {
    label: &'static str,
    command: &'static str,
    default: Option<&'static str>,
    current: Option<String>,
    customized: bool,
}

impl KeybindingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(t("keys.search"), cx));
        let subs = vec![cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())];
        Self { search, recording: None, interceptor: None, focus_handle: cx.focus_handle(), _subs: subs }
    }

    pub fn search_input(&self) -> Entity<TextInput> {
        self.search.clone()
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        actions::commands()
            .into_iter()
            .map(|cmd| {
                let action = (cmd.action)();
                let command = action.name();
                Row {
                    label: cmd.label,
                    command,
                    default: cmd.keys,
                    current: crate::keymap::keys_for(&*action, cx),
                    customized: crate::keymap::is_customized(command, cx),
                }
            })
            .collect()
    }

    fn matches(&self, row: &Row, cx: &App) -> bool {
        let query = self.search.read(cx).text().trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        let keys = row.current.as_deref().map(display_keys).unwrap_or_default().to_lowercase();
        row.label.to_lowercase().contains(&query)
            || row.command.to_lowercase().contains(&query)
            || keys.contains(&query)
            || row.current.as_deref().is_some_and(|k| k.contains(&query))
    }

    /// Starts recording a shortcut for `command`. Keystrokes go to the
    /// recorder, not to the commands they are bound to.
    pub fn start_recording(&mut self, command: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(Recording { command, keys: Vec::new() });
        let page = cx.entity().downgrade();
        self.interceptor = Some(cx.intercept_keystrokes(move |ev: &KeystrokeEvent, _window, cx| {
            if page.update(cx, |p, cx| p.record(ev, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        }));
        window.focus(&self.focus_handle);
        cx.notify();
    }

    /// One keystroke while recording: Enter saves, Escape cancels, others
    /// build the shortcut (up to two keystrokes, like Ctrl+K Ctrl+T).
    fn record(&mut self, ev: &KeystrokeEvent, cx: &mut Context<Self>) -> bool {
        let Some(rec) = &mut self.recording else { return false };
        let k = &ev.keystroke;
        let plain = !k.modifiers.modified();
        match k.key.as_str() {
            "escape" if plain => self.stop_recording(cx),
            "enter" if plain && !rec.keys.is_empty() => {
                let (command, keys) = (rec.command, rec.keys.join(" "));
                self.stop_recording(cx);
                self.set(command, vec![keys], cx);
            }
            _ => {
                if rec.keys.len() == 2 {
                    rec.keys.clear();
                }
                rec.keys.push(k.unparse());
                cx.notify();
            }
        }
        true
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        self.interceptor = None;
        cx.notify();
    }

    /// Replaces `command`'s shortcuts (an empty list restores the default,
    /// `[""]` removes it), saves and applies.
    pub fn set(&mut self, command: &str, keys: Vec<String>, cx: &mut Context<Self>) {
        let mut user = cx.try_global::<crate::keymap::UserKeybindings>().map(|u| u.0.clone()).unwrap_or_default();
        user.retain(|b| b.command != command);
        user.extend(keys.iter().map(|k| UserBinding { command: command.to_string(), keys: k.clone() }));
        let mut errors = Vec::new();
        if let Some(path) = crate::user_keybindings_path()
            && let Err(e) = ember_settings::keybindings::set_command(&path, command, &keys)
        {
            errors.push(e.to_string());
        }
        errors.extend(crate::keymap::apply(user, cx));
        cx.emit(KeybindingsPageEvent::Changed(errors));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn recording_for_test(&self) -> Option<(String, Vec<String>)> {
        self.recording.as_ref().map(|r| (r.command.to_string(), r.keys.clone()))
    }

    fn row(&self, row: Row, also: Vec<&'static str>, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let command = row.command;
        let recording = self.recording.as_ref().filter(|r| r.command == command);
        let id: SharedString = format!("keys-{command}").into();
        let chip = |text: String| {
            div()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(c(ui.border))
                .bg(c(ui.surface))
                .text_xs()
                .font_family(cx.settings().editor.font_family.clone())
                .child(text)
        };
        let link = |id: String, label: &'static str| {
            div()
                .id(SharedString::from(id))
                .text_xs()
                .text_color(c(ui.accent))
                .cursor_pointer()
                .hover(|d| d.underline())
                .child(label)
        };
        let keys: gpui::AnyElement = match recording {
            Some(rec) => div()
                .flex()
                .items_center()
                .gap_2()
                .children(rec.keys.iter().map(|k| chip(display_keys(k))))
                .child(div().text_xs().text_color(c(ui.accent)).child(if rec.keys.is_empty() {
                    t("keys.press")
                } else {
                    t("keys.press_more")
                }))
                .into_any_element(),
            None => match &row.current {
                Some(k) => chip(display_keys(k)).into_any_element(),
                None => div().text_xs().text_color(c(ui.text_disabled)).child("—").into_any_element(),
            },
        };
        div()
            .id(gpui::ElementId::Name(id.clone()))
            .debug_selector(move || format!("keys-{command}"))
            .flex()
            .items_center()
            .gap_4()
            .py_2()
            .px_2()
            .border_b_1()
            .border_color(c(ui.border))
            .when(recording.is_some(), |d| d.bg(c(ui.hover)))
            .hover(|d| d.bg(c(ui.hover)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .when(row.customized, |d| d.child(div().w(px(3.)).h(px(14.)).rounded_sm().bg(c(ui.accent))))
                            .child(row.label),
                    )
                    .child(div().text_xs().text_color(c(ui.text_disabled)).child(command))
                    .when(!also.is_empty() && recording.is_none(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(c(ui.warning))
                                .child(tf("keys.also_used", &[("commands", &also.join(", "))])),
                        )
                    }),
            )
            .child(div().w(px(220.)).flex().child(keys))
            .child(
                div()
                    .w(px(170.))
                    .flex()
                    .gap_3()
                    .justify_end()
                    .when(recording.is_none(), |d| {
                        d.child(link(format!("keys-change-{command}"), t("keys.change")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_recording(command, window, cx)
                            },
                        )))
                        .when(row.current.is_some(), |d| {
                            d.child(link(format!("keys-remove-{command}"), t("keys.remove")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set(command, vec![String::new()], cx)
                                },
                            )))
                        })
                        .when(row.customized, |d| {
                            d.child(
                                link(format!("keys-reset-{command}"), t("keys.reset"))
                                    .tooltip(crate::ui_kit::tooltip(
                                        tf(
                                            "keys.default",
                                            &[("keys", &row.default.map(display_keys).unwrap_or("—".into()))],
                                        ),
                                        None,
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set(command, Vec::new(), cx)
                                    })),
                            )
                        })
                    })
                    .when(recording.is_some(), |d| {
                        d.child(link(format!("keys-cancel-{command}"), t("common.cancel")).on_click(cx.listener(
                            |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_recording(cx)
                            },
                        )))
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.recording.is_none() {
                    this.start_recording(command, window, cx)
                }
            }))
    }
}

impl Render for KeybindingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let page_bg = cx.theme().editor.background;
        let rows = self.rows(cx);
        let labels: Vec<(Option<String>, &'static str)> = rows.iter().map(|r| (r.current.clone(), r.label)).collect();
        let shown: Vec<Row> = rows.into_iter().filter(|r| self.matches(r, cx)).collect();
        let empty = shown.is_empty();
        let list: Vec<gpui::AnyElement> = shown
            .into_iter()
            .map(|r| {
                // Other commands on the same keys (they may differ by context).
                let also: Vec<&'static str> = match &r.current {
                    Some(k) => labels
                        .iter()
                        .filter(|(other, label)| other.as_deref() == Some(k.as_str()) && *label != r.label)
                        .map(|(_, l)| *l)
                        .collect(),
                    None => Vec::new(),
                };
                self.row(r, also, cx).into_any_element()
            })
            .collect();
        div()
            .key_context("KeybindingsPage")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(c(page_bg))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .px_6()
                    .pt_5()
                    .pb_3()
                    .border_b_1()
                    .border_color(c(ui.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(svg().path("icons/command.svg").size(px(18.)).text_color(c(ui.accent)))
                                    .child(
                                        div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child(t("keys.title")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("keys-open-file")
                                    .text_sm()
                                    .text_color(c(ui.accent))
                                    .cursor_pointer()
                                    .hover(|d| d.underline())
                                    .child(t("keys.open_file"))
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(crate::actions::OpenKeybindingsFile), cx)
                                    }),
                            ),
                    )
                    .child(div().text_xs().text_color(c(ui.text_muted)).child(t("keys.hint")))
                    .child(div().w_full().max_w(px(520.)).child(self.search.clone())),
            )
            .child(div().id("keys-scroll").flex_1().min_h_0().overflow_y_scroll().flex().justify_center().child(
                div().flex().flex_col().w_full().max_w(px(960.)).px_6().pb_8().pt_2().children(list).when(empty, |d| {
                    d.child(div().pt_8().text_sm().text_color(c(ui.text_muted)).child(t("settings.no_match")))
                }),
            ))
    }
}
