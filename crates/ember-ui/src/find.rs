//! The find / replace bar shown over the active editor (Ctrl+F, Ctrl+H), and
//! over a terminal (find only; it searches the output and scrollback).

use crate::editor::{Editor, EditorEvent};
use crate::input::{InputEvent, TextInput};
use crate::terminal::TerminalView;
use crate::theme::{ActiveTheme, c};
use ember_i18n::{t, tf};
use ember_text::SearchQuery;
use ember_text::search::{MAX_MATCHES, nearest_match};
use gpui::{
    App, Context, Entity, EventEmitter, Focusable, KeyBinding, Render, SharedString, Subscription, Window, actions,
    div, prelude::*, px, svg,
};
use std::ops::Range;

actions!(
    find,
    [FindNext, FindPrev, CloseFind, ReplaceNext, ReplaceAll, ToggleCase, ToggleWholeWord, ToggleRegex, SwitchField]
);

pub fn bind_keys(cx: &mut App) {
    let bar = Some("FindBar");
    cx.bind_keys([
        KeyBinding::new("enter", FindNext, bar),
        KeyBinding::new("shift-enter", FindPrev, bar),
        KeyBinding::new("f3", FindNext, None),
        KeyBinding::new("shift-f3", FindPrev, None),
        KeyBinding::new("escape", CloseFind, bar),
        KeyBinding::new("alt-c", ToggleCase, bar),
        KeyBinding::new("alt-w", ToggleWholeWord, bar),
        KeyBinding::new("alt-r", ToggleRegex, bar),
        KeyBinding::new("ctrl-alt-enter", ReplaceAll, bar),
        KeyBinding::new("tab", SwitchField, bar),
        KeyBinding::new("shift-tab", SwitchField, bar),
        // Enter in the replace field replaces the current match.
        KeyBinding::new("enter", ReplaceNext, Some("ReplaceField")),
    ]);
}

pub enum FindEvent {
    /// The bar was closed; focus should return to the editor.
    Closed,
}

pub struct FindBar {
    query: Entity<TextInput>,
    replacement: Entity<TextInput>,
    pub show_replace: bool,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    editor: Option<Entity<Editor>>,
    /// Searching a terminal instead of an editor (no replace).
    terminal: Option<Entity<TerminalView>>,
    /// The terminal's match count and current match.
    terminal_status: Option<ember_terminal::FindStatus>,
    matches: Vec<Range<usize>>,
    active: Option<usize>,
    error: Option<String>,
    editor_sub: Option<Subscription>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FindEvent> for FindBar {}

impl FindBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new(t("find.find"), cx));
        let replacement = cx.new(|cx| TextInput::new(t("find.replace"), cx));
        let sub = cx.subscribe(&query, |this, _, _: &InputEvent, cx| this.search(true, cx));
        Self {
            query,
            replacement,
            show_replace: false,
            case_sensitive: false,
            whole_word: false,
            regex: false,
            editor: None,
            terminal: None,
            terminal_status: None,
            matches: Vec::new(),
            active: None,
            error: None,
            editor_sub: None,
            _subs: vec![sub],
        }
    }

    /// Points the bar at `editor` (the active tab) and re-runs the search there.
    pub fn set_editor(&mut self, editor: Option<Entity<Editor>>, cx: &mut Context<Self>) {
        if self.editor == editor {
            return;
        }
        self.clear_highlights(cx);
        self.editor_sub = editor.as_ref().map(|e| {
            cx.subscribe(e, |this, _, ev: &EditorEvent, cx| {
                if matches!(ev, EditorEvent::Edited) {
                    this.search(false, cx);
                }
            })
        });
        self.editor = editor;
        self.search(false, cx);
    }

    /// Points the bar at a terminal (or none) and searches it.
    pub fn set_terminal(&mut self, terminal: Option<Entity<TerminalView>>, cx: &mut Context<Self>) {
        if self.terminal == terminal {
            return;
        }
        if let Some(old) = self.terminal.take() {
            old.update(cx, |t, cx| t.clear_search(cx));
        }
        self.terminal = terminal;
        self.show_replace = false;
        self.terminal_status = None;
        self.search(false, cx);
    }

    /// Shows the bar: seeds the query (e.g. from the editor's selection) and focuses it.
    pub fn focus_query(&mut self, seed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |q, cx| match seed {
            Some(s) if !s.is_empty() => q.set_text(&s, cx),
            _ => q.select_all_text(cx),
        });
        window.focus(&self.query.focus_handle(cx));
        self.search(true, cx);
    }

    pub fn focus_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_replace = true;
        self.replacement.update(cx, |r, cx| r.select_all_text(cx));
        window.focus(&self.replacement.focus_handle(cx));
        cx.notify();
    }

    fn query(&self, cx: &App) -> SearchQuery {
        SearchQuery {
            pattern: self.query.read(cx).text().to_string(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
        }
    }

    /// Recomputes matches. With `jump`, selects the first match at or after the cursor.
    fn search(&mut self, jump: bool, cx: &mut Context<Self>) {
        if let Some(terminal) = self.terminal.clone() {
            let query = self.query(cx);
            let options = ember_terminal::SearchOptions {
                case_sensitive: query.case_sensitive,
                whole_word: query.whole_word,
                regex: query.regex,
            };
            self.error = None;
            self.terminal_status = terminal.update(cx, |t, cx| match t.set_search(&query.pattern, options, cx) {
                Err(e) => {
                    self.error = Some(e);
                    None
                }
                Ok(()) if query.pattern.is_empty() => None,
                // The newest match first: recent output is at the bottom.
                Ok(()) if jump => t.find_newest(cx).or(Some(ember_terminal::FindStatus { index: 0, total: 0 })),
                Ok(()) => t.search_status(),
            });
            cx.notify();
            return;
        }
        let Some(editor) = self.editor.clone() else {
            self.matches.clear();
            self.active = None;
            cx.notify();
            return;
        };
        self.error = None;
        let query = self.query(cx);
        self.matches = match query.compile() {
            Ok(Some(search)) => search.find_all(&editor.read(cx).state.buffer),
            Ok(None) => Vec::new(),
            Err(e) => {
                self.error = Some(e);
                Vec::new()
            }
        };
        let cursor = editor.read(cx).state.selections().primary().start();
        self.active = if jump {
            nearest_match(&self.matches, cursor, true)
        } else {
            // Keep the match the cursor is on, if it still exists.
            self.matches.iter().position(|m| m.start == cursor)
        };
        if jump && let Some(ix) = self.active {
            let range = self.matches[ix].clone();
            editor.update(cx, |e, cx| e.reveal_range(range, cx));
        }
        self.push_highlights(cx);
    }

    fn push_highlights(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            let (matches, active) = (self.matches.clone(), self.active);
            editor.update(cx, |e, cx| e.set_search_matches(matches, active, cx));
        }
        cx.notify();
    }

    fn clear_highlights(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.update(cx, |e, cx| e.set_search_matches(Vec::new(), None, cx));
        }
    }

    /// Moves to the next match (`forward`: further down).
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(terminal) = self.terminal.clone() {
            if let Some(status) = terminal.update(cx, |t, cx| t.find(forward, cx)) {
                self.terminal_status = Some(status);
                cx.notify();
            }
            return;
        }
        let Some(editor) = self.editor.clone() else { return };
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let next = match self.active {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => {
                let sel = editor.read(cx).state.selections().primary();
                let pos = if forward { sel.end() } else { sel.start() };
                nearest_match(&self.matches, pos, forward).unwrap_or(0)
            }
        };
        self.active = Some(next);
        let range = self.matches[next].clone();
        editor.update(cx, |e, cx| e.reveal_range(range, cx));
        self.push_highlights(cx);
    }

    /// Enter. In a terminal it goes up, to older output, as in VS Code.
    pub fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(self.terminal.is_none(), cx);
    }

    pub fn find_prev(&mut self, _: &FindPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(self.terminal.is_some(), cx);
    }

    fn close(&mut self, _: &CloseFind, _: &mut Window, cx: &mut Context<Self>) {
        self.clear_highlights(cx);
        if let Some(terminal) = self.terminal.take() {
            terminal.update(cx, |t, cx| t.clear_search(cx));
            self.terminal_status = None;
        }
        cx.emit(FindEvent::Closed);
    }

    /// Replaces the current match (if the editor selection is on it) and moves to the next.
    fn replace_next(&mut self, _: &ReplaceNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.is_some() {
            return;
        }
        let Some(editor) = self.editor.clone() else { return };
        let Ok(Some(search)) = self.query(cx).compile() else { return };
        let selection = editor.read(cx).state.selections().primary().range();
        let on_match = self.active.filter(|&i| self.matches.get(i) == Some(&selection));
        let Some(ix) = on_match else {
            self.step(true, cx);
            return;
        };
        let replacement = self.replacement.read(cx).text().to_string();
        let all = search.replacements(&editor.read(cx).state.buffer, &replacement);
        let Some(edit) = all.into_iter().nth(ix) else { return };
        let after = edit.0.start + edit.1.chars().count();
        editor.update(cx, |e, cx| e.replace_ranges(vec![edit], cx));
        // `Edited` re-ran the search; continue from just after the replacement.
        if let Some(next) = nearest_match(&self.matches, after, true) {
            self.active = Some(next);
            let range = self.matches[next].clone();
            editor.update(cx, |e, cx| e.reveal_range(range, cx));
            self.push_highlights(cx);
        }
    }

    fn replace_all(&mut self, _: &ReplaceAll, _: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.is_some() {
            return;
        }
        let Some(editor) = self.editor.clone() else { return };
        let Ok(Some(search)) = self.query(cx).compile() else { return };
        let replacement = self.replacement.read(cx).text().to_string();
        let edits = search.replacements(&editor.read(cx).state.buffer, &replacement);
        editor.update(cx, |e, cx| e.replace_ranges(edits, cx));
    }

    fn toggle(&mut self, which: fn(&mut Self) -> &mut bool, cx: &mut Context<Self>) {
        let flag = which(self);
        *flag = !*flag;
        self.search(true, cx);
    }

    fn toggle_case(&mut self, _: &ToggleCase, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle(|s| &mut s.case_sensitive, cx);
    }
    fn toggle_word(&mut self, _: &ToggleWholeWord, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle(|s| &mut s.whole_word, cx);
    }
    fn toggle_regex(&mut self, _: &ToggleRegex, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle(|s| &mut s.regex, cx);
    }

    fn switch_field(&mut self, _: &SwitchField, window: &mut Window, cx: &mut Context<Self>) {
        if !self.show_replace {
            return;
        }
        if self.query.focus_handle(cx).is_focused(window) {
            window.focus(&self.replacement.focus_handle(cx));
        } else {
            window.focus(&self.query.focus_handle(cx));
        }
    }

    fn status(&self, cx: &App) -> (String, bool) {
        if let Some(e) = &self.error {
            return (e.clone(), true);
        }
        if self.query.read(cx).text().is_empty() {
            return (String::new(), false);
        }
        if self.terminal.is_some() {
            let Some(s) = self.terminal_status.filter(|s| s.total > 0) else {
                return (t("common.no_results").into(), true);
            };
            let max = ember_terminal::MAX_FIND_MATCHES;
            let total = if s.total >= max { format!("{max}+") } else { s.total.to_string() };
            return match s.index {
                0 => (tf("find.results", &[("total", &total)]), false),
                i => (tf("find.of", &[("current", &i), ("total", &total)]), false),
            };
        }
        let n = self.matches.len();
        let total = if n >= MAX_MATCHES { format!("{MAX_MATCHES}+") } else { n.to_string() };
        match (n, self.active) {
            (0, _) => (t("common.no_results").into(), true),
            (_, Some(i)) => (tf("find.of", &[("current", &(i + 1)), ("total", &total)]), false),
            _ => (tf("find.results", &[("total", &total)]), false),
        }
    }

    #[cfg(test)]
    pub(crate) fn terminal_for_test(&self) -> Option<gpui::EntityId> {
        self.terminal.as_ref().map(|t| t.entity_id())
    }

    #[cfg(test)]
    pub(crate) fn status_for_test(&self, cx: &App) -> String {
        self.status(cx).0
    }

    #[cfg(test)]
    pub(crate) fn debug_state(&self) -> (usize, Option<usize>, Option<String>) {
        (self.matches.len(), self.active, self.error.clone())
    }
}

impl Render for FindBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let (status, status_is_error) = self.status(cx);
        let can_replace = self.terminal.is_none();
        let toggle = |id: &'static str, label: &'static str, on: bool, tip: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(24.))
                .h(px(22.))
                .rounded_sm()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(on, |d| d.bg(c(ui.accent)).text_color(c(ui.accent_text)))
                .when(!on, |d| d.text_color(c(ui.text_muted)).hover(|s| s.bg(c(ui.hover))))
                .child(label)
                .tooltip(crate::ui_kit::tooltip(tip, None))
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_1p5()
                .h(px(22.))
                .flex()
                .items_center()
                .rounded_sm()
                .cursor_pointer()
                .text_color(c(ui.text_muted))
                .hover(|s| s.bg(c(ui.hover)).text_color(c(ui.text)))
                .child(label)
        };
        div()
            .key_context("FindBar")
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_prev))
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(Self::replace_next))
            .on_action(cx.listener(Self::replace_all))
            .on_action(cx.listener(Self::toggle_case))
            .on_action(cx.listener(Self::toggle_word))
            .on_action(cx.listener(Self::toggle_regex))
            .on_action(cx.listener(Self::switch_field))
            .flex()
            .gap_1()
            .p_1p5()
            .w(px(470.))
            .rounded_md()
            .bg(c(ui.surface_raised))
            .border_1()
            .border_color(c(ui.border))
            .shadow_md()
            .text_sm()
            .when(can_replace, |d| {
                d.child(
                    div()
                        .id("find-expand")
                        .flex()
                        .items_center()
                        .px_0p5()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(c(ui.hover)))
                        .child(
                            svg()
                                .path(if self.show_replace {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                })
                                .size(px(14.))
                                .text_color(c(ui.text_muted)),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_replace = !this.show_replace;
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().flex_1().min_w_0().child(self.query.clone()))
                            .child(
                                toggle("find-case", "Aa", self.case_sensitive, t("find.match_case"))
                                    .on_click(cx.listener(|this, _, w, cx| this.toggle_case(&ToggleCase, w, cx))),
                            )
                            .child(
                                toggle("find-word", "ab", self.whole_word, t("find.whole_word"))
                                    .on_click(cx.listener(|this, _, w, cx| this.toggle_word(&ToggleWholeWord, w, cx))),
                            )
                            .child(
                                toggle("find-regex", ".*", self.regex, t("find.regex"))
                                    .on_click(cx.listener(|this, _, w, cx| this.toggle_regex(&ToggleRegex, w, cx))),
                            ),
                    )
                    .when(self.show_replace && can_replace, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .key_context("ReplaceField")
                                        .flex_1()
                                        .min_w_0()
                                        .child(self.replacement.clone()),
                                )
                                .child(
                                    button("replace-one", t("find.replace_one"))
                                        .on_click(cx.listener(|this, _, w, cx| this.replace_next(&ReplaceNext, w, cx))),
                                )
                                .child(
                                    button("replace-all", t("find.replace_all"))
                                        .on_click(cx.listener(|this, _, w, cx| this.replace_all(&ReplaceAll, w, cx))),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_0p5()
                    .pt(px(2.))
                    .child(
                        div()
                            .min_w(px(78.))
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .text_xs()
                            .text_color(c(if status_is_error { ui.error } else { ui.text_muted }))
                            .child(SharedString::from(status)),
                    )
                    .child(button("find-prev", "↑").on_click(cx.listener(|this, _, _, cx| this.step(false, cx))))
                    .child(button("find-next", "↓").on_click(cx.listener(|this, _, _, cx| this.step(true, cx))))
                    .child(
                        div()
                            .id("find-close")
                            .flex()
                            .items_center()
                            .h(px(22.))
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(ui.hover)))
                            .child(svg().path("icons/close.svg").size(px(14.)).text_color(c(ui.text_muted)))
                            .on_click(cx.listener(|this, _, w, cx| this.close(&CloseFind, w, cx))),
                    ),
            )
    }
}
