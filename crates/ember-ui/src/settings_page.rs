//! The Settings page (Ctrl+,): every setting with its description and a
//! control. Changes apply at once and are saved to the user settings file;
//! the settings file itself is one click away for everything else.

use crate::input::{InputEvent, TextInput};
use crate::theme::{ActiveTheme, SettingsState, c};
use ember_i18n::t;
use gpui::{
    Animation, AnimationExt, App, AppContext, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    SharedString, Subscription, Task, Window, div, ease_out_quint, prelude::*, px, svg,
};
use std::collections::HashMap;
use std::time::Duration;

/// A setting was changed (section, field); the workspace applies side effects
/// such as switching the theme or the display language.
pub enum SettingsPageEvent {
    Changed(&'static str, &'static str),
}

#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Number { min: f64, max: f64, step: f64 },
    Choice,
    Text,
}

struct Spec {
    section: &'static str,
    field: &'static str,
    kind: Kind,
}

const fn spec(section: &'static str, field: &'static str, kind: Kind) -> Spec {
    Spec { section, field, kind }
}

const fn num(min: f64, max: f64, step: f64) -> Kind {
    Kind::Number { min, max, step }
}

/// The settings shown, in order. Labels and descriptions are translation keys
/// `settings.<section>.<field>` and `settings.<section>.<field>.desc`.
const SPECS: &[Spec] = &[
    spec("editor", "font_family", Kind::Text),
    spec("editor", "font_size", num(8., 40., 1.)),
    spec("editor", "line_height", num(1., 3., 0.1)),
    spec("editor", "tab_size", num(1., 8., 1.)),
    spec("editor", "insert_spaces", Kind::Bool),
    spec("editor", "line_numbers", Kind::Bool),
    spec("editor", "highlight_current_line", Kind::Bool),
    spec("editor", "cursor_blink", Kind::Bool),
    spec("editor", "smooth_caret", Kind::Bool),
    spec("editor", "occurrence_highlight", Kind::Bool),
    spec("editor", "inline_blame", Kind::Bool),
    spec("editor", "word_wrap", Kind::Bool),
    spec("editor", "minimap", Kind::Bool),
    spec("workbench", "theme", Kind::Choice),
    spec("workbench", "language", Kind::Choice),
    spec("workbench", "ui_font_size", num(10., 20., 1.)),
    spec("workbench", "sidebar_visible", Kind::Bool),
    spec("workbench", "sidebar_width", num(160., 600., 10.)),
    spec("files", "trim_trailing_whitespace", Kind::Bool),
    spec("files", "insert_final_newline", Kind::Bool),
    spec("terminal", "shell", Kind::Text),
    spec("terminal", "font_size", num(8., 32., 1.)),
    spec("terminal", "scrollback", num(1000., 100_000., 1000.)),
    spec("update", "channel", Kind::Choice),
    spec("update", "auto_download", Kind::Bool),
    spec("discord", "enabled", Kind::Bool),
    spec("discord", "client_id", Kind::Text),
    spec("discord", "show_file_name", Kind::Bool),
    spec("discord", "show_project", Kind::Bool),
];

const SECTIONS: &[&str] = &["editor", "workbench", "files", "terminal", "update", "discord"];

/// Typed values are saved after this pause.
const SAVE_DELAY: Duration = Duration::from_millis(500);

pub struct SettingsPage {
    search: Entity<TextInput>,
    texts: HashMap<(&'static str, &'static str), Entity<TextInput>>,
    open_choice: Option<(&'static str, &'static str)>,
    save_tasks: HashMap<(&'static str, &'static str), Task<()>>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SettingsPageEvent> for SettingsPage {}

impl Focusable for SettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn label_key(s: &Spec) -> String {
    format!("settings.{}.{}", s.section, s.field)
}

/// A translated string for a key built at run time.
fn tr(key: &str) -> &'static str {
    ember_i18n::t(key)
}

fn get(all: &toml::Value, s: &Spec) -> Option<toml::Value> {
    all.get(s.section)?.get(s.field).cloned()
}

fn as_f64(v: &toml::Value) -> f64 {
    v.as_float().or_else(|| v.as_integer().map(|i| i as f64)).unwrap_or(0.)
}

impl SettingsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(t("settings.search"), cx));
        let mut subs = vec![cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())];
        let current = toml::Value::try_from(cx.settings().clone()).ok();
        let mut texts = HashMap::new();
        for s in SPECS.iter().filter(|s| matches!(s.kind, Kind::Text)) {
            let value = current.as_ref().and_then(|c| get(c, s)).and_then(|v| v.as_str().map(str::to_string));
            let placeholder = if s.field == "shell" { t("settings.default_shell") } else { "" };
            let input = cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                let text = value.as_deref().unwrap_or("");
                i.set_text(text, cx);
                i.select_range(text.len()..text.len(), cx); // a caret, not a selection
                i
            });
            let (section, field) = (s.section, s.field);
            subs.push(cx.subscribe(&input, move |this, input, _: &InputEvent, cx| {
                let text = input.read(cx).text().to_string();
                this.set(section, field, toml::Value::String(text), false, cx);
                // Save once typing pauses.
                this.save_tasks.insert(
                    (section, field),
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SAVE_DELAY).await;
                        this.update(cx, |this, cx| {
                            let text = this.texts[&(section, field)].read(cx).text().to_string();
                            persist(section, field, &toml::Value::String(text));
                        })
                        .ok();
                    }),
                );
            }));
            texts.insert((s.section, s.field), input);
        }
        Self {
            search,
            texts,
            open_choice: None,
            save_tasks: HashMap::new(),
            focus_handle: cx.focus_handle(),
            _subs: subs,
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &App) {
        window.focus(&self.search.focus_handle(cx));
    }

    /// Changes one setting in memory (and in the user settings file with `save`).
    fn set(
        &mut self,
        section: &'static str,
        field: &'static str,
        value: toml::Value,
        save: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(mut all) = toml::Value::try_from(cx.settings().clone()) else { return };
        if let Some(table) = all.get_mut(section).and_then(|t| t.as_table_mut()) {
            table.insert(field.to_string(), value.clone());
        }
        let Ok(updated) = all.try_into::<ember_settings::Settings>() else { return };
        cx.set_global(SettingsState(updated));
        if save {
            persist(section, field, &value);
        }
        cx.emit(SettingsPageEvent::Changed(section, field));
        cx.refresh_windows();
    }

    /// Options of a choice setting: (value, label).
    fn choices(s: &Spec) -> Vec<(String, String)> {
        match (s.section, s.field) {
            ("workbench", "theme") => {
                ember_theme::builtin_themes().into_iter().map(|t| (t.name.clone(), t.name)).collect()
            }
            ("workbench", "language") => std::iter::once(("auto".to_string(), t("palette.automatic").to_string()))
                .chain(ember_i18n::LANGUAGES.iter().map(|(code, name, _)| (code.to_string(), name.to_string())))
                .collect(),
            ("update", "channel") => ["stable", "preview", "none"]
                .iter()
                .map(|v| (v.to_string(), tr(&format!("settings.channel.{v}")).to_string()))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn matches(&self, s: &Spec, cx: &App) -> bool {
        let q = self.search.read(cx).text().trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let key = label_key(s);
        [tr(&key).to_string(), tr(&format!("{key}.desc")).to_string(), format!("{}.{}", s.section, s.field)]
            .iter()
            .any(|text| text.to_lowercase().contains(&q))
    }

    #[cfg(test)]
    pub(crate) fn visible_for_test(&self, cx: &App) -> usize {
        SPECS.iter().filter(|s| self.matches(s, cx)).count()
    }

    #[cfg(test)]
    pub(crate) fn set_search_for_test(&mut self, text: &str, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_text(text, cx));
    }

    fn control(&self, s: &'static Spec, value: &toml::Value, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ui = cx.theme().ui.clone();
        let id = |part: &str| ElementId::from(SharedString::from(format!("set-{}-{}-{part}", s.section, s.field)));
        match s.kind {
            Kind::Bool => {
                let on = value.as_bool().unwrap_or(false);
                let (from, to) = if on { (2., 18.) } else { (18., 2.) };
                div()
                    .id(id("switch"))
                    .debug_selector(move || format!("switch-{}-{}", s.section, s.field))
                    .flex_none()
                    .w(px(36.))
                    .h(px(20.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(c(if on { ui.accent } else { ui.border }))
                    .flex()
                    .items_center()
                    .child(div().size(px(16.)).rounded_full().bg(gpui::white()).shadow_sm().with_animation(
                        id(if on { "on" } else { "off" }),
                        Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                        move |el, t| el.ml(px(from + (to - from) * t)),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set(s.section, s.field, toml::Value::Boolean(!on), true, cx)
                    }))
                    .into_any_element()
            }
            Kind::Number { min, max, step } => {
                let v = as_f64(value);
                let integer = value.is_integer();
                // Whole steps show whole numbers even for decimal settings (14, not 14.0).
                let shown =
                    if integer || step.fract() == 0. { format!("{}", v.round() as i64) } else { format!("{v:.1}") };
                let make = move |n: f64| {
                    let n = ((n / step).round() * step).clamp(min, max);
                    if integer { toml::Value::Integer(n as i64) } else { toml::Value::Float((n * 10.).round() / 10.) }
                };
                let button = |part: &'static str, text: &'static str, target: f64, enabled: bool| {
                    div()
                        .id(id(part))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.))
                        .rounded_sm()
                        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(c(ui.hover))))
                        .text_color(c(if enabled { ui.text } else { ui.text_disabled }))
                        .child(text)
                        .when(enabled, |d| {
                            d.on_click(
                                cx.listener(move |this, _, _, cx| this.set(s.section, s.field, make(target), true, cx)),
                            )
                        })
                };
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .rounded_md()
                    .border_1()
                    .border_color(c(ui.border))
                    .child(button("dec", "−", v - step, v - step >= min - 1e-9))
                    .child(div().min_w(px(56.)).flex().justify_center().text_sm().child(shown))
                    .child(button("inc", "+", v + step, v + step <= max + 1e-9))
                    .into_any_element()
            }
            Kind::Choice => {
                let current = value.as_str().unwrap_or_default().to_string();
                let options = Self::choices(s);
                let label = options.iter().find(|(v, _)| *v == current).map_or(current.clone(), |(_, l)| l.clone());
                let open = self.open_choice == Some((s.section, s.field));
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(220.))
                    .child(
                        div()
                            .id(id("choice"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_2()
                            .h(px(26.))
                            .rounded_md()
                            .border_1()
                            .border_color(c(if open { ui.accent } else { ui.border }))
                            .cursor_pointer()
                            .hover(|d| d.bg(c(ui.hover)))
                            .text_sm()
                            .child(label)
                            .child(svg().path("icons/chevron-down.svg").size(px(12.)).text_color(c(ui.text_muted)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_choice = if this.open_choice == Some((s.section, s.field)) {
                                    None
                                } else {
                                    Some((s.section, s.field))
                                };
                                cx.notify();
                            })),
                    )
                    .when(open, |d| {
                        d.child(crate::ui_kit::appear(
                            div()
                                .id(id("options"))
                                .mt_1()
                                .max_h(px(240.))
                                .overflow_y_scroll()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(c(ui.border))
                                .bg(c(ui.surface_raised))
                                .shadow_md()
                                .children(options.into_iter().enumerate().map(|(i, (v, l))| {
                                    let chosen = v == current;
                                    div()
                                        .id(id(&format!("opt{i}")))
                                        .px_2()
                                        .py_0p5()
                                        .text_sm()
                                        .cursor_pointer()
                                        .when(chosen, |d| d.bg(c(ui.list_selected)))
                                        .hover(|d| d.bg(c(ui.hover)))
                                        .child(l)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_choice = None;
                                            this.set(s.section, s.field, toml::Value::String(v.clone()), true, cx)
                                        }))
                                })),
                            id("options-in"),
                        ))
                    })
                    .into_any_element()
            }
            Kind::Text => div()
                .w(px(220.))
                .flex_none()
                .children(self.texts.get(&(s.section, s.field)).cloned())
                .into_any_element(),
        }
    }
}

/// Saves one value to the user settings file (nothing in tests).
fn persist(section: &str, field: &str, value: &toml::Value) {
    let Some(path) = crate::user_settings_path() else { return };
    let key = [section, field];
    let _ = match value {
        toml::Value::Boolean(b) => ember_settings::set_value(&path, &key, *b),
        toml::Value::Integer(i) => ember_settings::set_value(&path, &key, *i),
        toml::Value::Float(f) => ember_settings::set_value(&path, &key, *f),
        toml::Value::String(s) => ember_settings::set_value(&path, &key, s.as_str()),
        _ => Ok(()),
    };
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let page_bg = cx.theme().editor.background;
        let current = toml::Value::try_from(cx.settings().clone()).unwrap_or(toml::Value::Boolean(false));
        let defaults =
            toml::Value::try_from(ember_settings::Settings::default()).unwrap_or(toml::Value::Boolean(false));
        let mut body = div().flex().flex_col().w_full().max_w(px(820.)).px_6().pb_8();
        let mut shown = 0;
        for section in SECTIONS {
            let rows: Vec<&'static Spec> =
                SPECS.iter().filter(|s| s.section == *section && self.matches(s, cx)).collect();
            if rows.is_empty() {
                continue;
            }
            shown += rows.len();
            body = body.child(
                div()
                    .pt_6()
                    .pb_2()
                    .text_lg()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(tr(&format!("settings.section.{section}"))),
            );
            for s in rows {
                let value = get(&current, s).unwrap_or(toml::Value::Boolean(false));
                let modified = get(&defaults, s).is_some_and(|d| d != value);
                let key = label_key(s);
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_6()
                        .py_3()
                        .border_b_1()
                        .border_color(c(ui.border))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .when(modified, |d| {
                                            d.child(div().w(px(3.)).h(px(14.)).rounded_sm().bg(c(ui.accent)))
                                        })
                                        .child(tr(&key)),
                                )
                                .child(div().text_xs().text_color(c(ui.text_muted)).child(tr(&format!("{key}.desc"))))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c(ui.text_disabled))
                                        .child(format!("{}.{}", s.section, s.field)),
                                ),
                        )
                        .child(self.control(s, &value, cx)),
                );
            }
        }
        if shown == 0 {
            body = body.child(div().pt_8().text_sm().text_color(c(ui.text_muted)).child(t("settings.no_match")));
        }
        div()
            .key_context("SettingsPage")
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
                            .child(div().text_xl().font_weight(gpui::FontWeight::SEMIBOLD).child(t("settings.title")))
                            .child(
                                div()
                                    .id("settings-open-file")
                                    .text_sm()
                                    .text_color(c(ui.accent))
                                    .cursor_pointer()
                                    .hover(|d| d.underline())
                                    .child(t("settings.open_file"))
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(crate::actions::OpenSettingsFile), cx)
                                    }),
                            ),
                    )
                    .child(div().w_full().max_w(px(520.)).child(self.search.clone())),
            )
            .child(
                div().id("settings-scroll").flex_1().min_h_0().overflow_y_scroll().flex().justify_center().child(body),
            )
    }
}
