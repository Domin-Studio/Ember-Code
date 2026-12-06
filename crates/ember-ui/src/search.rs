//! The Search side panel: find text across the open folder (Ctrl+Shift+F).

use crate::input::{InputEvent, TextInput};
use crate::theme::{ActiveTheme, c};
use ember_search::{FileMatches, Summary};
use ember_text::SearchQuery;
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, KeyBinding, Render,
    SharedString, StyledText, Subscription, Task, UniformListScrollHandle, Window, actions, div, prelude::*, px, svg,
    uniform_list,
};
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

actions!(project_search, [RunSearch, ToggleCase, ToggleWholeWord, ToggleRegex]);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("ProjectSearch");
    cx.bind_keys([
        KeyBinding::new("enter", RunSearch, ctx),
        KeyBinding::new("alt-c", ToggleCase, ctx),
        KeyBinding::new("alt-w", ToggleWholeWord, ctx),
        KeyBinding::new("alt-r", ToggleRegex, ctx),
    ]);
}

/// Typing pauses this long before a search starts.
const DEBOUNCE: Duration = Duration::from_millis(250);

pub enum SearchEvent {
    /// Open `path` and select `columns` on 0-based `line`.
    Open { path: PathBuf, line: usize, columns: Range<usize> },
}

#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Line(usize, usize),
}

pub struct SearchPanel {
    query: Entity<TextInput>,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    root: Option<PathBuf>,
    files: Option<Arc<Vec<PathBuf>>>,
    results: Vec<FileMatches>,
    collapsed: HashSet<PathBuf>,
    rows: Vec<Row>,
    summary: Option<Summary>,
    searching: bool,
    error: Option<String>,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
    debounce: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchPanel {}

impl Focusable for SearchPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SearchPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| TextInput::new("Search", cx));
        let sub = cx.subscribe(&query, |this, _, _: &InputEvent, cx| this.schedule(cx));
        Self {
            query,
            case_sensitive: false,
            whole_word: false,
            regex: false,
            root: None,
            files: None,
            results: Vec::new(),
            collapsed: HashSet::new(),
            rows: Vec::new(),
            summary: None,
            searching: false,
            error: None,
            cancel: Arc::default(),
            task: None,
            debounce: None,
            scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subs: vec![sub],
        }
    }

    /// The folder's file index changed (folder opened, files added/removed).
    pub fn set_files(&mut self, root: Option<PathBuf>, files: Option<Arc<Vec<PathBuf>>>, cx: &mut Context<Self>) {
        let root_changed = self.root != root;
        self.root = root;
        self.files = files;
        if root_changed {
            self.clear(cx);
        }
        if !self.query.read(cx).text().is_empty() && self.files.is_some() && (root_changed || self.summary.is_none()) {
            self.run(cx);
        }
    }

    pub fn focus_query(&mut self, seed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |q, cx| match seed {
            Some(s) if !s.is_empty() => q.set_text(&s, cx),
            _ => q.select_all_text(cx),
        });
        window.focus(&self.query.focus_handle(cx));
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.task = None;
        self.results.clear();
        self.rows.clear();
        self.summary = None;
        self.searching = false;
        self.error = None;
        cx.notify();
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.run(cx)).ok();
        }));
    }

    fn run_action(&mut self, _: &RunSearch, _: &mut Window, cx: &mut Context<Self>) {
        self.debounce = None;
        self.run(cx);
    }

    /// Starts a new search, cancelling any running one.
    pub fn run(&mut self, cx: &mut Context<Self>) {
        self.clear(cx);
        let query = SearchQuery {
            pattern: self.query.read(cx).text().to_string(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
        };
        let search = match query.compile() {
            Ok(Some(s)) => s,
            Ok(None) => return,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let Some(files) = self.files.clone() else {
            self.error = Some(if self.root.is_some() { "Indexing files…" } else { "Open a folder to search" }.into());
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.searching = true;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<FileMatches>();
        let worker = cx.background_spawn(async move {
            ember_search::search_files(&files, &search, &cancel, &|f| {
                let _ = tx.unbounded_send(f);
            })
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            // Results arrive as files finish; the channel closes when the worker is done.
            while let Some(file) = rx.next().await {
                if this.update(cx, |this, cx| this.add_result(file, cx)).is_err() {
                    return;
                }
            }
            let summary = worker.await;
            this.update(cx, |this, cx| {
                this.summary = Some(summary);
                this.searching = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn add_result(&mut self, file: FileMatches, cx: &mut Context<Self>) {
        let at = self.results.partition_point(|f| f.path < file.path);
        self.results.insert(at, file);
        self.rebuild_rows();
        cx.notify();
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        for (fi, f) in self.results.iter().enumerate() {
            self.rows.push(Row::File(fi));
            if !self.collapsed.contains(&f.path) {
                self.rows.extend((0..f.lines.len()).map(|li| Row::Line(fi, li)));
            }
        }
    }

    fn toggle(&mut self, which: fn(&mut Self) -> &mut bool, cx: &mut Context<Self>) {
        let flag = which(self);
        *flag = !*flag;
        self.run(cx);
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

    fn status(&self) -> (String, bool) {
        if let Some(e) = &self.error {
            return (e.clone(), e != "Indexing files…" && e != "Open a folder to search");
        }
        let total: usize = self.results.iter().map(FileMatches::match_count).sum();
        let files = self.results.len();
        let plural = |n: usize, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
        match (&self.summary, self.searching) {
            (_, true) => (format!("Searching… {} in {}", plural(total, "result"), plural(files, "file")), false),
            (Some(s), false) if s.matches == 0 => ("No results".into(), false),
            (Some(s), false) => {
                let mut msg = format!("{} in {}", plural(s.matches, "result"), plural(s.files_with_matches, "file"));
                if s.truncated {
                    msg.push_str(" (stopped at the limit; refine the search)");
                }
                (msg, false)
            }
            (None, false) => (String::new(), false),
        }
    }

    fn relative(&self, path: &Path) -> (String, String) {
        let rel = self.root.as_deref().and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path);
        let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dir = rel.parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        (name, dir)
    }

    fn click_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        match self.rows.get(ix).copied() {
            Some(Row::File(fi)) => {
                let path = self.results[fi].path.clone();
                if !self.collapsed.remove(&path) {
                    self.collapsed.insert(path);
                }
                self.rebuild_rows();
                cx.notify();
            }
            Some(Row::Line(fi, li)) => {
                let f = &self.results[fi];
                let l = &f.lines[li];
                cx.emit(SearchEvent::Open { path: f.path.clone(), line: l.line, columns: l.columns[0].clone() });
            }
            None => {}
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_state(&self) -> (usize, usize, bool, Option<String>) {
        let total = self.results.iter().map(FileMatches::match_count).sum();
        (self.results.len(), total, self.searching, self.error.clone())
    }

    #[cfg(test)]
    pub(crate) fn click_row_for_test(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.click_row(ix, cx);
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ui = cx.theme().ui.clone();
        let match_bg = cx.theme().editor.find_match;
        let base = div()
            .id(("search-row", ix))
            .flex()
            .items_center()
            .gap_1()
            .h(px(22.))
            .pr_2()
            .cursor_pointer()
            .hover(|d| d.bg(c(ui.hover)))
            .on_click(cx.listener(move |this, _, _, cx| this.click_row(ix, cx)));
        match self.rows[ix] {
            Row::File(fi) => {
                let f = &self.results[fi];
                let collapsed = self.collapsed.contains(&f.path);
                let (name, dir) = self.relative(&f.path);
                base.pl_2()
                    .child(
                        svg()
                            .path(if collapsed { "icons/chevron-right.svg" } else { "icons/chevron-down.svg" })
                            .size(px(12.))
                            .flex_none()
                            .text_color(c(ui.text_muted)),
                    )
                    .child(svg().path("icons/file.svg").size(px(14.)).flex_none().text_color(c(ui.text_muted)))
                    .child(div().flex_none().child(name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(c(ui.text_muted))
                            .child(dir),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_md()
                            .text_xs()
                            .bg(c(ui.hover))
                            .text_color(c(ui.text_muted))
                            .child(f.match_count().to_string()),
                    )
                    .into_any_element()
            }
            Row::Line(fi, li) => {
                let l = &self.results[fi].lines[li];
                // Highlight matches (char columns → byte ranges in the shown text).
                let byte_at = |col: usize| {
                    let local = col.saturating_sub(l.text_offset);
                    l.text.char_indices().nth(local).map_or(l.text.len(), |(b, _)| b)
                };
                let shown = l.text.trim_end().to_string();
                let highlights: Vec<(Range<usize>, HighlightStyle)> = l
                    .columns
                    .iter()
                    .filter(|r| r.start >= l.text_offset)
                    .map(|r| (byte_at(r.start).min(shown.len())..byte_at(r.end).min(shown.len()), r))
                    .filter(|(b, _)| b.start < b.end)
                    .map(|(b, _)| {
                        (b, HighlightStyle { background_color: Some(c(match_bg).into()), ..Default::default() })
                    })
                    .collect();
                base.pl(px(34.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(36.))
                            .text_xs()
                            .text_color(c(ui.text_muted))
                            .child((l.line + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(StyledText::new(SharedString::from(shown)).with_highlights(highlights)),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for SearchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let (status, is_error) = self.status();
        let toggle = |id: &'static str, label: &'static str, on: bool| {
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
        };
        div()
            .key_context("ProjectSearch")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::run_action))
            .on_action(cx.listener(Self::toggle_case))
            .on_action(cx.listener(Self::toggle_word))
            .on_action(cx.listener(Self::toggle_regex))
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .px_3()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(ui.text_muted))
                    .child("SEARCH"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .child(div().flex_1().min_w_0().child(self.query.clone()))
                    .child(
                        toggle("ps-case", "Aa", self.case_sensitive)
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_case(&ToggleCase, w, cx))),
                    )
                    .child(
                        toggle("ps-word", "ab", self.whole_word)
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_word(&ToggleWholeWord, w, cx))),
                    )
                    .child(
                        toggle("ps-regex", ".*", self.regex)
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_regex(&ToggleRegex, w, cx))),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .text_xs()
                    .text_color(c(if is_error { ui.error } else { ui.text_muted }))
                    .child(SharedString::from(status)),
            )
            .child(
                uniform_list(
                    "search-results",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| range.map(|ix| this.render_row(ix, cx)).collect()),
                )
                .track_scroll(self.scroll.clone())
                .flex_1(),
            )
    }
}
