//! Git in the workbench: a shared model (repository + status) and the
//! Source Control panel. All git commands run on background threads.

use crate::input::{InputEvent, TextInput};
use crate::theme::{ActiveTheme, c};
use ember_git::{Change, Entry, Repo, Status};
use ember_i18n::{t, tf};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, PromptLevel, Render,
    SharedString, Subscription, Task, Window, actions, div, prelude::*, px,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

actions!(source_control, [Commit]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("ctrl-enter", Commit, Some("SourceControl"))]);
}

// ------------------------------------------------------------------ model

pub enum GitEvent {
    Notice(String, bool),
}

/// The repository of the open folder and its last known status.
pub struct GitModel {
    pub repo: Option<Arc<Repo>>,
    pub status: Option<Arc<Status>>,
    /// Change per file, and the most important change under each folder.
    files: HashMap<PathBuf, Change>,
    folders: HashMap<PathBuf, Change>,
    busy: Option<String>,
    refresh: Option<Task<()>>,
    refresh_again: bool,
}

impl EventEmitter<GitEvent> for GitModel {}

/// How strongly a change should show on a folder (higher wins).
fn weight(c: Change) -> u8 {
    match c {
        Change::Conflicted => 5,
        Change::Modified | Change::Deleted | Change::Renamed | Change::TypeChanged => 4,
        Change::Added | Change::Copied => 3,
        Change::Untracked => 2,
        Change::Unmodified => 0,
    }
}

impl GitModel {
    pub fn new() -> Self {
        Self {
            repo: None,
            status: None,
            files: HashMap::new(),
            folders: HashMap::new(),
            busy: None,
            refresh: None,
            refresh_again: false,
        }
    }

    /// Looks for a repository at `folder` (in the background) and loads its status.
    pub fn open(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        self.repo = None;
        self.status = None;
        self.files.clear();
        self.folders.clear();
        cx.notify();
        let Some(folder) = folder else { return };
        cx.spawn(async move |this, cx| {
            let repo = cx.background_spawn(async move { Repo::discover(&folder) }).await;
            this.update(cx, |this, cx| {
                this.repo = repo.map(Arc::new);
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Re-reads `git status`. Calls during a refresh are coalesced into one more.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo.clone() else { return };
        if self.refresh.is_some() {
            self.refresh_again = true;
            return;
        }
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let status = cx.background_spawn(async move { repo.status() }).await;
            this.update(cx, |this, cx| {
                this.refresh = None;
                match status {
                    Ok(s) => this.set_status(s),
                    Err(e) => cx.emit(GitEvent::Notice(e.to_string(), true)),
                }
                cx.notify();
                if std::mem::take(&mut this.refresh_again) {
                    this.refresh(cx);
                }
            })
            .ok();
        }));
    }

    fn set_status(&mut self, status: Status) {
        self.files.clear();
        self.folders.clear();
        let root = self.repo.as_ref().map(|r| r.root.clone());
        for e in &status.entries {
            let change = e.display_change();
            self.files.insert(e.path.clone(), change);
            let mut dir = e.path.parent();
            while let Some(d) = dir {
                if root.as_deref().is_some_and(|r| !d.starts_with(r)) {
                    break;
                }
                let slot = self.folders.entry(d.to_path_buf()).or_insert(Change::Unmodified);
                if weight(change) > weight(*slot) {
                    *slot = change;
                }
                dir = d.parent();
            }
        }
        self.status = Some(Arc::new(status));
    }

    pub fn change_for(&self, path: &Path, is_dir: bool) -> Option<Change> {
        let map = if is_dir { &self.folders } else { &self.files };
        map.get(path).copied().filter(|c| *c != Change::Unmodified)
    }

    pub fn branch_label(&self) -> Option<String> {
        let status = self.status.as_ref()?;
        let mut label = status.branch.clone().unwrap_or_else(|| "(detached)".into());
        if status.ahead > 0 {
            label.push_str(&format!(" ↑{}", status.ahead));
        }
        if status.behind > 0 {
            label.push_str(&format!(" ↓{}", status.behind));
        }
        Some(label)
    }

    pub fn busy(&self) -> Option<&str> {
        self.busy.as_deref()
    }

    /// Runs a git operation in the background, then reports and refreshes.
    pub fn run(
        &mut self,
        label: &str,
        op: impl FnOnce(&Repo) -> ember_git::Result<Option<String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repo.clone() else {
            cx.emit(GitEvent::Notice(t("git.not_repo").into(), false));
            return;
        };
        if let Some(b) = &self.busy {
            cx.emit(GitEvent::Notice(tf("git.wait_for", &[("task", b)]), false));
            return;
        }
        self.busy = Some(label.to_string());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { op(&repo) }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(Some(msg)) => cx.emit(GitEvent::Notice(msg, false)),
                    Ok(None) => {}
                    Err(e) => cx.emit(GitEvent::Notice(e.to_string(), true)),
                }
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }
}

/// Colour for a change badge.
pub fn change_color(change: Change, ui: &ember_theme::UiColors) -> ember_theme::Color {
    match change {
        Change::Conflicted | Change::Deleted => ui.error,
        Change::Added | Change::Untracked | Change::Copied => ui.success,
        _ => ui.warning,
    }
}

// ------------------------------------------------------------------ panel

pub enum SourceControlEvent {
    /// Show the file's changes (a diff view).
    Open(PathBuf),
    /// Open the file itself.
    OpenFile(PathBuf),
}

pub struct SourceControlPanel {
    git: Entity<GitModel>,
    message: Entity<TextInput>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SourceControlEvent> for SourceControlPanel {}

impl Focusable for SourceControlPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SourceControlPanel {
    pub fn new(git: Entity<GitModel>, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| TextInput::multiline(t("git.message_placeholder"), 10, cx));
        let subs = vec![
            cx.observe(&git, |_, _, cx| cx.notify()),
            cx.subscribe(&message, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        Self { git, message, focus_handle: cx.focus_handle(), _subs: subs }
    }

    /// Focuses the commit message box — or, when there is no repository
    /// status (so the box isn't shown), the panel itself; focusing a hidden
    /// box would leave keyboard shortcuts with nowhere to go.
    pub fn focus_message(&self, window: &mut Window, cx: &App) {
        if self.git.read(cx).status.is_some() {
            window.focus(&self.message.focus_handle(cx));
        } else {
            window.focus(&self.focus_handle);
        }
    }

    /// Debug builds: fills the message box (screenshots).
    #[cfg(debug_assertions)]
    pub fn set_message_for_dev(&mut self, text: &str, cx: &mut Context<Self>) {
        self.message.update(cx, |m, cx| {
            m.set_text(text, cx);
            let end = m.text().len();
            m.select_range(end..end, cx);
        });
    }

    fn commit(&mut self, _: &Commit, _: &mut Window, cx: &mut Context<Self>) {
        let msg = self.message.read(cx).text().trim().to_string();
        if msg.is_empty() {
            self.git.update(cx, |_, cx| cx.emit(GitEvent::Notice(t("git.write_message").into(), false)));
            return;
        }
        let nothing_staged = self.git.read(cx).status.as_ref().is_none_or(|s| !s.entries.iter().any(Entry::is_staged));
        self.git.update(cx, |g, cx| {
            g.run(
                t("git.commit"),
                move |repo| {
                    if nothing_staged {
                        // Like other editors: with nothing staged, commit all changes.
                        repo.stage_all()?;
                    }
                    repo.commit(&msg).map(|s| Some(tf("git.committed", &[("summary", &s)])))
                },
                cx,
            )
        });
        self.message.update(cx, |m, cx| m.set_text("", cx));
    }

    fn stage(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run(t("git.stage"), move |r| r.stage(&paths).map(|_| None), cx));
    }

    fn unstage(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run(t("git.unstage"), move |r| r.unstage(&paths).map(|_| None), cx));
    }

    /// Asks first; tracked files go back to the committed/staged version,
    /// new files go to the Recycle Bin / Trash (never deleted outright).
    fn discard(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let name = entry.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let untracked = entry.worktree == Change::Untracked;
        let detail = if untracked { t("git.discard_new") } else { t("git.discard_tracked") };
        let answer = window.prompt(
            PromptLevel::Warning,
            &tf("git.discard_prompt", &[("name", &name)]),
            Some(detail),
            &[t("common.discard"), t("common.cancel")],
            cx,
        );
        let git = self.git.clone();
        cx.spawn(async move |_, cx| {
            if answer.await != Ok(0) {
                return;
            }
            git.update(cx, |g, cx| {
                g.run(
                    t("common.discard"),
                    move |r| {
                        if untracked {
                            ember_project::move_to_trash(&entry.path).map_err(|e| ember_git::GitError::Failed {
                                command: "discard".into(),
                                message: e.to_string(),
                            })?;
                        } else {
                            r.discard(std::slice::from_ref(&entry.path))?;
                        }
                        Ok(None)
                    },
                    cx,
                )
            })
            .ok();
        })
        .detach();
    }

    fn row(&self, ix: usize, entry: &Entry, staged: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ui = cx.theme().ui.clone();
        let change = if staged { entry.index } else { entry.display_change() };
        let root = self.git.read(cx).repo.as_ref().map(|r| r.root.clone());
        let rel = root.as_deref().and_then(|r| entry.path.strip_prefix(r).ok()).unwrap_or(&entry.path);
        let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dir = rel.parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let path = entry.path.clone();
        let entry = entry.clone();
        let id = if staged { ("scm-staged", ix) } else { ("scm-change", ix) };
        let button = |id: (&'static str, usize), label: &'static str| {
            div()
                .id(id)
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(c(ui.text_muted))
                .hover(|s| s.bg(c(ui.hover)).text_color(c(ui.text)))
                .child(label)
        };
        div()
            .id(id)
            .group("scm-row")
            .flex()
            .items_center()
            .gap_1()
            .h(px(22.))
            .pl_4()
            .pr_2()
            .cursor_pointer()
            .hover(|d| d.bg(c(ui.hover)))
            .child(crate::ui_kit::file_icon(&name, 14.))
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
                    .flex()
                    .gap_0p5()
                    .invisible()
                    .group_hover("scm-row", |s| s.visible())
                    .child(
                        div()
                            .id(("scm-open", ix + if staged { 100_000 } else { 0 }))
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(ui.hover)))
                            .tooltip(crate::ui_kit::tooltip(t("tip.open_file"), None))
                            .child(gpui::svg().path("icons/file.svg").size(px(12.)).text_color(c(ui.text_muted)))
                            .on_click(cx.listener({
                                let p = path.clone();
                                move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(SourceControlEvent::OpenFile(p.clone()))
                                }
                            })),
                    )
                    .when(!staged, |d| {
                        let e2 = entry.clone();
                        d.child(button(("scm-discard", ix), "↺").on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.discard(e2.clone(), w, cx)
                        })))
                        .child(button(("scm-stage", ix), "+").on_click(cx.listener({
                            let p = path.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stage(vec![p.clone()], cx)
                            }
                        })))
                    })
                    .when(staged, |d| {
                        d.child(button(("scm-unstage", ix), "−").on_click(cx.listener({
                            let p = path.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.unstage(vec![p.clone()], cx)
                            }
                        })))
                    }),
            )
            .child(
                div()
                    .w(px(14.))
                    .flex_none()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(change_color(change, &ui)))
                    .child(change.letter()),
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SourceControlEvent::Open(path.clone()))))
    }
}

impl Render for SourceControlPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let git = self.git.read(cx);
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(30.))
            .px_3()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(c(ui.text_muted))
            .child(t("git.title"));
        let Some(status) = git.status.clone() else {
            let msg = if git.repo.is_some() { t("common.loading") } else { t("git.not_repo") };
            return div()
                .key_context("SourceControl")
                .track_focus(&self.focus_handle)
                .flex()
                .flex_col()
                .size_full()
                .child(header)
                .child(div().px_3().text_sm().text_color(c(ui.text_muted)).child(msg));
        };
        let busy = git.busy().map(str::to_string);
        let staged: Vec<Entry> = status.entries.iter().filter(|e| e.is_staged()).cloned().collect();
        let changes: Vec<Entry> = status.entries.iter().filter(|e| e.has_unstaged()).cloned().collect();
        let can_commit =
            !self.message.read(cx).text().trim().is_empty() && busy.is_none() && !status.entries.is_empty();
        let section = |title: String| {
            div()
                .px_3()
                .pt_2()
                .pb_1()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(c(ui.text_muted))
                .child(title)
        };
        let staged_rows: Vec<_> =
            staged.iter().enumerate().map(|(i, e)| self.row(i, e, true, cx).into_any_element()).collect();
        let change_rows: Vec<_> =
            changes.iter().enumerate().map(|(i, e)| self.row(i, e, false, cx).into_any_element()).collect();
        let all_unstaged: Vec<PathBuf> = changes.iter().map(|e| e.path.clone()).collect();
        div()
            .key_context("SourceControl")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::commit))
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(div().px_2().child(self.message.clone()))
            .child(
                div().px_2().pt_1p5().child(
                    div()
                        .id("scm-commit")
                        .flex()
                        .justify_center()
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .when(can_commit, |d| {
                            d.bg(c(ui.accent)).text_color(c(ui.accent_text)).cursor_pointer().hover(|s| s.opacity(0.9))
                        })
                        .when(!can_commit, |d| d.bg(c(ui.hover)).text_color(c(ui.text_muted)))
                        .child(SharedString::from(match &busy {
                            Some(b) => tf("git.busy", &[("task", b)]),
                            None if staged.is_empty() && !changes.is_empty() => t("git.commit_all").to_string(),
                            None => t("git.commit").to_string(),
                        }))
                        .on_click(cx.listener(|this, _, w, cx| this.commit(&Commit, w, cx))),
                ),
            )
            .when(status.entries.is_empty(), |d| {
                d.child(div().px_3().pt_3().text_sm().text_color(c(ui.text_muted)).child(t("git.no_changes")))
            })
            .child(
                div()
                    .id("scm-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .text_sm()
                    .when(!staged.is_empty(), |d| {
                        d.child(section(tf("git.staged", &[("count", &staged.len())]))).children(staged_rows)
                    })
                    .when(!changes.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .pr_2()
                                .child(section(tf("git.changes", &[("count", &changes.len())])))
                                .child(
                                    div()
                                        .id("scm-stage-all")
                                        .px_1()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .text_xs()
                                        .text_color(c(ui.text_muted))
                                        .hover(|s| s.bg(c(ui.hover)).text_color(c(ui.text)))
                                        .child(t("git.stage_all"))
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.stage(all_unstaged.clone(), cx)),
                                        ),
                                ),
                        )
                        .children(change_rows)
                    }),
            )
    }
}
