//! File explorer: a lazily loaded tree rendered as a virtualized list, with a
//! context menu for creating, renaming, deleting and revealing entries.

use crate::input::TextInput;
use crate::theme::{ActiveTheme, c};
use ember_i18n::{t, tf};
use ember_project::{Entry, Root};
use gpui::{
    App, ClipboardItem, Context, Corner, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, Pixels, Point, PromptLevel, Render, SharedString, Subscription,
    UniformListScrollHandle, Window, actions, anchored, deferred, div, prelude::*, px, svg, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

actions!(
    explorer,
    [NewFile, NewFolder, Rename, Delete, CopyPath, CopyRelativePath, RevealInOs, ConfirmEdit, CancelEdit]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f2", Rename, Some("Explorer")),
        KeyBinding::new("delete", Delete, Some("Explorer")),
        KeyBinding::new("enter", ConfirmEdit, Some("ExplorerEdit")),
        KeyBinding::new("escape", CancelEdit, Some("ExplorerEdit")),
    ]);
}

pub enum ExplorerEvent {
    OpenFile(PathBuf),
    /// A file or folder was renamed; open editors under `from` must follow.
    Renamed {
        from: PathBuf,
        to: PathBuf,
    },
    Error(String),
}

impl EventEmitter<ExplorerEvent> for Explorer {}

struct Row {
    depth: usize,
    entry: Entry,
    expanded: bool,
}

/// A file or folder being dragged in the explorer (also its drag preview).
#[derive(Clone)]
pub struct DraggedEntry {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

impl Render for DraggedEntry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(c(ui.surface_raised))
            .border_1()
            .border_color(c(ui.accent))
            .shadow_md()
            .text_sm()
            .text_color(c(ui.text))
            .map(|d| {
                if self.is_dir {
                    d.child(svg().path("icons/folder.svg").size(px(14.)).text_color(c(ui.accent)))
                } else {
                    d.child(crate::ui_kit::file_icon(&self.name, 14.))
                }
            })
            .child(self.name.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    NewFile,
    NewFolder,
    Rename,
}

/// An inline name field for a new entry or a rename.
struct NameEdit {
    kind: EditKind,
    /// Folder the new entry goes into, or the entry being renamed.
    target: PathBuf,
    input: Entity<TextInput>,
    _blur: Subscription,
}

struct Menu {
    position: Point<Pixels>,
    /// The entry right-clicked, or `None` for the empty area (the root).
    target: Option<PathBuf>,
}

pub struct Explorer {
    root: Option<Arc<Root>>,
    expanded: HashSet<PathBuf>,
    children: HashMap<PathBuf, Vec<Entry>>,
    rows: Vec<Row>,
    selected: Option<PathBuf>,
    editing: Option<NameEdit>,
    menu: Option<Menu>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    git: Option<(Entity<crate::git::GitModel>, Subscription)>,
}

impl Explorer {
    /// Shows Git status colours and badges from `git`.
    pub fn set_git(&mut self, git: Entity<crate::git::GitModel>, cx: &mut Context<Self>) {
        let sub = cx.observe(&git, |_, _, cx| cx.notify());
        self.git = Some((git, sub));
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            root: None,
            expanded: HashSet::new(),
            children: HashMap::new(),
            rows: Vec::new(),
            selected: None,
            editing: None,
            menu: None,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            git: None,
        }
    }

    pub fn set_root(&mut self, root: Arc<Root>, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.children.clear();
        self.selected = None;
        self.editing = None;
        self.menu = None;
        let path = root.path.clone();
        self.root = Some(root);
        self.load(&path, cx);
        self.rebuild();
        cx.notify();
    }

    /// Re-reads every loaded directory.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let dirs: Vec<PathBuf> = self.children.keys().cloned().collect();
        self.reload_dirs(dirs, cx);
    }

    /// Re-reads the given directories if they are loaded (used by the file watcher).
    pub fn reload_dirs(&mut self, dirs: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        let mut changed = false;
        for dir in dirs {
            if !self.children.contains_key(&dir) {
                continue;
            }
            changed = true;
            if dir.is_dir() {
                self.load(&dir, cx);
            } else {
                self.children.remove(&dir);
                self.expanded.remove(&dir);
            }
        }
        if changed {
            if self.selected.as_ref().is_some_and(|p| !p.exists()) {
                self.selected = None;
            }
            self.rebuild();
            cx.notify();
        }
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

    fn entry(&self, path: &Path) -> Option<&Entry> {
        self.rows.iter().map(|r| &r.entry).find(|e| e.path == path)
    }

    /// The folder a "new" command applies to: the given/selected folder, the
    /// parent of the given/selected file, or the root.
    fn target_dir(&self, target: Option<&Path>) -> Option<PathBuf> {
        let root = self.root.as_ref()?;
        let Some(path) = target.or(self.selected.as_deref()) else { return Some(root.path.clone()) };
        match self.entry(path) {
            Some(e) if e.is_dir => Some(e.path.clone()),
            Some(e) => e.path.parent().map(Path::to_path_buf),
            None => Some(root.path.clone()),
        }
    }

    // ------------------------------------------------------------ context menu

    fn open_menu(&mut self, target: Option<PathBuf>, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(p) = &target {
            self.selected = Some(p.clone());
        }
        self.menu = Some(Menu { position, target });
        cx.notify();
    }

    /// The menu's target if a menu is open (closing it), otherwise the selection.
    fn command_target(&mut self) -> Option<PathBuf> {
        match self.menu.take() {
            Some(m) => m.target,
            None => self.selected.clone(),
        }
    }

    // ------------------------------------------------------------ inline name editing

    fn start_edit(&mut self, kind: EditKind, target: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let initial = match kind {
            EditKind::Rename => target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            _ => String::new(),
        };
        if kind != EditKind::Rename && self.root.as_ref().is_some_and(|r| r.path != target) {
            // Open the folder so the new row appears inside it.
            if self.expanded.insert(target.clone()) && !self.children.contains_key(&target) {
                self.load(&target, cx);
            }
            self.rebuild();
        }
        let placeholder = if kind == EditKind::NewFolder { t("explorer.folder_name") } else { t("explorer.file_name") };
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder, cx);
            input.set_text(&initial, cx);
            // When renaming, select the name without its extension.
            if let Some(dot) = initial.rfind('.').filter(|&d| d > 0) {
                input.select_range(0..dot, cx);
            }
            input
        });
        let focus = input.focus_handle(cx);
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            // Clicking elsewhere cancels; Enter is the only way to commit.
            this.editing = None;
            cx.notify();
        });
        window.focus(&focus);
        self.editing = Some(NameEdit { kind, target, input, _blur: blur });
        cx.notify();
    }

    fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.command_target();
        if let Some(dir) = self.target_dir(target.as_deref()) {
            self.start_edit(EditKind::NewFile, dir, window, cx);
        }
    }

    fn new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.command_target();
        if let Some(dir) = self.target_dir(target.as_deref()) {
            self.start_edit(EditKind::NewFolder, dir, window, cx);
        }
    }

    /// Drag & drop: moves `from` into the folder `dir` (tabs follow, like a rename).
    pub(crate) fn move_entry(&mut self, from: PathBuf, dir: PathBuf, cx: &mut Context<Self>) {
        match ember_project::move_into(&from, &dir) {
            Ok(to) if to == from => {}
            Ok(to) => {
                let old_parent = from.parent().map(Path::to_path_buf);
                cx.emit(ExplorerEvent::Renamed { from, to: to.clone() });
                self.expanded.insert(dir.clone());
                self.reload_dirs(old_parent.into_iter().chain([dir]), cx);
                self.selected = Some(to);
                cx.notify();
            }
            Err(e) => cx.emit(ExplorerEvent::Error(e.to_string())),
        }
    }

    fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.command_target().filter(|p| self.entry(p).is_some()) {
            self.start_edit(EditKind::Rename, path, window, cx);
        }
    }

    fn cancel_edit(&mut self, _: &CancelEdit, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn confirm_edit(&mut self, _: &ConfirmEdit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.editing.take() else { return };
        window.focus(&self.focus_handle);
        let name = edit.input.read(cx).text().trim().to_string();
        let original = edit.target.file_name().map(|n| n.to_string_lossy().into_owned());
        if name.is_empty() || (edit.kind == EditKind::Rename && original.as_deref() == Some(name.as_str())) {
            cx.notify();
            return;
        }
        let result = match edit.kind {
            EditKind::NewFile => ember_project::create_file(&edit.target, &name),
            EditKind::NewFolder => ember_project::create_dir(&edit.target, &name),
            EditKind::Rename => ember_project::rename(&edit.target, &name),
        };
        match result {
            Ok(path) => {
                let parent = path.parent().map(Path::to_path_buf);
                if edit.kind == EditKind::Rename {
                    // Keep a renamed folder open under its new name.
                    if self.expanded.remove(&edit.target) {
                        self.expanded.insert(path.clone());
                    }
                    let stale: Vec<PathBuf> =
                        self.children.keys().filter(|k| k.starts_with(&edit.target)).cloned().collect();
                    for k in stale {
                        self.children.remove(&k);
                    }
                    if path.is_dir() && self.expanded.contains(&path) {
                        self.load(&path, cx);
                    }
                    cx.emit(ExplorerEvent::Renamed { from: edit.target.clone(), to: path.clone() });
                }
                self.reload_dirs(parent, cx);
                self.reveal(&path, cx);
                if edit.kind == EditKind::NewFile {
                    cx.emit(ExplorerEvent::OpenFile(path));
                }
            }
            Err(e) => cx.emit(ExplorerEvent::Error(e.to_string())),
        }
        cx.notify();
    }

    // ------------------------------------------------------------ other commands

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.command_target().filter(|p| self.entry(p).is_some()) else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let bin = if cfg!(windows) { t("explorer.recycle_bin") } else { t("explorer.trash") };
        let confirm = tf("explorer.move_to", &[("bin", &bin)]);
        let answer = window.prompt(
            PromptLevel::Warning,
            &tf("explorer.move_prompt", &[("name", &name), ("bin", &bin)]),
            Some(t("explorer.restore_hint")),
            &[confirm.as_str(), t("common.cancel")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let target = path.clone();
            let result = cx.background_spawn(async move { ember_project::move_to_trash(&target) }).await;
            this.update(cx, |this, cx| match result {
                Ok(()) => this.reload_dirs(path.parent().map(Path::to_path_buf), cx),
                Err(e) => cx.emit(ExplorerEvent::Error(e.to_string())),
            })
            .ok();
        })
        .detach();
    }

    fn copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let target = self.command_target().or_else(|| self.root.as_ref().map(|r| r.path.clone()));
        if let Some(p) = target {
            cx.write_to_clipboard(ClipboardItem::new_string(p.display().to_string()));
        }
    }

    fn copy_relative_path(&mut self, _: &CopyRelativePath, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(p), Some(root)) = (self.command_target(), self.root.clone()) else { return };
        if let Ok(rel) = p.strip_prefix(&root.path) {
            cx.write_to_clipboard(ClipboardItem::new_string(rel.to_string_lossy().replace('\\', "/")));
        }
    }

    fn reveal_in_os(&mut self, _: &RevealInOs, _: &mut Window, cx: &mut Context<Self>) {
        let target = self.command_target().or_else(|| self.root.as_ref().map(|r| r.path.clone()));
        if let Some(p) = target {
            cx.reveal_path(&p);
        }
    }

    #[cfg(test)]
    pub(crate) fn debug_rows(&self) -> Vec<String> {
        self.rows.iter().map(|r| format!("{}{}", "  ".repeat(r.depth), r.entry.name)).collect()
    }

    #[cfg(test)]
    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Where the inline name field appears in the list.
    fn edit_slot(&self) -> Option<EditSlot> {
        let edit = self.editing.as_ref()?;
        let root = self.root.as_ref()?;
        if edit.kind == EditKind::Rename {
            return self.rows.iter().position(|r| r.entry.path == edit.target).map(EditSlot::Replace);
        }
        if edit.target == root.path {
            return Some(EditSlot::Insert(0, 0));
        }
        let ix = self.rows.iter().position(|r| r.entry.path == edit.target)?;
        Some(EditSlot::Insert(ix + 1, self.rows[ix].depth + 1))
    }

    fn render_menu(&self, menu: &Menu, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let on_entry = menu.target.is_some();
        let item = |id: &'static str, label: &'static str, keys: Option<&'static str>| {
            div()
                .id(id)
                .flex()
                .justify_between()
                .gap_6()
                .px_3()
                .py_1()
                .mx_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(c(ui.list_selected)))
                .child(label)
                .when_some(keys, |d, k| d.child(div().text_color(c(ui.text_muted)).child(k)))
        };
        let separator = || div().my_1().h(px(1.)).bg(c(ui.border));
        let reveal_label = if cfg!(windows) { t("explorer.reveal_windows") } else { t("explorer.reveal_other") };
        let seq = (f32::from(menu.position.x) as usize) * 7919 + f32::from(menu.position.y) as usize;
        deferred(
            anchored().position(menu.position).anchor(Corner::TopLeft).snap_to_window().child(crate::ui_kit::appear(
                div()
                    .id("explorer-menu")
                    .occlude()
                    .min_w(px(220.))
                    .py_1()
                    .rounded_md()
                    .bg(c(ui.surface_raised))
                    .border_1()
                    .border_color(c(ui.border))
                    .shadow_lg()
                    .text_sm()
                    .text_color(c(ui.text))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
                    .child(
                        item("m-new-file", t("explorer.new_file"), None)
                            .on_click(cx.listener(|this, _, w, cx| this.new_file(&NewFile, w, cx))),
                    )
                    .child(
                        item("m-new-folder", t("explorer.new_folder"), None)
                            .on_click(cx.listener(|this, _, w, cx| this.new_folder(&NewFolder, w, cx))),
                    )
                    .child(separator())
                    .when(on_entry, |d| {
                        d.child(
                            item("m-rename", t("explorer.rename"), Some("F2"))
                                .on_click(cx.listener(|this, _, w, cx| this.rename(&Rename, w, cx))),
                        )
                        .child(
                            item("m-delete", t("explorer.delete"), Some("Del"))
                                .on_click(cx.listener(|this, _, w, cx| this.delete(&Delete, w, cx))),
                        )
                        .child(separator())
                    })
                    .child(
                        item("m-copy-path", t("explorer.copy_path"), None)
                            .on_click(cx.listener(|this, _, w, cx| this.copy_path(&CopyPath, w, cx))),
                    )
                    .when(on_entry, |d| {
                        d.child(
                            item("m-copy-rel", t("explorer.copy_relative"), None).on_click(
                                cx.listener(|this, _, w, cx| this.copy_relative_path(&CopyRelativePath, w, cx)),
                            ),
                        )
                    })
                    .child(
                        item("m-reveal", reveal_label, None)
                            .on_click(cx.listener(|this, _, w, cx| this.reveal_in_os(&RevealInOs, w, cx))),
                    ),
                ("explorer-menu-in", seq),
            )),
        )
        .with_priority(1)
    }
}

enum EditSlot {
    /// A new row inserted at this list index, at this depth.
    Insert(usize, usize),
    /// The row at this index shows the field instead of its name.
    Replace(usize),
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
        let row_count = self.rows.len() + usize::from(matches!(self.edit_slot(), Some(EditSlot::Insert(..))));
        let header_button = |id: &'static str, icon: &'static str, tip: &'static str| {
            div()
                .id(id)
                .tooltip(crate::ui_kit::tooltip(t(tip), None))
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(c(ui.hover)))
                .child(svg().path(icon).size(px(14.)).text_color(c(ui.text_muted)))
        };
        div()
            .key_context("Explorer")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::copy_relative_path))
            .on_action(cx.listener(Self::reveal_in_os))
            .on_action(cx.listener(Self::confirm_edit))
            .on_action(cx.listener(Self::cancel_edit))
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
                    .when(self.root.is_some(), |d| {
                        d.child(
                            div()
                                .flex()
                                .gap_0p5()
                                .child(
                                    header_button("new-file", "icons/file-plus.svg", "explorer.new_file")
                                        .on_click(cx.listener(|this, _, w, cx| this.new_file(&NewFile, w, cx))),
                                )
                                .child(
                                    header_button("new-folder", "icons/folder-plus.svg", "explorer.new_folder")
                                        .on_click(cx.listener(|this, _, w, cx| this.new_folder(&NewFolder, w, cx))),
                                )
                                .child(
                                    header_button("refresh", "icons/refresh.svg", "tip.refresh")
                                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .id("explorer-body")
                    .flex_1()
                    .min_h_0()
                    // Empty space below the tree is the folder itself.
                    .drag_over::<DraggedEntry>(|style, _, _, cx| style.bg(c(cx.theme().ui.accent.with_alpha(0x14))))
                    .on_drop(cx.listener(|this, d: &DraggedEntry, _, cx| {
                        if let Some(root) = this.root.as_ref().map(|r| r.path.clone()) {
                            this.move_entry(d.path.clone(), root, cx)
                        }
                    }))
                    .on_drop(cx.listener(|_, paths: &ExternalPaths, _, cx| {
                        for p in paths.paths().iter().filter(|p| p.is_file()) {
                            cx.emit(ExplorerEvent::OpenFile(p.clone()));
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| this.open_menu(None, ev.position, cx)),
                    )
                    .child(
                        uniform_list(
                            "explorer-rows",
                            row_count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range.map(|ix| this.render_row(ix, cx)).collect()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full(),
                    ),
            )
            .when_some(self.menu.as_ref(), |d, menu| d.child(self.render_menu(menu, cx)))
    }
}

impl Explorer {
    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ui = cx.theme().ui.clone();
        let slot = self.edit_slot();
        // Map the list index to a row index around an inserted edit row.
        let row_ix = match slot {
            Some(EditSlot::Insert(at, _)) if ix == at => None,
            Some(EditSlot::Insert(at, _)) if ix > at => Some(ix - 1),
            _ => Some(ix),
        };
        let Some(row_ix) = row_ix else {
            let (Some(edit), Some(EditSlot::Insert(_, depth))) = (self.editing.as_ref(), slot) else {
                return div().into_any_element();
            };
            let icon = if edit.kind == EditKind::NewFolder { "icons/folder.svg" } else { "icons/file.svg" };
            return div()
                .id(("edit-row", ix))
                .key_context("ExplorerEdit")
                .flex()
                .items_center()
                .gap_1()
                .h(px(26.))
                .pl(px(22. + depth as f32 * 14.))
                .pr_2()
                .child(svg().path(icon).size(px(14.)).flex_none().text_color(c(ui.text_muted)))
                .child(div().flex_1().min_w_0().child(edit.input.clone()))
                .into_any_element();
        };
        let row = &self.rows[row_ix];
        let renaming = matches!(slot, Some(EditSlot::Replace(r)) if r == row_ix);
        let selected = self.selected.as_ref() == Some(&row.entry.path);
        let icon = match (row.entry.is_dir, row.expanded) {
            (true, true) => "icons/folder-open.svg",
            (true, false) => "icons/folder.svg",
            _ => "icons/file.svg",
        };
        let change = self.git.as_ref().and_then(|(g, _)| g.read(cx).change_for(&row.entry.path, row.entry.is_dir));
        let text_color = match change {
            _ if row.entry.is_ignored => ui.text_disabled,
            Some(ch) => crate::git::change_color(ch, &ui),
            None => ui.text,
        };
        let path = row.entry.path.clone();
        // Dropping on a folder moves into it; on a file, into the file's folder.
        let drop_dir = if row.entry.is_dir {
            row.entry.path.clone()
        } else {
            row.entry.path.parent().map(Path::to_path_buf).unwrap_or_default()
        };
        let dragged =
            DraggedEntry { path: row.entry.path.clone(), name: row.entry.name.clone(), is_dir: row.entry.is_dir };
        let name: gpui::AnyElement = match (&self.editing, renaming) {
            (Some(edit), true) => {
                div().key_context("ExplorerEdit").flex_1().min_w_0().child(edit.input.clone()).into_any_element()
            }
            _ => div().overflow_hidden().whitespace_nowrap().child(row.entry.name.clone()).into_any_element(),
        };
        div()
            .id(("row", ix))
            .debug_selector({
                let name = row.entry.name.clone();
                move || format!("explorer-row-{name}")
            })
            .on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
            .drag_over::<DraggedEntry>(|style, _, _, cx| style.bg(c(cx.theme().ui.accent.with_alpha(0x33))))
            .on_drop(cx.listener(move |this, d: &DraggedEntry, _, cx| {
                cx.stop_propagation();
                this.move_entry(d.path.clone(), drop_dir.clone(), cx)
            }))
            .flex()
            .items_center()
            .gap_1()
            .h(px(if renaming { 26. } else { 22. }))
            .pl(px(8. + row.depth as f32 * 14.))
            .pr_2()
            .cursor_pointer()
            .text_color(c(text_color))
            .when(selected, |d| d.bg(c(ui.list_selected)))
            .hover(|d| d.bg(c(ui.hover)))
            .child(div().w(px(14.)).flex_none().when(row.entry.is_dir, |d| {
                d.child(
                    svg()
                        .path(if row.expanded { "icons/chevron-down.svg" } else { "icons/chevron-right.svg" })
                        .size(px(12.))
                        .text_color(c(ui.text_muted)),
                )
            }))
            .map(|d| {
                if row.entry.is_dir {
                    d.child(svg().path(icon).size(px(14.)).flex_none().text_color(c(ui.accent)))
                } else {
                    d.child(crate::ui_kit::file_icon(&row.entry.name, 14.))
                }
            })
            .child(name)
            .child(div().flex_1())
            .when_some(change.filter(|_| !renaming), |d, ch| {
                d.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(crate::git::change_color(ch, &ui)))
                        .child(if row.entry.is_dir { "•" } else { ch.letter() }),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.click(row_ix, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_menu(Some(path.clone()), ev.position, cx);
                }),
            )
            .into_any_element()
    }
}
