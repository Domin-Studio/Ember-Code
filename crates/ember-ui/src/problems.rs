//! The Problems panel: every problem the language servers (and task output)
//! reported, grouped by file. Clicking one opens the file there.

use crate::editor::Severity;
use crate::lsp::{FileProblems, LspStore};
use crate::theme::{ActiveTheme, c};
use ember_i18n::{t, tf};
use ember_lsp::Encoding;
use ember_lsp::lsp_types::Range;
use gpui::{
    Context, Entity, EventEmitter, Render, SharedString, Subscription, UniformListScrollHandle, Window, div,
    prelude::*, px, svg, uniform_list,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const ROW_HEIGHT: f32 = 22.;

pub enum ProblemsEvent {
    /// Select `range` (in `encoding`) in the file at `path`.
    Open {
        path: PathBuf,
        range: Range,
        encoding: Encoding,
    },
    Close,
}

impl EventEmitter<ProblemsEvent> for ProblemsPanel {}

/// A row of the list: a file, or one of its problems.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    File(usize),
    Problem(usize, usize),
}

pub struct ProblemsPanel {
    lsp: Entity<LspStore>,
    root: Option<PathBuf>,
    files: Vec<FileProblems>,
    rows: Vec<Row>,
    /// Files whose problems are hidden.
    collapsed: HashSet<PathBuf>,
    scroll: UniformListScrollHandle,
    _lsp_changed: Subscription,
}

impl ProblemsPanel {
    pub fn new(lsp: Entity<LspStore>, cx: &mut Context<Self>) -> Self {
        let lsp_changed = cx.observe(&lsp, |this, _, cx| this.refresh(cx));
        let mut panel = Self {
            lsp,
            root: None,
            files: Vec::new(),
            rows: Vec::new(),
            collapsed: HashSet::new(),
            scroll: UniformListScrollHandle::new(),
            _lsp_changed: lsp_changed,
        };
        panel.refresh(cx);
        panel
    }

    /// Paths are shown relative to the open folder.
    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.root = root;
        self.collapsed.clear();
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let files = self.lsp.read(cx).problems();
        if files != self.files {
            self.files = files;
            self.rebuild_rows();
            cx.notify();
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        for (f, file) in self.files.iter().enumerate() {
            self.rows.push(Row::File(f));
            if !self.collapsed.contains(&file.path) {
                self.rows.extend((0..file.items.len()).map(|i| Row::Problem(f, i)));
            }
        }
    }

    fn toggle_file(&mut self, f: usize, cx: &mut Context<Self>) {
        let Some(path) = self.files.get(f).map(|f| f.path.clone()) else { return };
        if !self.collapsed.remove(&path) {
            self.collapsed.insert(path);
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn open(&mut self, f: usize, i: usize, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(f) else { return };
        let Some(p) = file.items.get(i) else { return };
        cx.emit(ProblemsEvent::Open { path: file.path.clone(), range: p.range, encoding: p.encoding });
    }

    fn relative<'a>(&self, path: &'a Path) -> &'a Path {
        self.root.as_deref().and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path)
    }

    /// The rows as text: a file's relative path, or "  message [line:col]".
    #[cfg(test)]
    pub(crate) fn rows_for_test(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|r| match *r {
                Row::File(f) => self.relative(&self.files[f].path).display().to_string().replace('\\', "/"),
                Row::Problem(f, i) => {
                    let p = &self.files[f].items[i];
                    format!("  {} [{}:{}]", p.message, p.range.start.line + 1, p.range.start.character + 1)
                }
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn click_row_for_test(&mut self, ix: usize, cx: &mut Context<Self>) {
        match self.rows[ix] {
            Row::File(f) => self.toggle_file(f, cx),
            Row::Problem(f, i) => self.open(f, i, cx),
        }
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ui = cx.theme().ui.clone();
        let row = div()
            .id(("problem-row", ix))
            .w_full()
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(ROW_HEIGHT))
            .pr_2()
            .text_sm()
            .cursor_pointer()
            .hover(|d| d.bg(c(ui.hover)));
        match self.rows[ix] {
            Row::File(f) => {
                let file = &self.files[f];
                let rel = self.relative(&file.path);
                let name = rel.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let dir = rel.parent().map(|p| p.display().to_string()).unwrap_or_default();
                let chevron = if self.collapsed.contains(&file.path) {
                    "icons/chevron-right.svg"
                } else {
                    "icons/chevron-down.svg"
                };
                row.pl_2()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_file(f, cx)))
                    .child(svg().path(chevron).size(px(12.)).flex_none().text_color(c(ui.text_muted)))
                    .child(div().flex_none().text_color(c(ui.text)).child(SharedString::from(name)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_xs()
                            .text_color(c(ui.text_muted))
                            .child(SharedString::from(dir)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_full()
                            .bg(c(ui.hover))
                            .text_xs()
                            .text_color(c(ui.text_muted))
                            .child(file.items.len().to_string()),
                    )
                    .into_any_element()
            }
            Row::Problem(f, i) => {
                let p = &self.files[f].items[i];
                let (glyph, color) = match p.severity {
                    Severity::Error => ("⊗", ui.error),
                    Severity::Warning => ("⚠", ui.warning),
                    Severity::Info => ("ⓘ", ui.info),
                };
                let first_line = p.message.lines().next().unwrap_or("").to_string();
                let at = tf(
                    "problems.position",
                    &[("line", &(p.range.start.line + 1)), ("col", &(p.range.start.character + 1))],
                );
                row.pl(px(30.))
                    .on_click(cx.listener(move |this, _, _, cx| this.open(f, i, cx)))
                    .child(div().flex_none().text_color(c(color)).child(glyph))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(c(ui.text))
                            .child(SharedString::from(first_line)),
                    )
                    .child(div().flex_none().text_xs().text_color(c(ui.text_muted)).child(at))
                    .into_any_element()
            }
        }
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let total: usize = self.files.iter().map(|f| f.items.len()).sum();
        div()
            .id("problems")
            .flex()
            .flex_col()
            .size_full()
            .bg(c(ui.panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(30.))
                    .flex_none()
                    .px_3()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(ui.text_muted))
                    .child(t("problems.title").to_uppercase())
                    .when(total > 0, |d| {
                        d.child(div().px_1p5().rounded_full().bg(c(ui.hover)).child(total.to_string()))
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("problems-close")
                            .p_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|d| d.bg(c(ui.hover)))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProblemsEvent::Close)))
                            .child(svg().path("icons/close.svg").size(px(14.)).text_color(c(ui.text_muted))),
                    ),
            )
            .child(div().flex_1().min_h_0().map(|body| {
                if self.rows.is_empty() {
                    body.px_4().py_2().text_sm().text_color(c(ui.text_muted)).child(t("problems.empty"))
                } else {
                    body.child(
                        uniform_list(
                            "problem-rows",
                            self.rows.len(),
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                range.map(|ix| this.render_row(ix, cx)).collect()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full(),
                    )
                }
            }))
    }
}
