//! File explorer: a lazily loaded tree rendered as a virtualized list.

use crate::theme::{ActiveTheme, c};
use ember_project::{Entry, Root};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString, UniformListScrollHandle,
    Window, div, prelude::*, px, svg, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub enum ExplorerEvent {
    OpenFile(PathBuf),
    Error(String),
}

impl EventEmitter<ExplorerEvent> for Explorer {}

struct Row {
    depth: usize,
    entry: Entry,
    expanded: bool,
}

pub struct Explorer {
    root: Option<Arc<Root>>,
    expanded: HashSet<PathBuf>,
    children: HashMap<PathBuf, Vec<Entry>>,
    rows: Vec<Row>,
    selected: Option<PathBuf>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl Explorer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            root: None,
            expanded: HashSet::new(),
            children: HashMap::new(),
            rows: Vec::new(),
            selected: None,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn set_root(&mut self, root: Arc<Root>, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.children.clear();
        self.selected = None;
        let path = root.path.clone();
        self.root = Some(root);
        self.load(&path, cx);
        self.rebuild();
        cx.notify();
    }

    /// Re-reads every loaded directory (until the file watcher lands in Phase 3).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let dirs: Vec<PathBuf> = self.children.keys().cloned().collect();
        self.children.clear();
        for dir in dirs {
            if dir.is_dir() {
                self.load(&dir, cx);
            } else {
                self.expanded.remove(&dir);
            }
        }
        self.rebuild();
        cx.notify();
    }

    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        if !path.starts_with(&root.path) {
            return;
        }
        let mut dir = path.parent();
        while let Some(d) = dir {
            if !d.starts_with(&root.path) || d == root.path {
                break;
            }
            if self.expanded.insert(d.to_path_buf()) && !self.children.contains_key(d) {
                self.load(d, cx);
            }
            dir = d.parent();
        }
        self.selected = Some(path.to_path_buf());
        self.rebuild();
        if let Some(ix) = self.rows.iter().position(|r| r.entry.path == path) {
            self.scroll.scroll_to_item(ix, gpui::ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn load(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let Some(root) = &self.root else { return };
        match root.read_dir(dir) {
            Ok(entries) => {
                self.children.insert(dir.to_path_buf(), entries);
            }
            Err(e) => cx.emit(ExplorerEvent::Error(e.to_string())),
        }
    }

    fn rebuild(&mut self) {
        self.rows.clear();
        let Some(root) = &self.root else { return };
        let mut stack: Vec<(usize, &Entry)> = Vec::new();
        if let Some(top) = self.children.get(&root.path) {
            stack.extend(top.iter().rev().map(|e| (0, e)));
        }
        while let Some((depth, entry)) = stack.pop() {
            let expanded = entry.is_dir && self.expanded.contains(&entry.path);
            self.rows.push(Row { depth, entry: entry.clone(), expanded });
            if expanded && let Some(kids) = self.children.get(&entry.path) {
                stack.extend(kids.iter().rev().map(|e| (depth + 1, e)));
            }
        }
    }

    fn click(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else { return };
        let path = row.entry.path.clone();
        self.selected = Some(path.clone());
        if row.entry.is_dir {
            if !self.expanded.remove(&path) {
                self.expanded.insert(path.clone());
                if !self.children.contains_key(&path) {
                    self.load(&path, cx);
                }
            }
            self.rebuild();
        } else {
            cx.emit(ExplorerEvent::OpenFile(path));
        }
        cx.notify();
    }
}

impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let title: SharedString = self.root.as_ref().map(|r| r.name().to_uppercase()).unwrap_or_default().into();
        div()
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(30.))
                    .px_3()
                    .text_xs()
                    .text_color(c(ui.text_muted))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                    .child(
                        div()
                            .id("refresh")
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(ui.hover)))
                            .child(svg().path("icons/refresh.svg").size(px(14.)).text_color(c(ui.text_muted)))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(
                uniform_list(
                    "explorer-rows",
                    self.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let ui = cx.theme().ui.clone();
                        range
                            .map(|ix| {
                                let row = &this.rows[ix];
                                let selected = this.selected.as_ref() == Some(&row.entry.path);
                                let icon = match (row.entry.is_dir, row.expanded) {
                                    (true, true) => "icons/folder-open.svg",
                                    (true, false) => "icons/folder.svg",
                                    _ => "icons/file.svg",
                                };
                                let text_color = if row.entry.is_ignored { ui.text_disabled } else { ui.text };
                                div()
                                    .id(ix)
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .h(px(22.))
                                    .pl(px(8. + row.depth as f32 * 14.))
                                    .pr_2()
                                    .cursor_pointer()
                                    .text_color(c(text_color))
                                    .when(selected, |d| d.bg(c(ui.list_selected)))
                                    .hover(|d| d.bg(c(ui.hover)))
                                    .child(div().w(px(14.)).flex_none().when(row.entry.is_dir, |d| {
                                        d.child(
                                            svg()
                                                .path(if row.expanded {
                                                    "icons/chevron-down.svg"
                                                } else {
                                                    "icons/chevron-right.svg"
                                                })
                                                .size(px(12.))
                                                .text_color(c(ui.text_muted)),
                                        )
                                    }))
                                    .child(
                                        svg().path(icon).size(px(14.)).flex_none().text_color(c(if row.entry.is_dir {
                                            ui.accent
                                        } else {
                                            ui.text_muted
                                        })),
                                    )
                                    .child(div().overflow_hidden().whitespace_nowrap().child(row.entry.name.clone()))
                                    .on_click(cx.listener(move |this, _, _, cx| this.click(ix, cx)))
                            })
                            .collect()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .flex_1(),
            )
    }
}
