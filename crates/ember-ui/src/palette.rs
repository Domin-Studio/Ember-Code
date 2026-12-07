//! Command palette, quick open and theme picker — one fuzzy-filtered list.

use crate::actions::{self, Confirm, DeleteChar, Dismiss, SelectNext, SelectPrev, display_keys};
use crate::theme::{ActiveTheme, c};
use ember_core::fuzzy::fuzzy_match;
use ember_i18n::t;
use gpui::{
    Action, App, Bounds, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    IntoElement, Pixels, Point, Render, ScrollStrategy, SharedString, UTF16Selection, UniformListScrollHandle, Window,
    canvas, div, prelude::*, px, uniform_list,
};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    Files,
    Themes,
    Branches,
    Languages,
    References,
    CodeActions,
    Rename,
    Tasks,
    InstallUrl,
    DebugConfigs,
    WorkspaceSymbols,
    FileHistory,
}

pub enum PaletteEvent {
    Dismissed,
    Run(Box<dyn Action>),
    OpenFile(PathBuf),
    PreviewTheme(String),
    ChooseTheme(String),
    ChooseBranch(ember_git::Branch),
    RunPlugin {
        plugin_id: String,
        command: String,
    },
    ChooseLanguage(String),
    OpenLocation {
        path: PathBuf,
        range: ember_lsp::lsp_types::Range,
        encoding: ember_lsp::Encoding,
    },
    ChooseIndex(usize),
    Rename(String),
    InstallUrl(String),
    /// The query of a palette whose list comes from elsewhere (workspace symbols) changed.
    QueryChanged(String),
}

impl EventEmitter<PaletteEvent> for Palette {}

#[derive(Clone)]
enum Payload {
    Command(fn() -> Box<dyn Action>),
    File(PathBuf),
    Theme(String),
    Branch(ember_git::Branch),
    Plugin(String, String),
    Language(String),
    Location(PathBuf, ember_lsp::lsp_types::Range, ember_lsp::Encoding),
    Index(usize),
    Rename,
    InstallUrl,
}

struct Item {
    label: String,
    detail: Option<String>,
    payload: Payload,
}

pub struct Palette {
    mode: PaletteMode,
    query: String,
    items: Vec<Item>,
    /// (item index, matched char positions) in rank order.
    matches: Vec<(usize, Vec<usize>)>,
    selected: usize,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    loading: bool,
    /// Replaces the mode's placeholder (a plugin's list title).
    custom_placeholder: Option<SharedString>,
}

const MAX_RESULTS: usize = 200;

impl Palette {
    /// The command list plus plugin commands (`label`, plugin id, command id).
    pub fn commands_with(plugin_commands: Vec<(String, String, String)>, cx: &mut Context<Self>) -> Self {
        let mut items: Vec<Item> = actions::commands()
            .into_iter()
            .map(|cmd| Item {
                label: cmd.label.into(),
                // The shortcut in use, which may be the user's own.
                detail: crate::keymap::keys_for(&*(cmd.action)(), cx).map(|k| display_keys(&k)),
                payload: Payload::Command(cmd.action),
            })
            .collect();
        items.extend(plugin_commands.into_iter().map(|(label, plugin, command)| Item {
            label,
            detail: Some("plugin".into()),
            payload: Payload::Plugin(plugin, command),
        }));
        Self::with_items(PaletteMode::Commands, items, cx)
    }

    pub fn themes(current: &str, cx: &mut Context<Self>) -> Self {
        let items: Vec<Item> = ember_theme::builtin_themes()
            .into_iter()
            .map(|t| Item { label: t.name.clone(), detail: None, payload: Payload::Theme(t.name) })
            .collect();
        let mut p = Self::with_items(PaletteMode::Themes, items, cx);
        if let Some(ix) = p.matches.iter().position(|(i, _)| p.items[*i].label == current) {
            p.selected = ix;
        }
        p
    }

    /// Quick open. `files` may arrive later via [`Palette::set_files`].
    pub fn branches(branches: Vec<ember_git::Branch>, cx: &mut Context<Self>) -> Self {
        let items = branches
            .into_iter()
            .map(|b| Item {
                label: b.name.clone(),
                detail: Some(
                    if b.is_current {
                        "current"
                    } else if b.is_remote {
                        "remote"
                    } else {
                        ""
                    }
                    .to_string(),
                )
                .filter(|d| !d.is_empty()),
                payload: Payload::Branch(b),
            })
            .collect();
        Self::with_items(PaletteMode::Branches, items, cx)
    }

    /// "Automatic" plus every bundled language, by its own name.
    pub fn languages(cx: &mut Context<Self>) -> Self {
        let mut items = vec![Item {
            label: t("palette.automatic").into(),
            detail: ember_i18n::system_locale(),
            payload: Payload::Language("auto".into()),
        }];
        items.extend(ember_i18n::LANGUAGES.iter().map(|(code, name, _)| Item {
            label: (*name).into(),
            detail: Some((*code).into()),
            payload: Payload::Language((*code).into()),
        }));
        Self::with_items(PaletteMode::Languages, items, cx)
    }

    /// Places to jump to (references): label, detail, and the location.
    pub fn locations(
        items: Vec<(String, Option<String>, PathBuf, ember_lsp::lsp_types::Range, ember_lsp::Encoding)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let items = items
            .into_iter()
            .map(|(label, detail, path, range, enc)| Item {
                label,
                detail,
                payload: Payload::Location(path, range, enc),
            })
            .collect();
        Self::with_items(PaletteMode::References, items, cx)
    }

    /// Workspace symbols: the list is filled in (`set_locations`) as the query changes.
    pub fn workspace_symbols(cx: &mut Context<Self>) -> Self {
        let mut p = Self::with_items(PaletteMode::WorkspaceSymbols, Vec::new(), cx);
        p.loading = true;
        p
    }

    /// Replaces the listed places (workspace symbols found for `query`). An
    /// answer for an older query is ignored.
    pub fn set_locations(
        &mut self,
        query: &str,
        items: Vec<(String, Option<String>, PathBuf, ember_lsp::lsp_types::Range, ember_lsp::Encoding)>,
    ) -> bool {
        if query != self.query {
            return false;
        }
        self.items = items
            .into_iter()
            .map(|(label, detail, path, range, enc)| Item {
                label,
                detail,
                payload: Payload::Location(path, range, enc),
            })
            .collect();
        self.loading = false;
        self.refilter();
        true
    }

    /// Tasks to run: (name, command); choosing one reports its index.
    pub fn tasks(tasks: Vec<(String, String)>, cx: &mut Context<Self>) -> Self {
        let items = tasks
            .into_iter()
            .enumerate()
            .map(|(i, (label, command))| Item { label, detail: Some(command), payload: Payload::Index(i) })
            .collect();
        Self::with_items(PaletteMode::Tasks, items, cx)
    }

    /// Debug configurations: (name, type); choosing one reports its index.
    pub fn debug_configs(configs: Vec<(String, String)>, cx: &mut Context<Self>) -> Self {
        let mut p = Self::tasks(configs, cx);
        p.mode = PaletteMode::DebugConfigs;
        p
    }

    /// A file's commits: (subject, details); choosing one reports its index.
    pub fn file_history(commits: Vec<(String, String)>, cx: &mut Context<Self>) -> Self {
        let mut p = Self::tasks(commits, cx);
        p.mode = PaletteMode::FileHistory;
        p
    }

    pub fn code_actions(titles: Vec<String>, cx: &mut Context<Self>) -> Self {
        let items = titles
            .into_iter()
            .enumerate()
            .map(|(i, label)| Item { label, detail: None, payload: Payload::Index(i) })
            .collect();
        Self::with_items(PaletteMode::CodeActions, items, cx)
    }

    /// Asks for the address of a plugin to install.
    pub fn install_url(cx: &mut Context<Self>) -> Self {
        Self::with_items(PaletteMode::InstallUrl, Vec::new(), cx)
    }

    /// Asks for a new name, starting from the current one.
    pub fn rename(current: &str, cx: &mut Context<Self>) -> Self {
        let mut p = Self::with_items(PaletteMode::Rename, Vec::new(), cx);
        p.query = current.to_string();
        p.refilter();
        p
    }

    pub fn files(root: Option<&Path>, files: Option<Arc<Vec<PathBuf>>>, cx: &mut Context<Self>) -> Self {
        let mut p = Self::with_items(PaletteMode::Files, Vec::new(), cx);
        p.loading = files.is_none();
        if let Some(files) = files {
            p.set_files(root, &files);
        }
        p
    }

    pub fn set_files(&mut self, root: Option<&Path>, files: &[PathBuf]) {
        self.items = files
            .iter()
            .map(|path| {
                let rel = root.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path);
                Item {
                    label: rel.to_string_lossy().replace('\\', "/"),
                    detail: None,
                    payload: Payload::File(path.clone()),
                }
            })
            .collect();
        self.loading = false;
        self.refilter();
    }

    fn with_items(mode: PaletteMode, items: Vec<Item>, cx: &mut Context<Self>) -> Self {
        let mut p = Self {
            mode,
            query: String::new(),
            items,
            matches: Vec::new(),
            selected: 0,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            loading: false,
            custom_placeholder: None,
        };
        p.refilter();
        p
    }

    pub fn mode(&self) -> PaletteMode {
        self.mode
    }

    #[cfg(test)]
    pub(crate) fn debug_state(&self) -> (String, usize, usize, bool) {
        (self.query.clone(), self.items.len(), self.matches.len(), self.loading)
    }

    fn refilter(&mut self) {
        if matches!(self.mode, PaletteMode::Rename | PaletteMode::InstallUrl) {
            // One entry that follows what is typed.
            let name = self.query.trim().to_string();
            let (label, payload) = if self.mode == PaletteMode::Rename {
                (ember_i18n::tf("palette.rename_to", &[("name", &name)]), Payload::Rename)
            } else {
                (ember_i18n::tf("palette.install_from", &[("url", &name)]), Payload::InstallUrl)
            };
            self.items = vec![Item { label, detail: None, payload }];
            self.matches = if name.is_empty() { Vec::new() } else { vec![(0, Vec::new())] };
            self.selected = 0;
            return;
        }
        let mut scored: Vec<(i64, usize, Vec<usize>)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| fuzzy_match(&self.query, &item.label).map(|m| (m.score, i, m.positions)))
            .collect();
        if !self.query.is_empty() {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        scored.truncate(MAX_RESULTS);
        self.matches = scored.into_iter().map(|(_, i, pos)| (i, pos)).collect();
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn preview(&self, cx: &mut Context<Self>) {
        if let Some((i, _)) = self.matches.get(self.selected)
            && let Payload::Theme(name) = &self.items[*i].payload
        {
            cx.emit(PaletteEvent::PreviewTheme(name.clone()));
        }
    }

    fn select(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(n)) as usize;
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Center);
        self.preview(cx);
        cx.notify();
    }

    fn confirm_ix(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((i, _)) = self.matches.get(ix) else { return };
        let event = match self.items[*i].payload.clone() {
            Payload::Command(f) => PaletteEvent::Run(f()),
            Payload::File(p) => PaletteEvent::OpenFile(p),
            Payload::Theme(t) => PaletteEvent::ChooseTheme(t),
            Payload::Branch(b) => PaletteEvent::ChooseBranch(b),
            Payload::Plugin(plugin_id, command) => PaletteEvent::RunPlugin { plugin_id, command },
            Payload::Language(code) => PaletteEvent::ChooseLanguage(code),
            Payload::Location(path, range, encoding) => PaletteEvent::OpenLocation { path, range, encoding },
            Payload::Index(i) => PaletteEvent::ChooseIndex(i),
            Payload::Rename => PaletteEvent::Rename(self.query.trim().to_string()),
            Payload::InstallUrl => PaletteEvent::InstallUrl(self.query.trim().to_string()),
        };
        cx.emit(event);
    }

    fn on_confirm(&mut self, _: &Confirm, _: &mut Window, cx: &mut Context<Self>) {
        self.confirm_ix(self.selected, cx);
    }
    fn on_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.select(-1, cx);
    }
    fn on_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.select(1, cx);
    }
    fn on_dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PaletteEvent::Dismissed);
    }
    fn on_delete(&mut self, _: &DeleteChar, _: &mut Window, cx: &mut Context<Self>) {
        if self.query.pop().is_some() {
            self.query_changed(cx);
            self.refilter();
            self.preview(cx);
            cx.notify();
        }
    }

    fn push_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if !clean.is_empty() {
            self.query.push_str(&clean);
            self.query_changed(cx);
            self.refilter();
            self.preview(cx);
            cx.notify();
        }
    }

    fn query_changed(&mut self, cx: &mut Context<Self>) {
        if self.mode == PaletteMode::WorkspaceSymbols {
            self.loading = true;
            cx.emit(PaletteEvent::QueryChanged(self.query.clone()));
        }
    }

    #[cfg(test)]
    pub(crate) fn labels_for_test(&self) -> Vec<String> {
        self.items.iter().map(|i| i.label.to_string()).collect()
    }

    #[cfg(test)]
    pub(crate) fn details_for_test(&self) -> Vec<Option<String>> {
        self.items.iter().map(|i| i.detail.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn item_count_for_test(&self) -> usize {
        self.items.len()
    }

    /// Shows `text` in the empty query box instead of the mode's placeholder.
    pub fn with_placeholder(mut self, text: SharedString) -> Self {
        self.custom_placeholder = Some(text);
        self
    }

    fn placeholder(&self) -> SharedString {
        if let Some(p) = &self.custom_placeholder {
            return p.clone();
        }
        SharedString::new_static(match self.mode {
            PaletteMode::Commands => t("palette.commands"),
            PaletteMode::Files => t("palette.files"),
            PaletteMode::Themes => t("palette.themes"),
            PaletteMode::Branches => t("palette.branches"),
            PaletteMode::Languages => t("palette.languages"),
            PaletteMode::References => t("palette.references"),
            PaletteMode::CodeActions => t("palette.code_actions"),
            PaletteMode::Rename => t("palette.rename"),
            PaletteMode::Tasks => t("palette.tasks"),
            PaletteMode::InstallUrl => t("palette.install_url"),
            PaletteMode::DebugConfigs => t("palette.debug_configs"),
            PaletteMode::WorkspaceSymbols => t("palette.workspace_symbols"),
            PaletteMode::FileHistory => t("palette.file_history"),
        })
    }
}

impl Focusable for Palette {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The query is append/backspace-only, so the handler maps every insertion to
/// the end of the query. Composition (IME) text is committed when final.
impl EntityInputHandler for Palette {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let utf16: Vec<u16> = self.query.encode_utf16().collect();
        let r = range.start.min(utf16.len())..range.end.min(utf16.len());
        actual.replace(r.clone());
        Some(String::from_utf16_lossy(&utf16[r]))
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.query.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.push_text(text, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        // In-progress IME composition isn't shown in the palette yet; the final
        // text arrives through `replace_text_in_range`.
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

/// Splits `label` into (text, highlighted) runs.
fn segments(label: &str, positions: &[usize]) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for (i, ch) in label.chars().enumerate() {
        let hl = positions.contains(&i);
        match out.last_mut() {
            Some((s, h)) if *h == hl => s.push(ch),
            _ => out.push((ch.to_string(), hl)),
        }
    }
    out
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let query_empty = self.query.is_empty();
        let searching = self.mode == PaletteMode::WorkspaceSymbols;
        let status: Option<SharedString> = if self.loading && !searching {
            Some(t("palette.indexing").into())
        } else if self.loading && self.matches.is_empty() {
            Some(t("palette.searching").into())
        } else if self.matches.is_empty() {
            Some(t("palette.no_match").into())
        } else {
            None
        };
        let row_h = 28.;
        let list_h = (self.matches.len().min(12) as f32 * row_h).max(if status.is_some() { 0. } else { row_h });
        div()
            .key_context("Palette")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_confirm))
            .on_action(cx.listener(Self::on_prev))
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_dismiss))
            .on_action(cx.listener(Self::on_delete))
            .w(px(620.))
            .flex()
            .flex_col()
            .bg(c(ui.surface_raised))
            .border_1()
            .border_color(c(ui.border))
            .rounded_lg()
            .shadow_lg()
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .h(px(38.))
                    .px_3()
                    .child({
                        // Registers this palette as the platform text-input target
                        // (typing and IME composition both arrive here).
                        let entity = cx.entity();
                        let focus = self.focus_handle.clone();
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)
                            },
                        )
                        .absolute()
                        .size_full()
                    })
                    .border_b_1()
                    .border_color(c(ui.border))
                    .child(if query_empty {
                        div().text_color(c(ui.text_muted)).child(self.placeholder())
                    } else {
                        div().text_color(c(ui.text)).child(self.query.clone())
                    })
                    .child(div().w(px(2.)).h(px(18.)).ml(px(1.)).bg(c(ui.accent))),
            )
            .when_some(status, |d, s| d.child(div().px_3().py_2().text_color(c(ui.text_muted)).child(s)))
            .child(
                uniform_list(
                    "palette-items",
                    self.matches.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let ui = cx.theme().ui.clone();
                        range
                            .map(|ix| {
                                let (i, positions) = &this.matches[ix];
                                let item = &this.items[*i];
                                let selected = ix == this.selected;
                                div()
                                    .id(ix)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .h(px(row_h))
                                    .px_3()
                                    .cursor_pointer()
                                    .when(selected, |d| d.bg(c(ui.list_selected)))
                                    .hover(|d| d.bg(c(ui.hover)))
                                    .child(div().flex().overflow_hidden().whitespace_nowrap().children(
                                        segments(&item.label, positions).into_iter().map(|(text, hl)| {
                                            div()
                                                .text_color(c(if hl { ui.accent } else { ui.text }))
                                                .when(hl, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                                                .child(text)
                                        }),
                                    ))
                                    .when_some(item.detail.clone(), |d, detail| {
                                        d.child(
                                            div()
                                                .ml_4()
                                                .px_1p5()
                                                .rounded_sm()
                                                .bg(c(ui.hover))
                                                .text_xs()
                                                .text_color(c(ui.text_muted))
                                                .child(detail),
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| this.confirm_ix(ix, cx)))
                            })
                            .collect()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .h(px(list_h)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::segments;

    #[test]
    fn highlight_segments() {
        assert_eq!(
            segments("Open File", &[0, 5]),
            vec![("O".into(), true), ("pen ".into(), false), ("F".into(), true), ("ile".into(), false)]
        );
    }
}
