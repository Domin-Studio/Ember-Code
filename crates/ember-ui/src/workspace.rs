//! The workbench window: title bar, activity bar, explorer, tabs, editor,
//! status bar, palette overlay and notifications.

use crate::actions::*;
use crate::editor::{Editor, EditorEvent};
use crate::explorer::{Explorer, ExplorerEvent};
use crate::extensions_page::ExtensionsPage;
use crate::find::{FindBar, FindEvent};
use crate::git::{GitEvent, GitModel, SourceControlEvent, SourceControlPanel};
use crate::keybindings_page::{KeybindingsPage, KeybindingsPageEvent};
use crate::lsp::{LspEvent, LspStore};
use crate::palette::{Palette, PaletteEvent, PaletteMode};
use crate::plugins::{PluginEvent, PluginStore};
use crate::search::{SearchEvent, SearchPanel};
use crate::settings_page::{SettingsPage, SettingsPageEvent};

/// Full-tab pages next to the editors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Settings,
    Extensions,
    Keybindings,
}
use crate::terminal::{TerminalPanel, TerminalPanelEvent};
use crate::theme::{ActiveTheme, SettingsState, ThemeState, c};
use crate::updates::{UpdateStatus, Updates, UpdatesNotice};
use ember_i18n::{t, tf};
use ember_project::Root;
use ember_text::Buffer;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, MouseButton, PathPromptOptions, PromptLevel,
    Render, SharedString, Subscription, Task, Window, WindowControlArea, div, img, prelude::*, px, svg,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Written by "Create launch.toml" in the Run and Debug panel.
const LAUNCH_TEMPLATE: &str = r#"# Debug configurations (docs/user-guide/debugging.md).
# Debug adapters must be installed: debugpy (pip install debugpy), lldb-dap, codelldb or gdb 14+.

[[configuration]]
name = "Python: current file"
type = "debugpy"
program = "${file}"

# [[configuration]]
# name = "Rust: debug"
# type = "lldb-dap"            # or "codelldb", "gdb"
# program = "${workspace}/target/debug/my-app"
# pre_launch = "cargo build"
"#;

/// The cursor must rest on a line this long before it is blamed.
const BLAME_DELAY: Duration = Duration::from_millis(400);
/// How long typing must pause before workspace symbols are searched.
const SYMBOL_SEARCH_DELAY: Duration = Duration::from_millis(120);

struct Notice {
    id: usize,
    message: SharedString,
    is_error: bool,
}

#[cfg(test)]
thread_local! {
    /// Tests may point the plugin store at a temporary folder.
    pub(crate) static TEST_PLUGINS_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarView {
    Explorer,
    Search,
    SourceControl,
    Debug,
    /// Panels shown by plugins.
    Plugins,
}

/// Tabs shown side by side with other groups (split editors).
struct EditorGroup {
    editors: Vec<Entity<Editor>>,
    active: usize,
    /// Horizontal scroll of the tab bar (keeps the active tab in view).
    tab_scroll: gpui::ScrollHandle,
    /// Share of the editor area's width, relative to the other columns
    /// (the same for every group in a column).
    weight: f32,
    /// Which column the group is in. Groups in one column are stacked top to
    /// bottom and sit next to each other in `Workspace::groups`.
    column: usize,
    /// Share of its column's height, relative to the column's other groups.
    height: f32,
}

impl Default for EditorGroup {
    fn default() -> Self {
        Self {
            editors: Vec::new(),
            active: 0,
            tab_scroll: gpui::ScrollHandle::new(),
            weight: 1.0,
            column: 0,
            height: 1.0,
        }
    }
}

/// Narrowest an editor group can be dragged to.
const MIN_GROUP_WIDTH: f32 = 120.;
/// Shortest an editor group can be dragged to.
const MIN_GROUP_HEIGHT: f32 = 80.;

/// Moves the boundary between `sizes[k - 1]` and `sizes[k]` to `pos` pixels
/// along an axis `total_px` long, changing only those two and keeping each at
/// least `min` pixels.
fn drag_boundary(sizes: &mut [f32], k: usize, pos: f32, total_px: f32, min: f32) {
    if k == 0 || k >= sizes.len() || total_px <= 0. {
        return;
    }
    let total: f32 = sizes.iter().sum();
    let px_per = total_px / total;
    let start = sizes[..k - 1].iter().sum::<f32>() * px_per;
    let end = start + (sizes[k - 1] + sizes[k]) * px_per;
    let min = min.min((end - start) / 2.);
    let pos = pos.clamp(start + min, end - min);
    sizes[k - 1] = (pos - start) / px_per;
    sizes[k] = (end - pos) / px_per;
}

/// The widest an editor tab gets (pixels); longer names are cut off with "…".
const MAX_TAB_WIDTH: f32 = 240.;

pub struct Workspace {
    root: Option<Arc<Root>>,
    explorer: Entity<Explorer>,
    search: Entity<SearchPanel>,
    git: Entity<GitModel>,
    scm: Entity<SourceControlPanel>,
    lsp: Entity<LspStore>,
    plugins: Entity<PluginStore>,
    /// A language-server location to select once its file has loaded.
    pending_lsp_reveal: Option<(PathBuf, ember_lsp::lsp_types::Range, ember_lsp::Encoding)>,
    /// HEAD commit the open editors' change markers were computed against.
    diff_head: Option<String>,
    sidebar_view: SidebarView,
    /// A position to select once a file being opened has loaded.
    pending_reveal: Option<(PathBuf, usize, std::ops::Range<usize>)>,
    /// Editor groups side by side (at least one), and the focused one.
    groups: Vec<EditorGroup>,
    group: usize,
    sidebar_visible: bool,
    palette: Option<(Entity<Palette>, Subscription)>,
    /// Waits for typing to pause before searching workspace symbols.
    symbol_search: Option<Task<()>>,
    /// The Outline section under the Explorer.
    outline: Entity<crate::outline::OutlinePanel>,
    _outline_events: Subscription,
    /// The Problems list, shown in the bottom panel instead of the terminal.
    problems: Entity<crate::problems::ProblemsPanel>,
    problems_visible: bool,
    _problems_events: Subscription,
    /// Bumped each time the palette opens, so its entrance animation replays.
    palette_seq: usize,
    /// Recently opened folders, newest first.
    recent: Vec<PathBuf>,
    /// The symbol being renamed while the palette asks for its new name.
    rename_target: Option<(Entity<Editor>, usize)>,
    /// Pending inline-blame lookup (replaced on every cursor move).
    blame_task: Option<Task<()>>,
    debug: Entity<crate::debug::DebugModel>,
    debug_panel: Entity<crate::debug::DebugPanel>,
    claude: Entity<crate::claude_panel::ClaudePanel>,
    /// The AI chat panel on the right, its width, and whether it is being resized.
    chat_visible: bool,
    chat_width: f32,
    resizing_chat: bool,
    /// Where execution is stopped (1-based line), while debugging.
    exec_location: Option<(PathBuf, usize)>,
    /// Tasks offered by the last "Run Task", and the last one run.
    task_choices: Vec<crate::tasks::Task>,
    /// The file and commits listed by Git: View File History.
    history_choices: Option<(PathBuf, Arc<Vec<ember_git::FileCommit>>)>,
    last_task: Option<crate::tasks::Task>,
    /// The Settings page tab, and whether it is the one shown.
    settings_page: Option<(Entity<SettingsPage>, Subscription)>,
    extensions_page: Option<Entity<ExtensionsPage>>,
    keybindings_page: Option<(Entity<KeybindingsPage>, Subscription)>,
    /// The page shown instead of an editor, if any.
    active_page: Option<Page>,
    theme_before_preview: Option<String>,
    files: Option<Arc<Vec<PathBuf>>>,
    files_task: Option<Task<()>>,
    notices: Vec<Notice>,
    next_notice: usize,
    updates: Entity<Updates>,
    find: Option<(Entity<FindBar>, Subscription)>,
    find_visible: bool,
    terminal: Option<(Entity<TerminalPanel>, Subscription)>,
    terminal_visible: bool,
    terminal_height: f32,
    resizing_terminal: bool,
    /// The divider being dragged: the group to its right.
    resizing_group: Option<usize>,
    /// The group whose top edge (inside its column) is being dragged.
    resizing_row: Option<usize>,
    /// Where the editor groups were last drawn (for dragging dividers).
    groups_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// Watches the open folder; dropping it stops watching.
    watcher: Option<(ember_project::watch::Watcher, Task<()>)>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let explorer = cx.new(Explorer::new);
        let sub = cx.subscribe_in(&explorer, window, |this, _, ev: &ExplorerEvent, window, cx| match ev {
            ExplorerEvent::OpenFile(path) => this.open_file(path.clone(), window, cx),
            ExplorerEvent::Error(msg) => this.notify(msg.clone(), true, cx),
            ExplorerEvent::Renamed { from, to } => this.follow_rename(from, to, window, cx),
        });
        let search = cx.new(SearchPanel::new);
        let search_sub = cx.subscribe_in(&search, window, |this, _, ev: &SearchEvent, window, cx| match ev {
            SearchEvent::ReplaceAll { query, replacement, files, matches } => {
                this.replace_in_files(query.clone(), replacement.clone(), files.clone(), *matches, window, cx)
            }
            SearchEvent::Open { path, line, columns } => {
                this.open_file_at(path.clone(), *line, columns.clone(), window, cx)
            }
        });
        let git = cx.new(|_| GitModel::new());
        explorer.update(cx, |e, cx| e.set_git(git.clone(), cx));
        let git_notice = cx.subscribe(&git, |this, _, ev: &GitEvent, cx| match ev {
            GitEvent::Notice(msg, is_error) => this.notify(msg.clone(), *is_error, cx),
        });
        let git_changed = cx.observe(&git, |this, git, cx| {
            // After a commit, checkout or pull, recompute the gutter markers.
            let head = git.read(cx).status.as_ref().and_then(|s| s.head.clone());
            if head != this.diff_head {
                this.diff_head = head;
                for editor in this.all_editors() {
                    this.load_diff_base(&editor, cx);
                }
            }
            cx.notify();
        });
        let scm = cx.new(|cx| SourceControlPanel::new(git.clone(), cx));
        let scm_sub = cx.subscribe_in(&scm, window, |this, _, ev: &SourceControlEvent, window, cx| match ev {
            SourceControlEvent::Open(path) => this.open_diff(path.clone(), window, cx),
            SourceControlEvent::OpenFile(path) => this.open_file(path.clone(), window, cx),
        });
        let debug = cx.new(|_| crate::debug::DebugModel::new());
        let debug_sub =
            cx.subscribe_in(&debug, window, |this, _, ev: &crate::debug::DebugEvent, window, cx| match ev {
                crate::debug::DebugEvent::Stopped { path, line } => {
                    this.exec_location = Some((path.clone(), *line));
                    let l = line.saturating_sub(1);
                    this.open_file_at(path.clone(), l, 0..0, window, cx);
                    this.push_debug_marks(cx);
                }
                crate::debug::DebugEvent::Ended => {
                    this.exec_location = None;
                    this.push_debug_marks(cx);
                }
                crate::debug::DebugEvent::Breakpoints => this.push_debug_marks(cx),
                crate::debug::DebugEvent::Notice(m, e) => this.notify(m.clone(), *e, cx),
            });
        let debug_panel = cx.new(|cx| crate::debug::DebugPanel::new(debug.clone(), cx));
        let claude = cx.new(crate::claude_panel::ClaudePanel::new);
        let claude_sub = cx.subscribe_in(
            &claude,
            window,
            |this, _, ev: &crate::claude_panel::ClaudePanelEvent, window, cx| match ev {
                crate::claude_panel::ClaudePanelEvent::OpenInTerminal(exe, args) => {
                    this.open_plugin_terminal("Claude Code", &exe.to_string_lossy(), &args.clone(), window, cx)
                }
            },
        );
        let debug_panel_sub =
            cx.subscribe_in(&debug_panel, window, |this, _, ev: &crate::debug::DebugPanelEvent, window, cx| match ev {
                crate::debug::DebugPanelEvent::Start(i) => this.start_debug_config(*i, window, cx),
                crate::debug::DebugPanelEvent::Open(path, line) => {
                    this.open_file_at(path.clone(), line.saturating_sub(1), 0..0, window, cx)
                }
                crate::debug::DebugPanelEvent::CreateLaunchFile => this.create_launch_file(window, cx),
            });
        let lsp = cx.new(|_| LspStore::new());
        let lsp_sub = cx.subscribe_in(&lsp, window, |this, _, ev: &LspEvent, window, cx| match ev {
            LspEvent::Notice(msg, is_error) => this.notify(msg.clone(), *is_error, cx),
            LspEvent::Open { path, range, encoding } => this.open_file_lsp(path.clone(), *range, *encoding, window, cx),
            LspEvent::References(refs) => {
                if refs.is_empty() {
                    this.notify(t("lsp.no_references"), false, cx);
                    return;
                }
                let root = this.root.as_ref().map(|r| r.path.clone());
                let items = refs
                    .iter()
                    .map(|r| {
                        let rel = root.as_deref().and_then(|root| r.path.strip_prefix(root).ok()).unwrap_or(&r.path);
                        let label = format!("{}:{}  {}", rel.display(), r.range.start.line + 1, r.preview);
                        (label, None, r.path.clone(), r.range, r.encoding)
                    })
                    .collect();
                let palette = cx.new(|cx| Palette::locations(items, cx));
                this.attach_palette(palette, window, cx);
            }
            LspEvent::Symbols { path, symbols, encoding } => {
                if symbols.is_empty() {
                    this.notify(t("lsp.no_symbols_found"), false, cx);
                    return;
                }
                let items = symbols
                    .iter()
                    .map(|s| {
                        let label = format!("{}{}", "    ".repeat(s.depth.min(6)), s.name);
                        (label, Some(s.kind.to_string()), path.clone(), s.range, *encoding)
                    })
                    .collect();
                let palette = cx.new(|cx| Palette::locations(items, cx).with_placeholder(t("palette.symbols").into()));
                this.attach_palette(palette, window, cx);
            }
            LspEvent::WorkspaceSymbols { query, symbols } => {
                let Some((palette, _)) = &this.palette else { return };
                if palette.read(cx).mode() != PaletteMode::WorkspaceSymbols {
                    return;
                }
                let root = this.root.as_ref().map(|r| r.path.clone());
                let items = symbols
                    .iter()
                    .map(|s| {
                        let rel = root.as_deref().and_then(|root| s.path.strip_prefix(root).ok()).unwrap_or(&s.path);
                        let place = rel.to_string_lossy().replace('\\', "/");
                        let detail = match &s.container {
                            Some(c) => format!("{}  {c} · {place}", s.kind),
                            None => format!("{}  {place}", s.kind),
                        };
                        (s.name.clone(), Some(detail), s.path.clone(), s.range, s.encoding)
                    })
                    .collect();
                palette.update(cx, |p, cx| {
                    if p.set_locations(query, items) {
                        cx.notify();
                    }
                });
            }
            LspEvent::CodeActions(titles) => {
                let palette = cx.new(|cx| Palette::code_actions(titles.clone(), cx));
                this.attach_palette(palette, window, cx);
            }
            LspEvent::ApplyEdit { edits, encoding } => this.apply_file_edits(edits.clone(), *encoding, window, cx),
        });
        let lsp_changed = cx.observe(&lsp, |_, _, cx| cx.notify());
        // `[lsp.<name>]` settings: applied now and whenever settings change.
        lsp.update(cx, |l, cx| l.set_user_settings(cx.settings().lsp.clone(), cx));
        let lsp_settings = cx.observe_global::<crate::theme::SettingsState>(|this, cx| {
            let user = cx.settings().lsp.clone();
            this.lsp.update(cx, |l, cx| l.set_user_settings(user, cx));
        });
        let outline = cx.new(|cx| crate::outline::OutlinePanel::new(lsp.clone(), cx));
        let outline_events =
            cx.subscribe_in(&outline, window, |this, _, ev: &crate::outline::OutlineEvent, window, cx| match ev {
                crate::outline::OutlineEvent::Reveal { path, range, encoding } => {
                    this.open_file_lsp(path.clone(), *range, *encoding, window, cx);
                }
            });
        let problems = cx.new(|cx| crate::problems::ProblemsPanel::new(lsp.clone(), cx));
        let problems_events =
            cx.subscribe_in(&problems, window, |this, _, ev: &crate::problems::ProblemsEvent, window, cx| match ev {
                crate::problems::ProblemsEvent::Open { path, range, encoding } => {
                    this.open_file_lsp(path.clone(), *range, *encoding, window, cx);
                }
                crate::problems::ProblemsEvent::Close => {
                    this.problems_visible = false;
                    this.focus_editor_or_workspace(window, cx);
                    cx.notify();
                }
            });
        // Tests never touch the user's real plugins folder.
        #[cfg(not(test))]
        let plugins_dir = ember_settings::data_dir().map(|d| d.join("plugins"));
        #[cfg(test)]
        let plugins_dir = TEST_PLUGINS_DIR.with(|d| d.borrow().clone());
        let plugins = cx.new(|cx| PluginStore::new(plugins_dir, cx));
        lsp.update(cx, |l, _| l.set_plugins(&plugins));
        let plugins_sub = cx.subscribe_in(&plugins, window, |this, store, ev: &PluginEvent, window, cx| match ev {
            PluginEvent::Notice(msg, is_error) => this.notify(msg.clone(), *is_error, cx),
            PluginEvent::ContributionsChanged => {
                let (snippets, errors) = this.plugins.read(cx).snippets();
                cx.set_global(snippets);
                for e in errors {
                    this.notify(e, true, cx);
                }
                let (servers, formatters) = this.plugins.read(cx).contributions();
                this.lsp.update(cx, |l, cx| l.set_plugin_contributions(servers, formatters, cx));
                this.apply_icon_theme(cx);
            }
            PluginEvent::OpenTerminal { title, program, args } => {
                this.open_plugin_terminal(&title.clone(), &program.clone(), &args.clone(), window, cx)
            }
            PluginEvent::ShowLocations { title, items } => this.show_plugin_locations(title, items, window, cx),
            PluginEvent::NeedsApproval { id, name, permissions } => {
                let detail = if permissions.is_empty() {
                    t("prompt.plugin_no_permissions").to_string()
                } else {
                    tf("prompt.plugin_permissions", &[("list", &permissions.join("\n• "))])
                };
                let answer = window.prompt(
                    PromptLevel::Info,
                    &tf("prompt.plugin_allow", &[("name", name)]),
                    Some(&detail),
                    &[t("common.allow"), t("common.dont_allow")],
                    cx,
                );
                let (store, id) = (store.clone(), id.clone());
                cx.spawn(async move |_, cx| {
                    let allowed = answer.await == Ok(0);
                    store.update(cx, |s, cx| s.approve(&id, allowed, cx)).ok();
                })
                .detach();
            }
        });
        let plugins_changed = cx.observe(&plugins, |_, _, cx| cx.notify());
        let updates = cx.new(Updates::new);
        let updates_notice =
            cx.subscribe(&updates, |this, _, n: &UpdatesNotice, cx| this.notify(n.message.clone(), n.is_error, cx));
        let updates_changed = cx.observe(&updates, |_, _, cx| cx.notify());
        Self {
            root: None,
            explorer,
            search,
            git,
            scm,
            lsp,
            debug,
            debug_panel,
            claude,
            chat_visible: false,
            chat_width: 380.,
            resizing_chat: false,
            exec_location: None,
            plugins,
            pending_lsp_reveal: None,
            diff_head: None,
            sidebar_view: SidebarView::Explorer,
            pending_reveal: None,
            groups: vec![EditorGroup::default()],
            group: 0,
            sidebar_visible: cx.settings().workbench.sidebar_visible,
            palette: None,
            symbol_search: None,
            outline,
            _outline_events: outline_events,
            problems,
            problems_visible: false,
            _problems_events: problems_events,
            palette_seq: 0,
            recent: load_recent(),
            rename_target: None,
            blame_task: None,
            settings_page: None,
            extensions_page: None,
            keybindings_page: None,
            active_page: None,
            task_choices: Vec::new(),
            history_choices: None,
            last_task: None,
            theme_before_preview: None,
            files: None,
            files_task: None,
            notices: Vec::new(),
            next_notice: 0,
            updates,
            find: None,
            find_visible: false,
            watcher: None,
            terminal: None,
            terminal_visible: false,
            terminal_height: 260.,
            resizing_terminal: false,
            resizing_group: None,
            resizing_row: None,
            groups_bounds: Default::default(),
            focus_handle: cx.focus_handle(),
            _subscriptions: vec![
                sub,
                debug_sub,
                debug_panel_sub,
                search_sub,
                git_notice,
                git_changed,
                scm_sub,
                claude_sub,
                lsp_sub,
                lsp_changed,
                lsp_settings,
                plugins_sub,
                plugins_changed,
                updates_notice,
                updates_changed,
            ],
        }
    }

    // ------------------------------------------------------------ notices

    pub fn notify(&mut self, message: impl Into<SharedString>, is_error: bool, cx: &mut Context<Self>) {
        let id = self.next_notice;
        self.next_notice += 1;
        self.notices.push(Notice { id, message: message.into(), is_error });
        // Info toasts fade out by themselves; errors stay until dismissed.
        if !is_error {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                this.update(cx, |this, cx| {
                    this.notices.retain(|n| n.id != id);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    // ------------------------------------------------------------ folders & files

    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = std::fs::canonicalize(&path).map(strip_verbatim).unwrap_or(path);
        if path.is_dir() {
            self.open_folder(path, window, cx);
        } else {
            self.open_file(path, window, cx);
        }
    }

    pub fn open_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_settings(Some(&path), cx);
        let exclude = cx.settings().files.exclude.clone();
        let root = Arc::new(Root::new(path, &exclude));
        self.root = Some(root.clone());
        self.explorer.update(cx, |e, cx| e.set_root(root.clone(), cx));
        self.sidebar_visible = true;
        self.index_files(cx);
        self.watch_root(cx);
        self.remember_folder(cx);
        let folder = self.root.as_ref().map(|r| r.path.clone());
        self.git.update(cx, |g, cx| g.open(folder.clone(), cx));
        self.lsp.update(cx, |l, cx| l.set_root(folder.clone(), cx));
        self.problems.update(cx, |p, cx| p.set_root(folder.clone(), cx));
        self.claude.update(cx, |c, cx| c.set_root(folder.clone(), cx));
        self.plugins.update(cx, |p, cx| p.set_workspace(folder, cx));
        if let Some((panel, _)) = &self.terminal {
            let cwd = self.root.as_ref().map(|r| r.path.clone());
            panel.update(cx, |p, _| p.set_cwd(cwd));
        }
        self.update_title(window, cx);
        cx.notify();
    }

    /// Uses the icon theme the settings pick, if its plugin is installed and enabled.
    fn apply_icon_theme(&mut self, cx: &mut Context<Self>) {
        let id = cx.settings().workbench.icon_theme.clone();
        let theme = if id.is_empty() { None } else { self.plugins.read(cx).icon_theme(&id) };
        crate::ui_kit::set_icon_theme(theme);
        cx.refresh_windows();
    }

    /// Re-resolves user + workspace settings and surfaces any errors.
    fn reload_settings(&mut self, workspace: Option<&Path>, cx: &mut Context<Self>) {
        let (settings, errors) = crate::load_settings(workspace);
        let theme = ember_theme::builtin_theme(&settings.workbench.theme);
        cx.set_global(SettingsState(settings));
        cx.set_global(ThemeState(theme));
        self.plugins.update(cx, |p, cx| p.settings_changed(cx));
        self.apply_icon_theme(cx);
        for e in errors {
            self.notify(e.to_string(), true, cx);
        }
    }

    fn index_files(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else { return };
        self.files = None;
        let task = cx.background_spawn(async move { root.files(200_000) });
        self.files_task = Some(cx.spawn(async move |this, cx| {
            let files = Arc::new(task.await);
            this.update(cx, |this, cx| {
                this.files = Some(files.clone());
                let root = this.root.as_ref().map(|r| r.path.clone());
                this.search.update(cx, |s, cx| s.set_files(root.clone(), Some(files.clone()), cx));
                if let Some((palette, _)) = &this.palette {
                    palette.update(cx, |p, cx| {
                        if p.mode() == PaletteMode::Files {
                            p.set_files(root.as_deref(), &files);
                            cx.notify();
                        }
                    });
                }
            })
            .ok();
        }));
    }

    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.cur().editors.iter().position(|e| e.read(cx).path() == Some(path.as_path())) {
            self.activate(ix, window, cx);
            return;
        }
        // Open in another group: show the same document here too.
        if let Some(other) = self.all_editors().into_iter().find(|e| e.read(cx).path() == Some(path.as_path())) {
            let view = other.update(cx, |e, cx| e.new_view(cx));
            self.insert_editor(view, window, cx);
            return;
        }
        // Reading, decoding, building the rope and the first parse all happen off
        // the UI thread (decoding 100 MB or parsing 1 MB of code takes ~0.1 s or more).
        let read = cx.background_spawn({
            let path = path.clone();
            async move {
                let bytes = std::fs::read(&path)?;
                Ok::<_, std::io::Error>(String::from_utf8(bytes).ok().map(|text| {
                    let buffer = Buffer::from_text(&text);
                    let syntax = crate::editor::parse_for_path(&path, &buffer);
                    (buffer, syntax)
                }))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let loaded = read.await;
            this.update_in(cx, |this, window, cx| match loaded {
                Ok(Some((buffer, syntax))) => {
                    let editor = cx.new(|cx| Editor::with_syntax(buffer, Some(path.clone()), syntax, cx));
                    this.insert_editor(editor, window, cx);
                    this.explorer.update(cx, |e, cx| e.reveal(&path, cx));
                }
                Ok(None) => this.notify(tf("notice.not_utf8", &[("path", &path.display())]), true, cx),
                Err(e) => this.notify(tf("notice.couldnt_open", &[("path", &path.display()), ("error", &e)]), true, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Opens `path` (if needed) and selects `columns` on 0-based `line`.
    pub fn open_file_at(
        &mut self,
        path: PathBuf,
        line: usize,
        columns: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.cur().editors.iter().find(|e| e.read(cx).path() == Some(path.as_path())).cloned() {
            Self::reveal_in(&editor, line, columns, cx);
            self.open_file(path, window, cx);
        } else {
            self.pending_reveal = Some((path.clone(), line, columns));
            self.open_file(path, window, cx);
        }
    }

    /// Opens `path` and selects a range given in language-server positions.
    fn open_file_lsp(
        &mut self,
        path: PathBuf,
        range: ember_lsp::lsp_types::Range,
        encoding: ember_lsp::Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.cur().editors.iter().find(|e| e.read(cx).path() == Some(path.as_path())).cloned() {
            Some(editor) => Self::reveal_lsp(&editor, range, encoding, cx),
            None => self.pending_lsp_reveal = Some((path.clone(), range, encoding)),
        }
        self.open_file(path, window, cx);
    }

    /// Project-wide replace after a confirmation: open files change in their
    /// editors (unsaved, undoable), the others are rewritten on disk.
    fn replace_in_files(
        &mut self,
        query: ember_text::SearchQuery,
        replacement: String,
        files: Vec<PathBuf>,
        matches: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(Some(search)) = query.compile() else { return };
        let message = tf(
            "search.replace_confirm",
            &[("matches", &matches), ("files", &files.len()), ("replacement", &replacement)],
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            &message,
            Some(t("search.replace_detail")),
            &[t("search.replace_all"), t("common.cancel")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            // Open documents first, from their current (maybe unsaved) text.
            let Ok((mut changed, mut count, on_disk)) = this.update(cx, |this, cx| {
                let (mut changed, mut count) = (0, 0);
                let mut on_disk = Vec::new();
                for path in files {
                    match this.all_editors().into_iter().find(|e| e.read(cx).path() == Some(path.as_path())) {
                        Some(editor) => {
                            let n = editor.update(cx, |e, cx| {
                                let edits = search.replacements(&e.state.buffer, &replacement);
                                e.apply_edits(edits, cx)
                            });
                            if n > 0 {
                                changed += 1;
                                count += n;
                            }
                        }
                        None => on_disk.push(path),
                    }
                }
                (changed, count, on_disk)
            }) else {
                return;
            };
            let done = cx
                .background_spawn(async move { ember_search::replace_in_files(&on_disk, &search, &replacement) })
                .await;
            changed += done.files_changed;
            count += done.replacements;
            this.update(cx, |this, cx| {
                this.notify(tf("search.replaced", &[("matches", &count), ("files", &changed)]), false, cx);
                for (path, error) in &done.failed {
                    this.notify(tf("notice.couldnt_save", &[("name", &path.display()), ("error", error)]), true, cx);
                }
                this.search.update(cx, |s, cx| s.run(cx));
            })
            .ok();
        })
        .detach();
    }

    /// Asks for the new name of the symbol at `offset` (palette in rename mode).
    fn start_rename(&mut self, editor: Entity<Editor>, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        let current = editor.read(cx).state.word_at(offset).map(|r| editor.read(cx).state.buffer.slice(r).to_string());
        let Some(current) = current else {
            self.notify(t("lsp.cannot_rename"), false, cx);
            return;
        };
        self.rename_target = Some((editor, offset));
        let palette = cx.new(|cx| Palette::rename(&current, cx));
        self.attach_palette(palette, window, cx);
    }

    /// Applies a language server's edits: to open editors, or by opening the
    /// file first (so every change is visible, unsaved and undoable).
    fn apply_file_edits(
        &mut self,
        edits: ember_lsp::FileEdits,
        encoding: ember_lsp::Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.cur().active;
        for (path, text_edits) in edits.files {
            let editor = match self.all_editors().into_iter().find(|e| e.read(cx).path() == Some(path.as_path())) {
                Some(e) => e,
                None => match std::fs::read(&path).map(String::from_utf8) {
                    Ok(Ok(text)) => {
                        self.add_editor(Buffer::from_text(&text), Some(path.clone()), window, cx);
                        match self.cur().editors.last() {
                            Some(e) => e.clone(),
                            None => continue,
                        }
                    }
                    Ok(Err(_)) => {
                        self.notify(tf("notice.not_utf8", &[("path", &path.display())]), true, cx);
                        continue;
                    }
                    Err(e) => {
                        self.notify(tf("notice.couldnt_open", &[("path", &path.display()), ("error", &e)]), true, cx);
                        continue;
                    }
                },
            };
            editor.update(cx, |e, cx| {
                let rope = e.state.buffer.rope().clone();
                let edits = text_edits
                    .into_iter()
                    .map(|te| {
                        let s = ember_lsp::position_to_char(&rope, te.range.start, encoding);
                        let en = ember_lsp::position_to_char(&rope, te.range.end, encoding);
                        (s..en, te.new_text.replace("\r\n", "\n"))
                    })
                    .collect();
                e.apply_edits(edits, cx);
            });
        }
        if active < self.cur().editors.len() {
            self.activate(active, window, cx);
        }
        if edits.skipped > 0 {
            self.notify(tf("lsp.edit_skipped", &[("count", &edits.skipped)]), false, cx);
        }
    }

    fn reveal_lsp(editor: &Entity<Editor>, range: ember_lsp::lsp_types::Range, enc: ember_lsp::Encoding, cx: &mut App) {
        editor.update(cx, |e, cx| {
            let rope = e.state.buffer.rope().clone();
            let r = ember_lsp::position_to_char(&rope, range.start, enc)
                ..ember_lsp::position_to_char(&rope, range.end, enc);
            e.reveal_range(r, cx);
        });
    }

    fn reveal_in(editor: &Entity<Editor>, line: usize, columns: std::ops::Range<usize>, cx: &mut App) {
        editor.update(cx, |e, cx| {
            let b = &e.state.buffer;
            let range = b.pos_at(line, columns.start)..b.pos_at(line, columns.end);
            e.reveal_range(range, cx);
        });
    }

    fn add_editor(&mut self, buffer: Buffer, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| Editor::new(buffer, path, cx));
        self.insert_editor(editor, window, cx);
    }

    /// Shows the changes in `path` against the last commit, in a read-only tab
    /// (replacing an earlier diff of the same file).
    pub fn open_diff(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git.read(cx).repo.clone() else {
            self.notify(t("git.not_repo"), false, cx);
            return;
        };
        let unsaved = self
            .all_editors()
            .iter()
            .find(|e| e.read(cx).path() == Some(path.as_path()))
            .map(|e| e.read(cx).state.buffer.text());
        let p = path.clone();
        let rows = cx.background_spawn(async move {
            let base = repo.head_text(&p).unwrap_or_default();
            let current = unsaved
                .or_else(|| std::fs::read(&p).ok().map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n")))
                .unwrap_or_default();
            ember_git::diff_rows(&base, &current)
        });
        cx.spawn_in(window, async move |this, cx| {
            let rows = rows.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(ix) = this.cur().editors.iter().position(|e| e.read(cx).diff_of() == Some(path.as_path())) {
                    this.close_tab_at(ix, window, cx);
                }
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let title = tf("git.diff_title", &[("name", &name)]);
                let editor = cx.new(|cx| Editor::new_diff(path.clone(), title, rows, cx));
                this.insert_editor(editor, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Shows the changes in `path` against the last commit side by side: the
    /// committed text in this group, the current text in a new column to its
    /// right, scrolling together. Earlier diffs of the file are closed.
    pub fn open_diff_side_by_side(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git.read(cx).repo.clone() else {
            self.notify(t("git.not_repo"), false, cx);
            return;
        };
        let unsaved = self
            .all_editors()
            .iter()
            .find(|e| e.read(cx).path() == Some(path.as_path()))
            .map(|e| e.read(cx).state.buffer.text());
        let p = path.clone();
        let sides = cx.background_spawn(async move {
            let base = repo.head_text(&p).unwrap_or_default();
            let current = unsaved
                .or_else(|| std::fs::read(&p).ok().map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n")))
                .unwrap_or_default();
            ember_git::side_by_side(&base, &current)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (old, new) = sides.await;
            this.update_in(cx, |this, window, cx| {
                while let Some(e) =
                    this.all_editors().into_iter().find(|e| e.read(cx).diff_of() == Some(path.as_path()))
                {
                    this.remove_editor(&e, window, cx);
                }
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let link: crate::editor::ScrollLink = Default::default();
                let left = cx.new(|cx| {
                    let title = tf("git.diff_old", &[("name", &name)]);
                    let mut e = Editor::new_diff_side(path.clone(), title, old, true, cx);
                    e.link_scroll(link.clone(), cx);
                    e
                });
                let right = cx.new(|cx| {
                    let title = tf("git.diff_new", &[("name", &name)]);
                    let mut e = Editor::new_diff_side(path.clone(), title, new, false, cx);
                    e.link_scroll(link, cx);
                    e
                });
                this.insert_editor(left, window, cx);
                this.insert_in_new_column(right, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Adds `editor` in a new column right of the focused group's column,
    /// which gives it half of its width.
    fn insert_in_new_column(&mut self, editor: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let col = self.column_of(self.group);
        let half = self.cur().weight / 2.;
        for grp in &mut self.groups[col.clone()] {
            grp.weight = half;
        }
        let column = self.new_column_id();
        self.groups.insert(col.end, EditorGroup { weight: half, column, ..Default::default() });
        self.group = col.end;
        self.insert_editor(editor, window, cx);
    }

    /// Looks up who last changed `line` (after a pause) and shows it inline.
    fn request_blame(&mut self, editor: Entity<Editor>, line: usize, cx: &mut Context<Self>) {
        self.blame_task = None;
        if !cx.settings().editor.inline_blame {
            return;
        }
        let Some(repo) = self.git.read(cx).repo.clone() else { return };
        let e = editor.read(cx);
        let Some(path) = e.path().map(Path::to_path_buf) else { return };
        if !path.starts_with(&repo.root)
            || self.git.read(cx).change_for(&path, false) == Some(ember_git::Change::Untracked)
        {
            return;
        }
        let contents = e.state.is_dirty().then(|| e.state.buffer.to_disk_string());
        let version = e.state.buffer.version();
        self.blame_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(BLAME_DELAY).await;
            let found = cx.background_spawn(async move { repo.blame_line(&path, line, contents.as_deref()) }).await;
            let Ok(Some(b)) = found else { return };
            let text = if b.uncommitted {
                t("git.blame_uncommitted").to_string()
            } else {
                let (y, m, d) = b.date;
                let summary: String = b.summary.chars().take(80).collect();
                format!("{}, {y}-{m:02}-{d:02} • {summary}", b.author)
            };
            editor.update(cx, |e, cx| e.set_annotation(line, version, text, cx)).ok();
        }));
    }

    fn on_git_open_changes_side(&mut self, _: &GitOpenChangesSideBySide, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_editor().and_then(|e| e.read(cx).path().map(Path::to_path_buf)) {
            Some(path) => self.open_diff_side_by_side(path, window, cx),
            None => self.notify(t("git.no_file"), false, cx),
        }
    }

    fn on_git_open_changes(&mut self, _: &GitOpenChanges, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_editor().and_then(|e| e.read(cx).path().map(Path::to_path_buf)) {
            Some(path) => self.open_diff(path, window, cx),
            None => self.notify(t("git.no_file"), false, cx),
        }
    }

    /// Lists the commits that changed the active file.
    fn on_git_file_history(&mut self, _: &GitFileHistory, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git.read(cx).repo.clone() else {
            self.notify(t("git.not_repo"), false, cx);
            return;
        };
        let path = self.active_editor().and_then(|e| {
            let e = e.read(cx);
            e.path().or(e.diff_of()).map(Path::to_path_buf)
        });
        let Some(path) = path else {
            self.notify(t("git.no_file"), false, cx);
            return;
        };
        let p = path.clone();
        let history = cx.background_spawn(async move { repo.file_history(&p, 1000) });
        cx.spawn_in(window, async move |this, cx| {
            let history = history.await;
            this.update_in(cx, |this, window, cx| match history {
                Ok(commits) if commits.is_empty() => this.notify(t("git.no_history"), false, cx),
                Ok(commits) => {
                    let items = commits
                        .iter()
                        .map(|c| (c.subject.clone(), format!("{} · {} · {}", c.short, c.author, c.date)))
                        .collect();
                    this.history_choices = Some((path, Arc::new(commits)));
                    let palette = cx.new(|cx| Palette::file_history(items, cx));
                    this.attach_palette(palette, window, cx);
                }
                Err(e) => this.notify(e.to_string(), true, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Opens what commit `ix` of the listed file history changed in the file.
    fn open_commit_diff(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(repo), Some((path, history))) = (self.git.read(cx).repo.clone(), self.history_choices.clone()) else {
            return;
        };
        let Some(commit) = history.get(ix).cloned() else { return };
        let rows = cx.background_spawn(async move {
            let (before, after) = repo.file_change(&history, ix).unwrap_or_default();
            ember_git::diff_rows(&before, &after)
        });
        cx.spawn_in(window, async move |this, cx| {
            let rows = rows.await;
            this.update_in(cx, |this, window, cx| {
                let name = commit.path.rsplit('/').next().unwrap_or(&commit.path).to_string();
                let title = tf("git.diff_commit", &[("name", &name), ("commit", &commit.short)]);
                let editor = cx.new(|cx| Editor::new_diff(path, title, rows, cx));
                this.insert_editor(editor, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn on_git_stash(&mut self, _: &GitStash, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| {
            g.run(
                t("git.stash"),
                |r| {
                    let out = r.stash()?;
                    Ok(Some(
                        if out.starts_with("No local changes") { t("git.nothing_to_stash") } else { t("git.stashed") }
                            .into(),
                    ))
                },
                cx,
            )
        });
    }

    fn on_git_stash_pop(&mut self, _: &GitStashPop, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| {
            g.run(t("git.stash_pop"), |r| r.stash_pop().map(|_| Some(t("git.stash_popped").into())), cx)
        });
    }

    /// Adds a tab for `editor` and activates it.
    fn insert_editor(&mut self, editor: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        self._subscriptions.push(cx.observe(&editor, |_, _, cx| cx.notify()));
        self._subscriptions.push(cx.subscribe_in(
            &editor,
            window,
            |this, editor, ev: &EditorEvent, window, cx| match ev {
                EditorEvent::Saved(path) => {
                    this.notify(
                        tf(
                            "notice.saved",
                            &[("name", &path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default())],
                        ),
                        false,
                        cx,
                    );
                    this.update_title(window, cx);
                    if this.root.as_ref().is_some_and(|r| path.starts_with(&r.path)) {
                        this.explorer.update(cx, |e, cx| e.refresh(cx));
                    }
                    // Saving a settings file applies it (and restarts plugins whose settings changed).
                    let root = this.root.as_ref().map(|r| r.path.clone());
                    let is_settings = crate::user_settings_path().is_some_and(|p| p == *path)
                        || root.as_ref().is_some_and(|r| *path == r.join(".ember").join("settings.toml"));
                    if is_settings {
                        this.reload_settings(root.as_deref(), cx);
                        cx.refresh_windows();
                    }
                    // Saving keybindings.toml applies it.
                    if crate::user_keybindings_path().is_some_and(|p| p == *path) {
                        for e in crate::load_keybindings(cx) {
                            this.notify(e, true, cx);
                        }
                        cx.refresh_windows();
                    }
                }
                EditorEvent::Error(msg) => this.notify(msg.clone(), true, cx),
                EditorEvent::Rename(offset) => this.start_rename(editor.clone(), *offset, window, cx),
                EditorEvent::CursorMoved(line) => {
                    if this.outline.read(cx).editor_id() == Some(editor.entity_id()) {
                        let line = *line;
                        this.outline.update(cx, |o, cx| o.cursor_moved(line, cx));
                    }
                    this.request_blame(editor.clone(), *line, cx)
                }
                EditorEvent::Edited if this.outline.read(cx).editor_id() == Some(editor.entity_id()) => {
                    this.outline.update(cx, |o, cx| o.edited(cx));
                }
                EditorEvent::ToggleBreakpoint(line) => {
                    if let Some(path) = editor.read(cx).path().map(Path::to_path_buf) {
                        let line = *line + 1;
                        this.debug.update(cx, |d, cx| d.toggle_breakpoint(path, line, cx));
                    }
                }
                EditorEvent::EditBreakpoint(line) => {
                    if let Some(path) = editor.read(cx).path().map(Path::to_path_buf) {
                        this.edit_breakpoint(path, *line + 1, window, cx);
                    }
                }
                EditorEvent::FormatAndSave => {
                    let editor = editor.clone();
                    this.lsp.update(cx, |l, cx| l.format_and_save(editor, cx));
                }
                EditorEvent::Edited
                | EditorEvent::Hover(_)
                | EditorEvent::GoToDefinition(_)
                | EditorEvent::Complete(_)
                | EditorEvent::Format
                | EditorEvent::References(_)
                | EditorEvent::CodeActions
                | EditorEvent::SignatureHelp(_) => {}
            },
        ));
        let opened = editor.read(cx).path().map(Path::to_path_buf);
        if let Some(path) = &opened {
            let bps = self.debug.read(cx).lines_for(path);
            let exec = self.exec_location.as_ref().filter(|(p, _)| p == path).map(|(_, l)| l.saturating_sub(1));
            editor.update(cx, |e, cx| e.set_debug_marks(bps, exec, cx));
        }
        if let (Some((p, line, cols)), Some(path)) = (self.pending_reveal.take(), &opened) {
            if &p == path {
                Self::reveal_in(&editor, line, cols, cx);
            } else {
                self.pending_reveal = Some((p, line, cols));
            }
        }
        self.load_diff_base(&editor, cx);
        self.lsp.update(cx, |l, cx| l.open_editor(&editor, cx));
        if let (Some((p, range, enc)), Some(path)) = (self.pending_lsp_reveal.take(), &opened) {
            if &p == path {
                Self::reveal_lsp(&editor, range, enc, cx);
            } else {
                self.pending_lsp_reveal = Some((p, range, enc));
            }
        }
        self.cur_mut().editors.push(editor);
        let ix = self.cur().editors.len() - 1;
        self.activate(ix, window, cx);
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.cur().editors.get(ix).cloned() {
            self.active_page = None;
            self.cur_mut().active = ix;
            self.cur().tab_scroll.scroll_to_item(ix);
            window.focus(&editor.focus_handle(cx));
            self.update_title(window, cx);
            let rel = editor.read(cx).path().and_then(|p| {
                let root = self.root.as_ref()?;
                p.strip_prefix(&root.path).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
            });
            self.claude.update(cx, |c, cx| c.set_active_file(rel.clone(), cx));
            self.plugins.update(cx, |p, cx| p.set_active_file(rel, cx));
            if self.find_visible
                && let Some((bar, _)) = &self.find
            {
                bar.update(cx, |b, cx| b.set_editor(Some(editor), cx));
            }
            cx.notify();
        }
    }

    /// Open editors for a renamed file (or files inside a renamed folder) follow it.
    fn follow_rename(&mut self, from: &Path, to: &Path, window: &mut Window, cx: &mut Context<Self>) {
        for editor in &self.all_editors() {
            let new_path = editor
                .read(cx)
                .path()
                .and_then(|p| p.strip_prefix(from).ok())
                .map(|rest| if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) });
            if let Some(p) = new_path {
                editor.update(cx, |e, cx| e.set_path(p, cx));
            }
        }
        self.index_files(cx);
        self.update_title(window, cx);
        cx.notify();
    }

    /// Puts the open folder at the top of the recent list and saves it.
    fn remember_folder(&mut self, _cx: &mut Context<Self>) {
        let Some(root) = self.root.as_ref().map(|r| r.path.clone()) else { return };
        self.recent.retain(|p| p != &root);
        self.recent.insert(0, root);
        self.recent.truncate(10);
        if let Some(path) = recent_path() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(json) = serde_json::to_vec_pretty(&self.recent) {
                let _ = std::fs::write(path, json);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn recent_for_test(&self) -> Vec<PathBuf> {
        self.recent.clone()
    }

    // ------------------------------------------------------------ file watching

    fn watch_root(&mut self, cx: &mut Context<Self>) {
        self.watcher = None;
        let Some(root) = self.root.clone() else { return };
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let watcher = match ember_project::watch::watch(&root.path, move |changes| {
            let _ = tx.unbounded_send(changes);
        }) {
            Ok(w) => w,
            Err(e) => {
                self.notify(tf("notice.not_watching", &[("name", &root.name()), ("error", &e)]), true, cx);
                return;
            }
        };
        let task = cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(changes) = rx.next().await {
                if this.update(cx, |this, cx| this.on_disk_changes(changes, cx)).is_err() {
                    break;
                }
            }
        });
        self.watcher = Some((watcher, task));
    }

    pub(crate) fn on_disk_changes(&mut self, changes: ember_project::watch::Changes, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.refresh(cx));
        if !changes.dirs.is_empty() {
            self.explorer.update(cx, |e, cx| e.reload_dirs(changes.dirs.iter().cloned(), cx));
            self.index_files(cx);
        }
        // Reload open files that changed on disk (read off the UI thread).
        // One view per document: the others follow it.
        let open: Vec<(Entity<Editor>, PathBuf)> = self
            .documents(cx)
            .iter()
            .filter_map(|e| {
                let p = e.read(cx).path()?.to_path_buf();
                changes.files.contains(&p).then(|| (e.clone(), p))
            })
            .collect();
        if open.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let texts = cx
                .background_spawn(async move {
                    open.into_iter()
                        .filter_map(|(e, p)| Some((e, std::fs::read_to_string(&p).ok()?, p)))
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                for (editor, text, path) in texts {
                    if !editor.update(cx, |e, cx| e.apply_disk_text(&text, cx)) {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        this.notify(tf("notice.changed_on_disk", &[("name", &name)]), true, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------ git

    /// Loads the committed text of `editor`'s file (in the background) for its change markers.
    fn load_diff_base(&self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(repo) = self.git.read(cx).repo.clone() else { return };
        let Some(path) = editor.read(cx).path().map(Path::to_path_buf) else { return };
        if !path.starts_with(&repo.root) {
            return;
        }
        let editor = editor.downgrade();
        cx.spawn(async move |_, cx| {
            let base = cx.background_spawn(async move { repo.head_text(&path) }).await;
            editor.update(cx, |e, cx| e.set_diff_base(base, cx)).ok();
        })
        .detach();
    }

    fn on_show_explorer(&mut self, _: &ShowExplorer, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = true;
        self.sidebar_view = SidebarView::Explorer;
        // Without a folder the sidebar shows "Open Folder" instead of the tree.
        if self.root.is_some() {
            window.focus(&self.explorer.focus_handle(cx));
        } else {
            self.focus_main(window, cx);
        }
        cx.notify();
    }

    fn on_show_source_control(&mut self, _: &ShowSourceControl, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = true;
        self.sidebar_view = SidebarView::SourceControl;
        self.git.update(cx, |g, cx| g.refresh(cx));
        self.scm.read(cx).focus_message(window, cx);
        cx.notify();
    }

    fn on_git_switch_branch(&mut self, _: &GitSwitchBranch, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git.read(cx).repo.clone() else {
            self.notify(t("git.not_repo"), false, cx);
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let branches = cx.background_spawn(async move { repo.branches() }).await;
            this.update_in(cx, |this, window, cx| match branches {
                Ok(b) => {
                    let palette = cx.new(|cx| Palette::branches(b, cx));
                    this.attach_palette(palette, window, cx);
                }
                Err(e) => this.notify(e.to_string(), true, cx),
            })
            .ok();
        })
        .detach();
    }

    fn on_git_pull(&mut self, _: &GitPull, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run(t("git.pull"), |r| r.pull().map(|_| Some(t("git.pulled").into())), cx));
    }

    fn on_git_push(&mut self, _: &GitPush, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run(t("git.push"), |r| r.push().map(|_| Some(t("git.pushed").into())), cx));
    }

    fn on_git_fetch(&mut self, _: &GitFetch, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run(t("git.fetch"), |r| r.fetch().map(|_| Some(t("git.fetched").into())), cx));
    }

    fn on_git_refresh(&mut self, _: &GitRefresh, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.refresh(cx));
    }

    #[cfg(test)]
    pub(crate) fn lsp_for_test(&self) -> Entity<LspStore> {
        self.lsp.clone()
    }

    #[cfg(test)]
    pub(crate) fn plugins_for_test(&self) -> Entity<PluginStore> {
        self.plugins.clone()
    }

    /// Debug builds: fills the commit message box (screenshots).
    #[cfg(debug_assertions)]
    pub fn dev_set_commit_message(&mut self, text: &str, cx: &mut Context<Self>) {
        self.scm.update(cx, |p, cx| p.set_message_for_dev(text, cx));
    }

    #[cfg(test)]
    pub(crate) fn git_for_test(&self) -> Entity<GitModel> {
        self.git.clone()
    }

    // ------------------------------------------------------------ plugins

    fn on_install_plugin_package(&mut self, _: &InstallPluginFromPackage, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("plugins.install_package_title").into()),
        });
        let plugins = self.plugins.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(mut paths))) = paths.await
                && let Some(file) = paths.pop()
            {
                plugins.update(cx, |p, cx| p.install(crate::plugins::Source::Package(file), cx)).ok();
            }
        })
        .detach();
    }

    fn on_install_plugin_url(&mut self, _: &InstallPluginFromUrl, window: &mut Window, cx: &mut Context<Self>) {
        let palette = cx.new(Palette::install_url);
        self.attach_palette(palette, window, cx);
    }

    fn on_install_plugin(&mut self, _: &InstallPluginFromFolder, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("plugins.install_title").into()),
        });
        let plugins = self.plugins.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(mut paths))) = paths.await
                && let Some(dir) = paths.pop()
            {
                plugins.update(cx, |p, cx| p.install_folder(dir, cx)).ok();
            }
        })
        .detach();
    }

    fn on_show_plugins(&mut self, _: &ShowPlugins, _: &mut Window, cx: &mut Context<Self>) {
        let summary = self.plugins.read(cx).installed_summary();
        self.notify(summary, false, cx);
    }

    fn on_open_plugins_folder(&mut self, _: &OpenPluginsFolder, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = self.plugins.read(cx).dir().map(Path::to_path_buf) {
            let _ = std::fs::create_dir_all(&dir);
            cx.reveal_path(&dir);
        }
    }

    // ------------------------------------------------------------ terminal

    fn terminal_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TerminalPanel> {
        if let Some((panel, _)) = &self.terminal {
            return panel.clone();
        }
        let cwd = self.root.as_ref().map(|r| r.path.clone());
        let panel = cx.new(|cx| TerminalPanel::new(cwd, cx));
        let sub = cx.subscribe_in(&panel, window, |this, _, ev: &TerminalPanelEvent, window, cx| match ev {
            TerminalPanelEvent::Empty => {
                this.terminal_visible = false;
                this.focus_editor_or_workspace(window, cx);
                cx.notify();
            }
            TerminalPanelEvent::Error(e) => this.notify(e.clone(), true, cx),
            TerminalPanelEvent::TaskProblems(task, owner, problems) => {
                this.lsp.update(cx, |l, cx| l.set_task_problems(task, owner, problems.clone(), cx));
            }
            TerminalPanelEvent::OpenFile(path, line, col) => {
                let line = line.unwrap_or(1).saturating_sub(1);
                let col = col.unwrap_or(1).saturating_sub(1);
                this.open_file_at(path.clone(), line, col..col, window, cx)
            }
        });
        self.terminal = Some((panel.clone(), sub));
        panel
    }

    fn focus_editor_or_workspace(&self, window: &mut Window, cx: &App) {
        match self.active_editor() {
            Some(e) => window.focus(&e.focus_handle(cx)),
            None => window.focus(&self.focus_handle),
        }
    }

    /// Shows the Problems list in the bottom panel (in place of the terminal), or hides it.
    pub(crate) fn on_toggle_problems(&mut self, _: &ToggleProblems, window: &mut Window, cx: &mut Context<Self>) {
        if self.problems_visible {
            self.problems_visible = false;
            self.focus_editor_or_workspace(window, cx);
        } else {
            self.problems_visible = true;
            self.terminal_visible = false;
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn problems_for_test(&self) -> Option<Entity<crate::problems::ProblemsPanel>> {
        self.problems_visible.then(|| self.problems.clone())
    }

    fn on_toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.terminal_panel(window, cx);
        if self.terminal_visible {
            self.terminal_visible = false;
            self.focus_editor_or_workspace(window, cx);
        } else {
            self.terminal_visible = true;
            self.problems_visible = false;
            if panel.read(cx).is_empty() {
                panel.update(cx, |p, cx| p.new_terminal(None, window, cx));
            } else {
                panel.read(cx).focus_active(window, cx);
            }
        }
        cx.notify();
    }

    /// A plugin with `terminal.run` asked for a program in a terminal tab
    /// (e.g. the Claude Code plugin starting Anthropic's `claude`).
    /// A plugin's list of places, in the palette; choosing one opens it.
    pub(crate) fn show_plugin_locations(
        &mut self,
        title: &str,
        items: &[ember_plugin_host::Found],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.as_ref().map(|r| r.path.clone()) else { return };
        if items.is_empty() {
            self.notify(tf("plugins.no_locations", &[("title", &title)]), false, cx);
            return;
        }
        let items = items
            .iter()
            .filter(|f| !f.path.split('/').any(|part| part == ".."))
            .map(|f| {
                let path = f.path.split('/').fold(root.clone(), |p, part| p.join(part));
                let pos = ember_lsp::lsp_types::Position { line: f.line, character: f.column };
                let label = format!("{}:{}  {}", f.path, f.line + 1, f.text.trim());
                (label, None, path, ember_lsp::lsp_types::Range { start: pos, end: pos }, ember_lsp::Encoding::Utf32)
            })
            .collect();
        let title: SharedString = title.to_string().into();
        let palette = cx.new(|cx| Palette::locations(items, cx).with_placeholder(title));
        self.attach_palette(palette, window, cx);
    }

    fn open_plugin_terminal(
        &mut self,
        title: &str,
        program: &str,
        args: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.as_ref().map(|r| r.path.clone());
        let Some(profile) = program_profile(title, program, args, root.as_deref()) else {
            self.notify(tf("plugins.program_missing", &[("program", &program)]), false, cx);
            return;
        };
        let panel = self.terminal_panel(window, cx);
        self.terminal_visible = true;
        self.problems_visible = false;
        panel.update(cx, |p, cx| p.run_program(profile, window, cx));
        cx.notify();
    }

    /// Lists the folder's tasks in the palette.
    fn on_run_task(&mut self, _: &RunTask, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.as_ref().map(|r| r.path.clone()) else {
            self.notify(t("notice.open_folder_first"), false, cx);
            return;
        };
        let (tasks, error) = crate::tasks::detect(&root);
        if let Some(e) = error {
            self.notify(e, true, cx);
        }
        if tasks.is_empty() {
            self.notify(t("tasks.none"), false, cx);
            return;
        }
        let items = tasks.iter().map(|t| (t.name.clone(), t.command.clone())).collect();
        self.task_choices = tasks;
        let palette = cx.new(|cx| Palette::tasks(items, cx));
        self.attach_palette(palette, window, cx);
    }

    fn on_rerun_task(&mut self, _: &RerunTask, window: &mut Window, cx: &mut Context<Self>) {
        match self.last_task.clone() {
            Some(task) => self.run_task(task, window, cx),
            None => self.on_run_task(&RunTask, window, cx),
        }
    }

    /// Runs a task in a new terminal tab (the user's shell, so its PATH applies).
    fn run_task(&mut self, task: crate::tasks::Task, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.terminal_panel(window, cx);
        self.terminal_visible = true;
        self.problems_visible = false;
        // With a problem matcher, errors in the output go to the Problems list.
        let output = task.matcher.clone().zip(self.root.as_ref()).map(|(matcher, root)| crate::terminal::TaskOutput {
            name: task.name.clone(),
            matcher,
            background: task.background.clone(),
            root: root.path.clone(),
        });
        panel.update(cx, |p, cx| p.run_task(&task.command, output, window, cx));
        self.last_task = Some(task);
        cx.notify();
    }

    /// Runs the folder's task called `name` (debug builds: `EMBER_DEV_OPEN=task=NAME`).
    #[cfg(debug_assertions)]
    pub(crate) fn run_task_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.as_ref().map(|r| r.path.clone()) else { return };
        if let Some(task) = crate::tasks::detect(&root).0.into_iter().find(|t| t.name == name) {
            self.run_task(task, window, cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn last_task_for_test(&self) -> Option<String> {
        self.last_task.as_ref().map(|t| t.command.clone())
    }

    fn on_new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.terminal_panel(window, cx);
        self.terminal_visible = true;
        self.problems_visible = false;
        panel.update(cx, |p, cx| p.new_terminal(None, window, cx));
        cx.notify();
    }

    fn on_kill_terminal(&mut self, _: &KillTerminal, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((panel, _)) = &self.terminal {
            panel.update(cx, |p, cx| p.kill_active(cx));
        }
    }

    #[cfg(test)]
    pub(crate) fn terminal_for_test(&self) -> Option<Entity<TerminalPanel>> {
        self.terminal.as_ref().filter(|_| self.terminal_visible).map(|(p, _)| p.clone())
    }

    // ------------------------------------------------------------ find

    /// Opens (creating on first use) the find bar for the active editor.
    fn show_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<FindBar>> {
        let editor = self.active_editor()?.clone();
        let bar = match &self.find {
            Some((bar, _)) => bar.clone(),
            None => {
                let bar = cx.new(FindBar::new);
                let sub = cx.subscribe_in(&bar, window, |this, _, ev: &FindEvent, window, cx| match ev {
                    FindEvent::Closed => {
                        this.find_visible = false;
                        if let Some(editor) = this.active_editor() {
                            window.focus(&editor.focus_handle(cx));
                        }
                        cx.notify();
                    }
                });
                self.find = Some((bar.clone(), sub));
                bar
            }
        };
        self.find_visible = true;
        bar.update(cx, |b, cx| b.set_editor(Some(editor), cx));
        cx.notify();
        Some(bar)
    }

    /// The editor's selection, if it's a short single line (used to seed Find).
    fn find_seed(&self, cx: &App) -> Option<String> {
        let e = self.active_editor()?.read(cx);
        let range = e.state.selections().primary().range();
        let text = e.state.buffer.slice(range).to_string();
        (!text.is_empty() && !text.contains('\n') && text.chars().count() <= 200).then_some(text)
    }

    fn on_replace_in_files(&mut self, _: &ReplaceInFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.on_find_in_files(&FindInFiles, window, cx);
        self.search.update(cx, |s, cx| s.show_replace(window, cx));
    }

    fn on_find_in_files(&mut self, _: &FindInFiles, window: &mut Window, cx: &mut Context<Self>) {
        let seed = self.find_seed(cx);
        self.sidebar_visible = true;
        self.sidebar_view = SidebarView::Search;
        self.search.update(cx, |s, cx| s.focus_query(seed, window, cx));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn search_for_test(&self) -> Entity<SearchPanel> {
        self.search.clone()
    }

    fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let seed = self.find_seed(cx);
        if let Some(bar) = self.show_find_bar(window, cx) {
            bar.update(cx, |b, cx| b.focus_query(seed, window, cx));
        }
    }

    fn on_find_replace(&mut self, _: &FindReplace, window: &mut Window, cx: &mut Context<Self>) {
        let seed = self.find_seed(cx);
        if let Some(bar) = self.show_find_bar(window, cx) {
            bar.update(cx, |b, cx| {
                b.show_replace = true;
                b.focus_query(seed.clone(), window, cx);
                if seed.is_some() {
                    b.focus_replace(window, cx);
                }
            });
        }
    }

    /// F3 / Shift+F3 while the editor (not the bar) has focus.
    fn on_find_next(&mut self, _: &crate::find::FindNext, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = self.visible_find_bar() {
            bar.update(cx, |b, cx| b.find_next(&crate::find::FindNext, window, cx));
        }
    }

    fn on_find_prev(&mut self, _: &crate::find::FindPrev, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = self.visible_find_bar() {
            bar.update(cx, |b, cx| b.find_prev(&crate::find::FindPrev, window, cx));
        }
    }

    fn visible_find_bar(&self) -> Option<Entity<FindBar>> {
        self.find.as_ref().filter(|_| self.find_visible).map(|(b, _)| b.clone())
    }

    #[cfg(test)]
    pub(crate) fn find_bar_for_test(&self) -> Option<Entity<FindBar>> {
        self.visible_find_bar()
    }

    fn cur(&self) -> &EditorGroup {
        &self.groups[self.group]
    }

    fn cur_mut(&mut self) -> &mut EditorGroup {
        &mut self.groups[self.group]
    }

    /// Every open editor tab, in every group.
    fn all_editors(&self) -> Vec<Entity<Editor>> {
        self.groups.iter().flat_map(|g| g.editors.iter().cloned()).collect()
    }

    /// One editor per open document (split views of a file count once).
    fn documents(&self, cx: &App) -> Vec<Entity<Editor>> {
        let mut docs: Vec<Entity<Editor>> = Vec::new();
        for e in self.all_editors() {
            if !docs.iter().any(|d| d.read(cx).is_view_of(e.read(cx))) {
                docs.push(e);
            }
        }
        docs
    }

    /// The group and position of an editor tab.
    fn locate(&self, editor: &Entity<Editor>) -> Option<(usize, usize)> {
        self.groups
            .iter()
            .enumerate()
            .find_map(|(g, group)| group.editors.iter().position(|e| e == editor).map(|i| (g, i)))
    }

    /// Index ranges of `groups` that share a column, left to right.
    fn columns(&self) -> Vec<std::ops::Range<usize>> {
        let mut cols: Vec<std::ops::Range<usize>> = Vec::new();
        for (i, grp) in self.groups.iter().enumerate() {
            match cols.last_mut() {
                Some(r) if self.groups[r.start].column == grp.column => r.end = i + 1,
                _ => cols.push(i..i + 1),
            }
        }
        cols
    }

    /// The groups in the same column as group `g`.
    fn column_of(&self, g: usize) -> std::ops::Range<usize> {
        self.columns().into_iter().find(|r| r.contains(&g)).unwrap_or(g..g + 1)
    }

    /// The width share of group `g`'s column as a flex-grow factor. The
    /// factors of all columns sum to the column count, so the columns always
    /// fill the row (factors summing below one would leave space empty).
    fn column_share(&self, g: usize) -> f32 {
        let cols = self.columns();
        let total: f32 = cols.iter().map(|r| self.groups[r.start].weight).sum();
        self.groups[g].weight / total.max(f32::EPSILON) * cols.len() as f32
    }

    /// The height share of group `g` within its column, as a flex-grow
    /// factor (summing to the number of groups in the column).
    fn row_share(&self, g: usize) -> f32 {
        let col = self.column_of(g);
        let total: f32 = self.groups[col.clone()].iter().map(|grp| grp.height).sum();
        self.groups[g].height / total.max(f32::EPSILON) * col.len() as f32
    }

    /// A column id no group uses yet.
    fn new_column_id(&self) -> usize {
        self.groups.iter().map(|grp| grp.column).max().map_or(0, |m| m + 1)
    }

    /// Moves the divider left of the column that starts with group `g` to `x`
    /// (pixels from the left of the editor area, `width` wide), between its
    /// two neighbouring columns only.
    fn drag_group_divider(&mut self, g: usize, x: f32, width: f32) {
        let cols = self.columns();
        let Some(k) = cols.iter().position(|r| r.start == g) else { return };
        let mut sizes: Vec<f32> = cols.iter().map(|r| self.groups[r.start].weight).collect();
        drag_boundary(&mut sizes, k, x, width, MIN_GROUP_WIDTH);
        for (r, w) in cols.into_iter().zip(sizes) {
            for grp in &mut self.groups[r] {
                grp.weight = w;
            }
        }
    }

    /// Moves the divider above group `g` to `y` (pixels from the top of the
    /// editor area, `height` tall), between it and the group above only.
    fn drag_row_divider(&mut self, g: usize, y: f32, height: f32) {
        let col = self.column_of(g);
        if g == col.start {
            return;
        }
        let mut sizes: Vec<f32> = self.groups[col.clone()].iter().map(|grp| grp.height).collect();
        drag_boundary(&mut sizes, g - col.start, y, height, MIN_GROUP_HEIGHT);
        for (grp, h) in self.groups[col].iter_mut().zip(sizes) {
            grp.height = h;
        }
    }

    /// Makes group `g` the focused one, focusing its active editor.
    fn focus_group(&mut self, g: usize, window: &mut Window, cx: &mut Context<Self>) {
        if g >= self.groups.len() {
            return;
        }
        self.group = g;
        if self.cur().editors.is_empty() {
            window.focus(&self.focus_handle);
            self.update_title(window, cx);
            cx.notify();
        } else {
            let ix = self.cur().active.min(self.cur().editors.len() - 1);
            self.activate(ix, window, cx);
        }
    }

    /// A click inside group `g` makes it the focused one.
    fn group_clicked(&mut self, g: usize, window: &mut Window, cx: &mut Context<Self>) {
        if g != self.group && g < self.groups.len() {
            self.group = g;
            if self.active_page.is_some() && g != 0 {
                self.active_page = None;
            }
            self.update_title(window, cx);
            let ix = self.cur().active;
            if let Some(editor) = self.cur().editors.get(ix).cloned() {
                let rel = editor.read(cx).path().and_then(|p| {
                    let root = self.root.as_ref()?;
                    p.strip_prefix(&root.path).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
                });
                self.claude.update(cx, |c, cx| c.set_active_file(rel.clone(), cx));
                self.plugins.update(cx, |p, cx| p.set_active_file(rel, cx));
                if self.find_visible
                    && let Some((bar, _)) = &self.find
                {
                    bar.update(cx, |b, cx| b.set_editor(Some(editor), cx));
                }
            }
            cx.notify();
        }
    }

    /// Opens the active editor again in a new group to its right.
    fn on_split_editor_right(&mut self, _: &SplitEditorRight, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        let view = editor.update(cx, |e, cx| e.new_view(cx));
        // A new column right of this one takes half of its width; the others keep theirs.
        self.insert_in_new_column(view, window, cx);
    }

    /// Opens the active editor again in a new group below it.
    fn on_split_editor_down(&mut self, _: &SplitEditorDown, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        let view = editor.update(cx, |e, cx| e.new_view(cx));
        // The new group takes half of this one's height, in the same column.
        let half = self.cur().height / 2.;
        self.cur_mut().height = half;
        let (weight, column) = (self.cur().weight, self.cur().column);
        self.groups.insert(self.group + 1, EditorGroup { weight, column, height: half, ..Default::default() });
        self.group += 1;
        self.insert_editor(view, window, cx);
    }

    fn on_focus_next_group(&mut self, _: &FocusNextGroup, window: &mut Window, cx: &mut Context<Self>) {
        let next = (self.group + 1) % self.groups.len();
        self.active_page = None;
        self.focus_group(next, window, cx);
    }

    fn on_focus_previous_group(&mut self, _: &FocusPreviousGroup, window: &mut Window, cx: &mut Context<Self>) {
        let prev = (self.group + self.groups.len() - 1) % self.groups.len();
        self.active_page = None;
        self.focus_group(prev, window, cx);
    }

    /// Moves the active tab to the next group (a new one if this is the last).
    fn on_move_editor_to_next_group(&mut self, _: &MoveEditorToNextGroup, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        if self.group + 1 == self.groups.len() {
            if self.cur().editors.len() == 1 && self.column_of(self.group).len() == 1 {
                return; // already alone at the right edge
            }
            let column = self.new_column_id();
            self.groups.push(EditorGroup { column, ..Default::default() });
        }
        self.move_editor(&editor, self.group + 1, window, cx);
    }

    fn on_move_editor_to_previous_group(
        &mut self,
        _: &MoveEditorToPreviousGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.active_editor().cloned() else { return };
        if self.group == 0 {
            if self.cur().editors.len() == 1 && self.column_of(0).len() == 1 {
                return; // already alone at the left edge
            }
            let column = self.new_column_id();
            self.groups.insert(0, EditorGroup { column, ..Default::default() });
            self.group += 1;
        }
        self.move_editor(&editor, self.group - 1, window, cx);
    }

    /// Moves a tab to group `to` (where a view of the same file is replaced by it).
    fn move_editor(&mut self, editor: &Entity<Editor>, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from, ix)) = self.locate(editor) else { return };
        if from == to {
            return;
        }
        self.groups[from].editors.remove(ix);
        let from_active = self.groups[from].active;
        if from_active > ix || from_active >= self.groups[from].editors.len() {
            self.groups[from].active = from_active.saturating_sub(1);
        }
        let mut to = to;
        if self.groups[from].editors.is_empty() && self.groups.len() > 1 {
            self.groups.remove(from);
            if to > from {
                to -= 1;
            }
        }
        // A group shows each document once: drop the view already there.
        let twin = self.groups[to].editors.iter().position(|e| e.read(cx).is_view_of(editor.read(cx)));
        if let Some(t) = twin {
            self.groups[to].editors.remove(t);
        }
        self.groups[to].editors.push(editor.clone());
        self.group = to;
        let last = self.cur().editors.len() - 1;
        self.activate(last, window, cx);
    }

    /// Whether another tab shows the same document as `editor`.
    fn has_other_view(&self, editor: &Entity<Editor>, cx: &App) -> bool {
        self.all_editors().iter().any(|e| e != editor && e.read(cx).is_view_of(editor.read(cx)))
    }

    fn active_editor(&self) -> Option<&Entity<Editor>> {
        if self.active_page.is_some() {
            return None;
        }
        self.cur().editors.get(self.cur().active)
    }

    /// Opens (or shows) the Settings tab and focuses its search box.
    fn on_open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_page.is_none() {
            let plugins = self.plugins.clone();
            let page = cx.new(|cx| SettingsPage::new(Some(plugins), cx));
            let sub = cx.subscribe(&page, |this, _, ev: &SettingsPageEvent, cx| match ev {
                SettingsPageEvent::Changed("workbench", "theme") => {
                    let name = cx.settings().workbench.theme.clone();
                    cx.set_global(ThemeState(ember_theme::builtin_theme(&name)));
                }
                SettingsPageEvent::Changed("workbench", "icon_theme") => this.apply_icon_theme(cx),
                SettingsPageEvent::Changed("workbench", "language") => {
                    let code = cx.settings().workbench.language.clone();
                    ember_i18n::set_language(&code);
                    let _ = this;
                    cx.refresh_windows(); // labels are looked up while rendering
                }
                SettingsPageEvent::Changed(..) => {}
                SettingsPageEvent::PluginChanged => this.plugins.update(cx, |p, cx| p.settings_changed(cx)),
            });
            self.settings_page = Some((page, sub));
        }
        self.active_page = Some(Page::Settings);
        self.group = 0;
        if let Some((page, _)) = &self.settings_page {
            page.read(cx).focus_search(window, cx);
        }
        self.update_title(window, cx);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_page = None;
        self.close_page(Page::Settings, window, cx);
    }

    /// Opens (or shows) the Extensions tab.
    fn on_show_extensions(&mut self, _: &ShowExtensions, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.plugins.clone();
        let page = self.extensions_page.get_or_insert_with(|| cx.new(|cx| ExtensionsPage::new(store, cx))).clone();
        self.active_page = Some(Page::Extensions);
        self.group = 0;
        page.read(cx).focus_search(window, cx);
        self.update_title(window, cx);
        cx.notify();
    }

    fn close_extensions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.extensions_page = None;
        self.close_page(Page::Extensions, window, cx);
    }

    /// Lists the active file's symbols (functions, types…) to jump to.
    fn on_go_to_symbol(&mut self, _: &GoToSymbol, _: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor().cloned() else { return };
        self.lsp.update(cx, |l, cx| l.document_symbols(editor, cx));
    }

    /// Go to Symbol in Workspace (Ctrl+T): a palette that asks the language
    /// servers for matching symbols as the query changes.
    fn on_go_to_workspace_symbol(&mut self, _: &GoToWorkspaceSymbol, window: &mut Window, cx: &mut Context<Self>) {
        let palette = cx.new(Palette::workspace_symbols);
        self.attach_palette(palette, window, cx);
        self.lsp.update(cx, |l, cx| l.workspace_symbols(String::new(), cx));
    }

    /// Searches workspace symbols for `query` once typing pauses.
    fn search_workspace_symbols(&mut self, query: String, cx: &mut Context<Self>) {
        self.symbol_search = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SYMBOL_SEARCH_DELAY).await;
            this.update(cx, |this, cx| this.lsp.update(cx, |l, cx| l.workspace_symbols(query, cx))).ok();
        }));
    }

    /// Shows the Claude panel and focuses its message box.
    fn on_show_claude(&mut self, _: &ShowClaude, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_visible = true;
        self.claude.update(cx, |c, cx| c.refresh_account(cx));
        self.claude.read(cx).focus_input(window, cx);
        cx.notify();
    }

    /// The activity-bar button: shows the chat panel, or hides it when shown.
    fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat_visible {
            self.chat_visible = false;
            self.focus_main(window, cx);
            cx.notify();
        } else {
            self.on_show_claude(&ShowClaude, window, cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn chat_visible_for_test(&self) -> bool {
        self.chat_visible
    }

    #[cfg(test)]
    pub(crate) fn claude_for_test(&self) -> Entity<crate::claude_panel::ClaudePanel> {
        self.claude.clone()
    }

    /// Opens (or shows) the Keyboard Shortcuts tab.
    fn on_open_keyboard_shortcuts(&mut self, _: &OpenKeyboardShortcuts, window: &mut Window, cx: &mut Context<Self>) {
        if self.keybindings_page.is_none() {
            let page = cx.new(KeybindingsPage::new);
            let sub = cx.subscribe(&page, |this, _, ev: &KeybindingsPageEvent, cx| match ev {
                KeybindingsPageEvent::Changed(errors) => {
                    for e in errors {
                        this.notify(e.clone(), true, cx);
                    }
                    cx.notify();
                }
            });
            self.keybindings_page = Some((page, sub));
        }
        self.active_page = Some(Page::Keybindings);
        self.group = 0;
        if let Some((page, _)) = &self.keybindings_page {
            let search = page.read(cx).search_input();
            window.focus(&search.focus_handle(cx));
        }
        self.update_title(window, cx);
        cx.notify();
    }

    fn close_keybindings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keybindings_page = None;
        self.close_page(Page::Keybindings, window, cx);
    }

    /// Opens keybindings.toml (created with a header comment if missing).
    fn on_open_keybindings_file(&mut self, _: &OpenKeybindingsFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = crate::user_keybindings_path() else {
            self.notify(t("notice.theme_session"), false, cx);
            return;
        };
        if !path.exists()
            && let Err(e) = ember_settings::keybindings::set_command(&path, "", &[])
        {
            self.notify(e.to_string(), true, cx);
        }
        self.open_file(path, window, cx);
    }

    #[cfg(test)]
    pub(crate) fn keybindings_page_for_test(&self) -> Option<Entity<KeybindingsPage>> {
        (self.active_page == Some(Page::Keybindings))
            .then(|| self.keybindings_page.as_ref().map(|(p, _)| p.clone()))
            .flatten()
    }

    fn close_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_page == Some(page) {
            self.active_page = None;
            self.focus_main(window, cx);
        }
        self.update_title(window, cx);
        cx.notify();
    }

    fn page_title(page: Page) -> &'static str {
        match page {
            Page::Settings => t("settings.title"),
            Page::Extensions => t("ext.title"),
            Page::Keybindings => t("keys.title"),
        }
    }

    #[cfg(test)]
    pub(crate) fn extensions_page_for_test(&self) -> Option<Entity<ExtensionsPage>> {
        (self.active_page == Some(Page::Extensions)).then(|| self.extensions_page.clone()).flatten()
    }

    /// Opens the user settings file (created with a comment if missing).
    fn on_open_settings_file(&mut self, _: &OpenSettingsFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = crate::user_settings_path() else {
            self.notify(t("notice.theme_session"), false, cx);
            return;
        };
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, "# Ember Code settings. See docs/user-guide/settings.md\n");
        }
        self.open_file(path, window, cx);
    }

    /// Imports the user's VS Code settings into the Ember settings file.
    fn on_import_vscode_settings(&mut self, _: &ImportVsCodeSettings, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = crate::user_settings_path() else {
            self.notify(t("notice.theme_session"), false, cx);
            return;
        };
        match ember_settings::vscode::settings_files().into_iter().next() {
            Some(source) => self.import_vscode_settings(source, target, window, cx),
            None => self.notify(t("import.not_found"), false, cx),
        }
    }

    /// Imports the user's VS Code keybindings.json into keybindings.toml.
    fn on_import_vscode_keybindings(
        &mut self,
        _: &ImportVsCodeKeybindings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ember_settings::vscode_keys::keybindings_files().into_iter().next() {
            Some(source) => self.import_vscode_keybindings(source, crate::user_keybindings_path(), window, cx),
            None => self.notify(t("import_keys.not_found"), false, cx),
        }
    }

    /// Translates `source` (a VS Code keybindings.json), shows what will
    /// change, and after confirmation saves it to `target` (when there is one)
    /// and applies it.
    pub(crate) fn import_vscode_keybindings(
        &mut self,
        source: PathBuf,
        target: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = match std::fs::read_to_string(&source) {
            Ok(t) => t,
            Err(e) => {
                return self.notify(tf("notice.couldnt_open", &[("path", &source.display()), ("error", &e)]), true, cx);
            }
        };
        let import = match ember_settings::vscode::parse_jsonc(&text) {
            Ok(json) => ember_settings::vscode_keys::translate_keybindings(&json),
            Err(e) => return self.notify(tf("import.invalid", &[("error", &e)]), true, cx),
        };
        if import.commands.is_empty() {
            return self.notify(t("import_keys.nothing"), false, cx);
        }
        let mut detail: Vec<String> = import
            .commands
            .iter()
            .take(14)
            .map(|(command, keys)| {
                let shown: Vec<String> = keys
                    .iter()
                    .map(|k| if k.is_empty() { t("keys.remove").to_string() } else { crate::actions::display_keys(k) })
                    .collect();
                format!("{command}: {}", shown.join(", "))
            })
            .collect();
        if import.commands.len() > 14 {
            detail.push(tf("import.more", &[("count", &(import.commands.len() - 14))]));
        }
        if !import.skipped.is_empty() {
            detail.push(String::new());
            detail.push(tf("import_keys.skipped", &[("count", &import.skipped.len())]));
        }
        let answer = window.prompt(
            PromptLevel::Info,
            &tf("import_keys.confirm", &[("count", &import.commands.len())]),
            Some(&detail.join("\n")),
            &[t("import.import"), t("common.cancel")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update(cx, |this, cx| {
                let mut user =
                    cx.try_global::<crate::keymap::UserKeybindings>().map(|u| u.0.clone()).unwrap_or_default();
                for (command, keys) in &import.commands {
                    if let Some(path) = &target
                        && let Err(e) = ember_settings::keybindings::set_command(path, command, keys)
                    {
                        this.notify(e.to_string(), true, cx);
                    }
                    user.retain(|b| b.command != *command);
                    user.extend(keys.iter().map(|k| ember_settings::keybindings::UserBinding {
                        command: command.to_string(),
                        keys: k.clone(),
                    }));
                }
                for e in crate::keymap::apply(user, cx) {
                    this.notify(e, true, cx);
                }
                this.notify(
                    tf("import_keys.done", &[("count", &import.commands.len()), ("skipped", &import.skipped.len())]),
                    false,
                    cx,
                );
                cx.refresh_windows();
            })
            .ok();
        })
        .detach();
    }

    /// Translates `source` (a VS Code settings.json), shows what will change,
    /// and after confirmation writes it into `target` and applies it.
    pub(crate) fn import_vscode_settings(
        &mut self,
        source: PathBuf,
        target: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = match std::fs::read_to_string(&source) {
            Ok(t) => t,
            Err(e) => {
                return self.notify(tf("notice.couldnt_open", &[("path", &source.display()), ("error", &e)]), true, cx);
            }
        };
        let import = match ember_settings::vscode::parse_jsonc(&text) {
            Ok(json) => ember_settings::vscode::translate(&json),
            Err(e) => return self.notify(tf("import.invalid", &[("error", &e)]), true, cx),
        };
        if import.settings.is_empty() {
            return self.notify(t("import.nothing"), false, cx);
        }
        let mut detail: Vec<String> = import
            .settings
            .iter()
            .take(12)
            .map(|s| format!("{} → {} = {}", s.from, s.key.join("."), s.value.to_string().trim()))
            .collect();
        if import.settings.len() > 12 {
            detail.push(tf("import.more", &[("count", &(import.settings.len() - 12))]));
        }
        if !import.skipped.is_empty() {
            detail.push(String::new());
            detail.push(tf("import.skipped", &[("count", &import.skipped.len())]));
        }
        let answer = window.prompt(
            PromptLevel::Info,
            &tf("import.confirm", &[("count", &import.settings.len())]),
            Some(&detail.join("\n")),
            &[t("import.import"), t("common.cancel")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update(cx, |this, cx| {
                let mut written = 0;
                for s in &import.settings {
                    match ember_settings::set_value(&target, &s.key, s.value.clone()) {
                        Ok(()) => written += 1,
                        Err(e) => this.notify(e.to_string(), true, cx),
                    }
                }
                let root = this.root.as_ref().map(|r| r.path.clone());
                this.reload_settings(root.as_deref(), cx);
                cx.refresh_windows();
                this.notify(tf("import.done", &[("count", &written), ("skipped", &import.skipped.len())]), false, cx);
            })
            .ok();
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn settings_page_for_test(&self) -> Option<Entity<SettingsPage>> {
        (self.active_page == Some(Page::Settings))
            .then(|| self.settings_page.as_ref().map(|(p, _)| p.clone()))
            .flatten()
    }

    #[cfg(test)]
    pub(crate) fn outline_for_test(&self) -> Entity<crate::outline::OutlinePanel> {
        self.outline.clone()
    }

    #[cfg(test)]
    pub(crate) fn palette_for_test(&self) -> Option<Entity<Palette>> {
        self.palette.as_ref().map(|(p, _)| p.clone())
    }

    #[cfg(test)]
    pub(crate) fn files_for_test(&self) -> Option<usize> {
        self.files.as_ref().map(|f| f.len())
    }

    /// Whether the sidebar is showing, and whether it shows the explorer.
    #[cfg(test)]
    pub(crate) fn sidebar_for_test(&self) -> (bool, bool) {
        (self.sidebar_visible, self.sidebar_view == SidebarView::Explorer)
    }

    #[cfg(test)]
    pub(crate) fn explorer_for_test(&self) -> Entity<Explorer> {
        self.explorer.clone()
    }

    /// The active tab of group `g` (tests only).
    #[cfg(test)]
    pub(crate) fn group_editor_for_test(&self, g: usize) -> Option<Entity<Editor>> {
        let group = self.groups.get(g)?;
        group.editors.get(group.active).cloned()
    }

    #[cfg(test)]
    pub(crate) fn editor_paths_for_test(&self, cx: &App) -> Vec<Option<PathBuf>> {
        self.all_editors().iter().map(|e| e.read(cx).path().map(Path::to_path_buf)).collect()
    }

    /// Each group's tabs (file paths), and which group has focus.
    #[cfg(test)]
    pub(crate) fn groups_for_test(&self, cx: &App) -> (Vec<Vec<Option<PathBuf>>>, usize) {
        let groups = self
            .groups
            .iter()
            .map(|g| g.editors.iter().map(|e| e.read(cx).path().map(Path::to_path_buf)).collect())
            .collect();
        (groups, self.group)
    }

    #[cfg(test)]
    pub(crate) fn notices_for_test(&self) -> Vec<String> {
        self.notices.iter().map(|n| n.message.to_string()).collect()
    }

    #[cfg(test)]
    pub(crate) fn active_editor_for_test(&self) -> Option<Entity<Editor>> {
        self.active_editor().cloned()
    }

    fn update_title(&self, window: &mut Window, cx: &App) {
        let mut parts = Vec::new();
        if let Some(page) = self.active_page {
            parts.push(Self::page_title(page).to_string());
        } else if let Some(e) = self.active_editor() {
            parts.push(e.read(cx).title());
        }
        if let Some(r) = &self.root {
            parts.push(r.name());
        }
        parts.push("Ember Code".into());
        window.set_window_title(&parts.join(" — "));
    }

    fn close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.cur().editors.get(ix).cloned() else { return };
        self.close_editor_tab(editor, window, cx);
    }

    fn close_tab_in(&mut self, g: usize, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.groups.get(g).and_then(|grp| grp.editors.get(ix)).cloned() else { return };
        self.close_editor_tab(editor, window, cx);
    }

    /// Closes a tab, asking first if it has unsaved changes no other tab shows.
    fn close_editor_tab(&mut self, editor: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        if editor.read(cx).state.is_dirty() && !self.has_other_view(&editor, cx) {
            let name = editor.read(cx).title();
            let answer = window.prompt(
                PromptLevel::Warning,
                &tf("prompt.save_before_close", &[("name", &name)]),
                Some(t("prompt.changes_lost")),
                &[t("common.save"), t("common.dont_save"), t("common.cancel")],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                let Ok(choice) = answer.await else { return };
                this.update_in(cx, |this, window, cx| match choice {
                    0 => {
                        editor.update(cx, |e, cx| e.save_now(window, cx));
                        // Close once the save has landed and the buffer is clean.
                        let sub = cx.observe_in(&editor, window, move |this, ed, window, cx| {
                            if !ed.read(cx).state.is_dirty() {
                                this.remove_editor(&ed, window, cx);
                            }
                        });
                        this._subscriptions.push(sub);
                    }
                    1 => {
                        this.remove_editor(&editor, window, cx);
                    }
                    _ => {}
                })
                .ok();
            })
            .detach();
        } else {
            self.remove_editor(&editor, window, cx);
        }
    }

    fn remove_editor(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((g, ix)) = self.locate(editor) else { return };
        let removed = self.groups[g].editors.remove(ix);
        if !self.has_other_view(&removed, cx)
            && let Some(path) = removed.read(cx).path().map(Path::to_path_buf)
        {
            self.lsp.update(cx, |l, cx| l.close_editor(&path, cx));
        }
        // An emptied group goes away, unless it is the only one.
        if self.groups[g].editors.is_empty() && self.groups.len() > 1 {
            self.groups.remove(g);
            if self.group > g || self.group >= self.groups.len() {
                self.group = self.group.saturating_sub(1);
            }
            if g <= self.group || self.active_page.is_none() {
                let focus = self.group;
                self.focus_group(focus, window, cx);
            }
            cx.notify();
            return;
        }
        let group = &mut self.groups[g];
        let next = if group.active > ix || group.active >= group.editors.len() {
            group.active.saturating_sub(1)
        } else {
            group.active
        };
        group.active = next.min(group.editors.len().saturating_sub(1));
        if g != self.group {
            cx.notify();
            return;
        }
        if self.cur().editors.is_empty() {
            self.cur_mut().active = 0;
            self.find_visible = false;
            if let Some((bar, _)) = &self.find {
                bar.update(cx, |b, cx| b.set_editor(None, cx));
            }
            window.focus(&self.focus_handle);
            self.update_title(window, cx);
        } else if self.active_page.is_none() {
            let next = self.cur().active;
            self.activate(next, window, cx);
        }
        cx.notify();
    }

    pub fn dirty_count(&self, cx: &App) -> usize {
        self.documents(cx).iter().filter(|e| e.read(cx).state.is_dirty()).count()
    }

    // ------------------------------------------------------------ palette

    fn show_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        let palette = match mode {
            PaletteMode::Commands => {
                let extra =
                    self.plugins.read(cx).commands().into_iter().map(|c| (c.label, c.plugin_id, c.id)).collect();
                cx.new(|cx| Palette::commands_with(extra, cx))
            }
            PaletteMode::Themes => {
                let current = cx.theme().name.clone();
                self.theme_before_preview = Some(current.clone());
                cx.new(|cx| Palette::themes(&current, cx))
            }
            PaletteMode::Files => {
                if self.root.is_none() && self.all_editors().is_empty() {
                    self.notify(t("notice.open_folder_first"), false, cx);
                    return;
                }
                let root = self.root.as_ref().map(|r| r.path.clone());
                let files = self.files.clone().or_else(|| {
                    // No folder open: offer the open editors instead.
                    self.root.is_none().then(|| {
                        Arc::new(
                            self.documents(cx)
                                .iter()
                                .filter_map(|e| e.read(cx).path().map(Path::to_path_buf))
                                .collect(),
                        )
                    })
                });
                cx.new(|cx| Palette::files(root.as_deref(), files, cx))
            }
            PaletteMode::Branches => return self.on_git_switch_branch(&GitSwitchBranch, window, cx),
            PaletteMode::Languages => cx.new(Palette::languages),
            PaletteMode::WorkspaceSymbols => {
                return self.on_go_to_workspace_symbol(&GoToWorkspaceSymbol, window, cx);
            }
            // These need data from a language server; see the LSP events.
            PaletteMode::References
            | PaletteMode::CodeActions
            | PaletteMode::Rename
            | PaletteMode::Tasks
            | PaletteMode::InstallUrl
            | PaletteMode::DebugConfigs
            | PaletteMode::FileHistory => return,
        };
        self.attach_palette(palette, window, cx);
    }

    /// Shows `palette` and handles what the user picks in it.
    fn attach_palette(&mut self, palette: Entity<Palette>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(&palette, window, |this, source, ev: &PaletteEvent, window, cx| match ev {
            PaletteEvent::Dismissed => {
                if let Some(name) = this.theme_before_preview.take() {
                    cx.set_global(ThemeState(ember_theme::builtin_theme(&name)));
                }
                this.close_palette(window, cx);
            }
            PaletteEvent::Run(action) => {
                let action = action.boxed_clone();
                this.close_palette(window, cx);
                window.dispatch_action(action, cx);
            }
            PaletteEvent::OpenFile(path) => {
                let path = path.clone();
                this.close_palette(window, cx);
                this.open_file(path, window, cx);
            }
            PaletteEvent::PreviewTheme(name) => {
                cx.set_global(ThemeState(ember_theme::builtin_theme(name)));
                cx.refresh_windows();
            }
            PaletteEvent::ChooseTheme(name) => {
                this.theme_before_preview = None;
                this.apply_theme(name.clone(), cx);
                this.close_palette(window, cx);
            }
            PaletteEvent::ChooseLanguage(code) => {
                let code = code.clone();
                this.close_palette(window, cx);
                this.apply_language(code, cx);
            }
            PaletteEvent::RunPlugin { plugin_id, command } => {
                let (plugin_id, command) = (plugin_id.clone(), command.clone());
                this.close_palette(window, cx);
                this.plugins.update(cx, |p, cx| p.run_command(plugin_id, command, cx));
            }
            PaletteEvent::OpenLocation { path, range, encoding } => {
                let (path, range, encoding) = (path.clone(), *range, *encoding);
                this.close_palette(window, cx);
                this.open_file_lsp(path, range, encoding, window, cx);
            }
            PaletteEvent::ChooseIndex(ix) => {
                let ix = *ix;
                let mode = source.read(cx).mode();
                let tasks = mode == PaletteMode::Tasks;
                this.close_palette(window, cx);
                if mode == PaletteMode::DebugConfigs {
                    this.start_debug_config(ix, window, cx);
                } else if mode == PaletteMode::FileHistory {
                    this.open_commit_diff(ix, window, cx);
                } else if tasks {
                    if let Some(task) = this.task_choices.get(ix).cloned() {
                        this.run_task(task, window, cx);
                    }
                } else {
                    this.lsp.update(cx, |l, cx| l.choose_code_action(ix, cx));
                }
            }
            PaletteEvent::QueryChanged(query) => this.search_workspace_symbols(query.clone(), cx),
            PaletteEvent::InstallUrl(url) => {
                let url = url.clone();
                this.close_palette(window, cx);
                this.plugins.update(cx, |p, cx| p.install(crate::plugins::Source::Url(url), cx));
            }
            PaletteEvent::Rename(name) => {
                let name = name.clone();
                this.close_palette(window, cx);
                if let Some((editor, offset)) = this.rename_target.take() {
                    this.lsp.update(cx, |l, cx| l.rename(editor, offset, name, cx));
                }
            }
            PaletteEvent::ChooseBranch(branch) => {
                let branch = branch.clone();
                this.close_palette(window, cx);
                if !branch.is_current {
                    let label = tf("git.switched", &[("branch", &branch.name)]);
                    this.git.update(cx, |g, cx| {
                        g.run(t("git.switch_branch"), move |r| r.checkout(&branch).map(|_| Some(label)), cx)
                    });
                }
            }
        });
        window.focus(&palette.focus_handle(cx));
        self.palette_seq += 1;
        self.palette = Some((palette, sub));
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.symbol_search = None;
        self.focus_main(window, cx);
        cx.notify();
    }

    /// Focuses the active editor, or the workbench when there is none.
    fn focus_main(&self, window: &mut Window, cx: &App) {
        match self.active_editor() {
            Some(e) => window.focus(&e.focus_handle(cx)),
            None => window.focus(&self.focus_handle),
        }
    }

    /// Hides the sidebar. If the keyboard focus was in it, focus moves to the
    /// editor — a hidden panel can't receive keys, and shortcuts would stop.
    fn hide_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = false;
        let in_sidebar = self.explorer.focus_handle(cx).contains_focused(window, cx)
            || self.search.focus_handle(cx).contains_focused(window, cx)
            || self.scm.focus_handle(cx).contains_focused(window, cx);
        if in_sidebar {
            self.focus_main(window, cx);
        }
    }

    fn apply_theme(&mut self, name: String, cx: &mut Context<Self>) {
        cx.set_global(ThemeState(ember_theme::builtin_theme(&name)));
        let mut settings = cx.settings().clone();
        settings.workbench.theme = name.clone();
        cx.set_global(SettingsState(settings));
        match crate::user_settings_path() {
            Some(path) => {
                if let Err(e) = ember_settings::set_value(&path, &["workbench", "theme"], name) {
                    self.notify(tf("notice.theme_not_saved", &[("error", &e)]), true, cx);
                }
            }
            None => self.notify(t("notice.theme_session"), false, cx),
        }
        cx.refresh_windows();
    }

    // ------------------------------------------------------------ actions

    fn on_open_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        let rx =
            cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = rx.await
                && let Some(path) = paths.pop()
            {
                this.update_in(cx, |this, window, cx| this.open_folder(path, window, cx)).ok();
            }
        })
        .detach();
    }

    fn on_open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let rx =
            cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update_in(cx, |this, window, cx| {
                    for p in paths {
                        this.open_file(p, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn on_new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.add_editor(Buffer::new(), None, window, cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_page {
            Some(Page::Settings) => self.close_settings(window, cx),
            Some(Page::Extensions) => self.close_extensions(window, cx),
            Some(Page::Keybindings) => self.close_keybindings(window, cx),
            None => self.close_tab_at(self.cur().active, window, cx),
        }
    }

    fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cur().editors.is_empty() {
            self.activate((self.cur().active + 1) % self.cur().editors.len(), window, cx);
        }
    }

    fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cur().editors.is_empty() {
            self.activate((self.cur().active + self.cur().editors.len() - 1) % self.cur().editors.len(), window, cx);
        }
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_visible {
            self.hide_sidebar(window, cx);
        } else {
            self.sidebar_visible = true;
        }
        cx.notify();
    }

    /// Turns soft wrapping on or off in every editor and remembers the choice.
    fn on_toggle_word_wrap(&mut self, _: &ToggleWordWrap, _: &mut Window, cx: &mut Context<Self>) {
        let on = !cx.settings().editor.word_wrap;
        cx.update_global::<SettingsState, _>(|s, _| s.0.editor.word_wrap = on);
        if let Some(path) = crate::user_settings_path() {
            let _ = ember_settings::set_value(&path, &["editor", "word_wrap"], on);
        }
        cx.refresh_windows();
    }

    /// Shows or hides the minimap in every editor and remembers the choice.
    fn on_toggle_minimap(&mut self, _: &ToggleMinimap, _: &mut Window, cx: &mut Context<Self>) {
        let on = !cx.settings().editor.minimap;
        cx.update_global::<SettingsState, _>(|s, _| s.0.editor.minimap = on);
        if let Some(path) = crate::user_settings_path() {
            let _ = ember_settings::set_value(&path, &["editor", "minimap"], on);
        }
        cx.refresh_windows();
    }

    fn on_command_palette(&mut self, _: &CommandPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.show_palette(PaletteMode::Commands, window, cx);
    }

    fn on_quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.show_palette(PaletteMode::Files, window, cx);
    }

    fn on_select_language(&mut self, _: &SelectLanguage, window: &mut Window, cx: &mut Context<Self>) {
        self.show_palette(PaletteMode::Languages, window, cx);
    }

    /// Switches the UI language now and remembers it in the user settings.
    fn apply_language(&mut self, code: String, cx: &mut Context<Self>) {
        let applied = ember_i18n::set_language(&code);
        cx.update_global::<SettingsState, _>(|s, _| s.0.workbench.language = code.clone());
        if let Some(path) = crate::user_settings_path() {
            let _ = ember_settings::set_value(&path, &["workbench", "language"], code.as_str());
        }
        let name = ember_i18n::LANGUAGES.iter().find(|(c, _, _)| *c == applied).map_or(applied, |(_, n, _)| n);
        self.notify(tf("notice.language_set", &[("language", &name)]), false, cx);
        cx.refresh_windows();
    }

    fn on_select_theme(&mut self, _: &SelectTheme, window: &mut Window, cx: &mut Context<Self>) {
        self.show_palette(PaletteMode::Themes, window, cx);
    }

    fn on_quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self.dirty_count(cx);
        if dirty == 0 {
            cx.quit();
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &tf("prompt.unsaved_files", &[("count", &dirty)]),
            Some(t("prompt.quit_anyway")),
            &[t("prompt.quit_without_saving"), t("common.cancel")],
            cx,
        );
        cx.spawn(async move |_, cx| {
            if answer.await == Ok(0) {
                cx.update(|cx| cx.quit()).ok();
            }
        })
        .detach();
    }

    fn on_check_for_updates(&mut self, _: &CheckForUpdates, _: &mut Window, cx: &mut Context<Self>) {
        self.updates.update(cx, |u, cx| u.check(true, cx));
    }

    fn on_show_release_notes(&mut self, _: &ShowReleaseNotes, _: &mut Window, cx: &mut Context<Self>) {
        let url = self.updates.read(cx).release_url();
        cx.open_url(&url);
    }

    fn on_restart_to_update(&mut self, _: &RestartToUpdate, window: &mut Window, cx: &mut Context<Self>) {
        // Reopen the same folder after the restart.
        let args: Vec<std::ffi::OsString> = self.root.iter().map(|r| r.path.as_os_str().to_owned()).collect();
        let dirty = self.dirty_count(cx);
        if dirty == 0 {
            self.updates.update(cx, |u, cx| u.install_and_restart(args, cx));
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &tf("prompt.unsaved_files", &[("count", &dirty)]),
            Some(t("prompt.restart_discards")),
            &[t("prompt.restart_without_saving"), t("common.cancel")],
            cx,
        );
        let updates = self.updates.clone();
        cx.spawn(async move |_, cx| {
            if answer.await == Ok(0) {
                updates.update(cx, |u, cx| u.install_and_restart(args, cx)).ok();
            }
        })
        .detach();
    }

    // ------------------------------------------------------------ rendering

    fn titlebar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let page_title = self.active_page.map(|p| Self::page_title(p).to_string());
        let title: SharedString =
            match (&self.root, page_title.or_else(|| self.active_editor().map(|e| e.read(cx).title()))) {
                (Some(r), Some(name)) => format!("{name} — {}", r.name()).into(),
                (Some(r), None) => r.name().into(),
                (None, Some(name)) => name.into(),
                (None, None) => "".into(),
            };
        let control = |id: &'static str, icon: &'static str, area: WindowControlArea, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h_full()
                .window_control_area(area)
                .hover(move |s| if danger { s.bg(gpui::rgb(0xC42B1C)) } else { s.bg(c(ui.hover)) })
                .child(svg().path(icon).size(px(16.)).text_color(c(ui.text)))
        };
        div()
            .flex()
            .items_center()
            .h(px(34.))
            .flex_none()
            .bg(c(ui.titlebar))
            .border_b_1()
            .border_color(c(ui.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .h_full()
                    .flex_1()
                    .window_control_area(WindowControlArea::Drag)
                    .child(img(logo()).w(px(13.)).h(px(20.)))
                    .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).child("Ember Code"))
                    .child(div().flex_1().flex().justify_center().text_sm().text_color(c(ui.text_muted)).child(title)),
            )
            .when(cfg!(target_os = "windows"), |d| {
                d.child(control("win-min", "icons/win-min.svg", WindowControlArea::Min, false))
                    .child(control(
                        "win-max",
                        if window.is_maximized() { "icons/win-restore.svg" } else { "icons/win-max.svg" },
                        WindowControlArea::Max,
                        false,
                    ))
                    .child(control("win-close", "icons/win-close.svg", WindowControlArea::Close, true))
            })
    }

    fn activity_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let sidebar = self.sidebar_visible;
        let has_plugin_panels = !self.plugins.read(cx).panels().is_empty();
        let button = |id: &'static str, icon: &'static str, active: bool, tip: &'static str, keys: &'static str| {
            div()
                .id(id)
                .tooltip(crate::ui_kit::tooltip(t(tip), Some(keys)))
                .flex()
                .items_center()
                .justify_center()
                .w(px(48.))
                .h(px(44.))
                .cursor_pointer()
                .border_l_2()
                .border_color(if active { c(ui.accent) } else { gpui::transparent_black().into() })
                .hover(|s| s.bg(c(ui.hover)))
                .child(svg().path(icon).size(px(20.)).text_color(c(if active { ui.text } else { ui.text_muted })))
        };
        div()
            .flex()
            .flex_col()
            .justify_between()
            .w(px(48.))
            .flex_none()
            .bg(c(ui.activity_bar))
            .border_r_1()
            .border_color(c(ui.border))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        button(
                            "act-explorer",
                            "icons/files.svg",
                            sidebar && self.sidebar_view == SidebarView::Explorer,
                            "tip.explorer",
                            "ctrl-shift-e",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_sidebar_view(SidebarView::Explorer, window, cx)
                        })),
                    )
                    .child(
                        button(
                            "act-search",
                            "icons/search.svg",
                            sidebar && self.sidebar_view == SidebarView::Search,
                            "tip.search",
                            "ctrl-shift-f",
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| {
                                this.toggle_sidebar_view(SidebarView::Search, window, cx)
                            }),
                        ),
                    )
                    .child(
                        button(
                            "act-scm",
                            "icons/git-branch.svg",
                            sidebar && self.sidebar_view == SidebarView::SourceControl,
                            "tip.source_control",
                            "ctrl-shift-g",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_sidebar_view(SidebarView::SourceControl, window, cx)
                        })),
                    )
                    .child(
                        button("act-claude", "icons/sparkle.svg", self.chat_visible, "tip.claude", "alt-y")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_chat(window, cx))),
                    )
                    .child(
                        button(
                            "act-debug",
                            "icons/debug.svg",
                            sidebar && self.sidebar_view == SidebarView::Debug,
                            "tip.debug",
                            "ctrl-shift-d",
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.toggle_sidebar_view(SidebarView::Debug, window, cx)),
                        ),
                    )
                    .when(has_plugin_panels, |d| {
                        d.child(
                            button(
                                "act-plugins",
                                "icons/plug.svg",
                                sidebar && self.sidebar_view == SidebarView::Plugins,
                                "tip.plugin_panels",
                                "",
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_sidebar_view(SidebarView::Plugins, window, cx)
                            })),
                        )
                    })
                    .child(
                        button(
                            "act-extensions",
                            "icons/extensions.svg",
                            self.active_page == Some(Page::Extensions),
                            "ext.title",
                            "ctrl-shift-x",
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.on_show_extensions(&ShowExtensions, window, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .pb_1()
                    .child(
                        button(
                            "act-settings",
                            "icons/settings.svg",
                            self.active_page == Some(Page::Settings),
                            "settings.title",
                            "ctrl-,",
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.on_open_settings(&OpenSettings, window, cx))),
                    )
                    .child(
                        button("act-theme", "icons/palette.svg", false, "welcome.color_theme", "ctrl-k ctrl-t")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_palette(PaletteMode::Themes, window, cx)),
                            ),
                    )
                    .child(
                        button("act-commands", "icons/command.svg", false, "welcome.command_palette", "ctrl-shift-p")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_palette(PaletteMode::Commands, window, cx)),
                            ),
                    ),
            )
    }

    /// Activity-bar behaviour: clicking the active view hides the sidebar,
    /// clicking another view switches to it.
    fn toggle_sidebar_view(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_visible && self.sidebar_view == view {
            self.hide_sidebar(window, cx);
        } else {
            self.sidebar_visible = true;
            self.sidebar_view = view;
            if view == SidebarView::Search {
                self.search.update(cx, |s, cx| s.focus_query(None, window, cx));
            }
            if view == SidebarView::SourceControl {
                self.git.update(cx, |g, cx| g.refresh(cx));
                self.scm.read(cx).focus_message(window, cx);
            }
            if view == SidebarView::Debug {
                self.refresh_debug_configs(cx);
            }
        }
        cx.notify();
    }

    // ------------------------------------------------------------ debugging

    /// Breakpoints and the stopped line on every open editor.
    fn push_debug_marks(&mut self, cx: &mut Context<Self>) {
        let debug = self.debug.read(cx);
        type Marks = Vec<(usize, crate::editor::BreakpointMark)>;
        let marks: Vec<(Entity<Editor>, Marks, Option<usize>)> = self
            .all_editors()
            .iter()
            .filter_map(|e| {
                let path = e.read(cx).path()?.to_path_buf();
                let exec = self.exec_location.as_ref().filter(|(p, _)| *p == path).map(|(_, l)| l.saturating_sub(1));
                Some((e.clone(), debug.lines_for(&path), exec))
            })
            .collect();
        for (e, bps, exec) in marks {
            e.update(cx, |e, cx| e.set_debug_marks(bps, exec, cx));
        }
    }

    /// Configurations for the open folder: its launch file, or defaults.
    fn refresh_debug_configs(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.as_ref().map(|r| r.path.clone()) else { return };
        let file = self.active_editor().and_then(|e| e.read(cx).path().map(Path::to_path_buf));
        let (configs, error) = match ember_dap::LaunchFile::load(&root) {
            Ok(Some(c)) => (c, None),
            Ok(None) => (ember_dap::default_configurations(&root, file.as_deref(), ember_lsp::find_executable), None),
            Err(e) => (Vec::new(), Some(e)),
        };
        self.debug_panel.update(cx, |p, cx| {
            p.configs = configs;
            p.config_error = error;
            cx.notify();
        });
    }

    fn start_debug_config(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.as_ref().map(|r| r.path.clone()) else {
            self.notify(t("notice.open_folder_first"), false, cx);
            return;
        };
        let Some(config) = self.debug_panel.read(cx).configs.get(ix).cloned() else { return };
        // Debug what's on disk: save edited files first.
        for e in self.documents(cx) {
            if e.read(cx).state.is_dirty() && e.read(cx).path().is_some() {
                e.update(cx, |e, cx| e.save_now(window, cx));
            }
        }
        let file = self.active_editor().and_then(|e| e.read(cx).path().map(Path::to_path_buf));
        self.sidebar_visible = true;
        self.sidebar_view = SidebarView::Debug;
        self.debug.update(cx, |d, cx| d.start(config, root, file, cx));
        cx.notify();
    }

    /// F5: continue when paused, otherwise start (asking which configuration if several).
    fn on_start_debugging(&mut self, _: &StartDebugging, window: &mut Window, cx: &mut Context<Self>) {
        match self.debug.read(cx).state {
            crate::debug::State::Stopped => self.debug.update(cx, |d, cx| d.continue_(cx)),
            crate::debug::State::Idle => {
                self.refresh_debug_configs(cx);
                let configs = self.debug_panel.read(cx).configs.clone();
                match configs.len() {
                    0 => self.toggle_sidebar_view_to(SidebarView::Debug, window, cx),
                    1 => self.start_debug_config(0, window, cx),
                    _ => {
                        let items = configs.iter().map(|c| (c.name.clone(), c.kind.clone())).collect();
                        let palette = cx.new(|cx| Palette::debug_configs(items, cx));
                        self.attach_palette(palette, window, cx);
                    }
                }
            }
            _ => {}
        }
    }

    fn toggle_sidebar_view_to(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        if !(self.sidebar_visible && self.sidebar_view == view) {
            self.toggle_sidebar_view(view, window, cx);
        }
    }

    /// Adds a breakpoint if there isn't one and opens its condition / log
    /// message editor in Run and Debug.
    fn edit_breakpoint(&mut self, path: PathBuf, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| {
            if d.breakpoint(&path, line).is_none() {
                d.set_breakpoint(path.clone(), line, Default::default(), cx);
            }
        });
        self.toggle_sidebar_view_to(SidebarView::Debug, window, cx);
        self.debug_panel.update(cx, |p, cx| p.begin_breakpoint_edit(path, line, window, cx));
    }

    fn on_show_run_and_debug(&mut self, _: &ShowRunAndDebug, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar_view_to(SidebarView::Debug, window, cx);
    }

    fn on_stop_debugging(&mut self, _: &StopDebugging, _: &mut Window, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| d.stop(cx));
    }

    fn on_restart_debugging(&mut self, _: &RestartDebugging, _: &mut Window, cx: &mut Context<Self>) {
        let file = self.active_editor().and_then(|e| e.read(cx).path().map(Path::to_path_buf));
        self.debug.update(cx, |d, cx| d.restart(file, cx));
    }

    fn on_pause_debugging(&mut self, _: &PauseDebugging, _: &mut Window, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| d.pause(cx));
    }

    fn on_step_over(&mut self, _: &StepOver, _: &mut Window, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| d.step_over(cx));
    }

    fn on_step_into(&mut self, _: &StepInto, _: &mut Window, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| d.step_into(cx));
    }

    fn on_step_out(&mut self, _: &StepOut, _: &mut Window, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| d.step_out(cx));
    }

    /// Writes a starter `.ember/launch.toml` and opens it.
    fn create_launch_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.as_ref().map(|r| r.path.clone()) else { return };
        let path = root.join(".ember").join("launch.toml");
        if !path.exists() {
            let _ = std::fs::create_dir_all(root.join(".ember"));
            let _ = std::fs::write(&path, LAUNCH_TEMPLATE);
        }
        self.open_file(path, window, cx);
    }

    #[cfg(test)]
    pub(crate) fn debug_for_test(&self) -> Entity<crate::debug::DebugModel> {
        self.debug.clone()
    }

    #[cfg(test)]
    pub(crate) fn debug_panel_for_test(&self) -> Entity<crate::debug::DebugPanel> {
        self.debug_panel.clone()
    }

    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let width = cx.settings().workbench.sidebar_width;
        div().w(px(width)).flex_none().bg(c(ui.sidebar)).border_r_1().border_color(c(ui.border)).map(|d| {
            if self.sidebar_view == SidebarView::Search {
                d.child(self.search.clone())
            } else if self.sidebar_view == SidebarView::SourceControl {
                d.child(self.scm.clone())
            } else if self.sidebar_view == SidebarView::Debug {
                d.child(self.debug_panel.clone())
            } else if self.sidebar_view == SidebarView::Plugins {
                d.child(self.plugin_panels_view(cx))
            } else if self.root.is_some() {
                d.flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().child(self.explorer.clone()))
                    .child(self.outline.clone())
            } else {
                d.flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .text_sm()
                    .child(div().text_color(c(ui.text_muted)).child(t("sidebar.no_folder")))
                    .child(
                        primary_button("sidebar-open", t("welcome.open_folder"), &ui)
                            .on_click(cx.listener(|this, _, window, cx| this.on_open_folder(&OpenFolder, window, cx))),
                    )
            }
        })
    }

    /// The Plugins view: each plugin's panel, a title and its rows. Clicking a
    /// row with a command runs it in the plugin.
    fn plugin_panels_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let panels = self.plugins.read(cx).panels();
        let mut body = div().flex().flex_col().pb_4();
        if panels.is_empty() {
            body = body.child(div().p_4().text_sm().text_color(c(ui.text_muted)).child(t("plugin_panels.empty")));
        }
        for (p, panel) in panels.into_iter().enumerate() {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .text_xs()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(ui.text_muted))
                            .child(panel.title.to_uppercase()),
                    )
                    .child(div().text_color(c(ui.text_muted)).opacity(0.7).child(panel.plugin_name.clone())),
            );
            for (i, item) in panel.items.into_iter().enumerate() {
                let clickable = !item.command.is_empty();
                let (plugin_id, command) = (panel.plugin_id.clone(), item.command.clone());
                body = body.child(
                    div()
                        .id(("plugin-panel-row", p * 10_000 + i))
                        .debug_selector(move || format!("plugin-panel-row-{p}-{i}"))
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(22.))
                        .pl(px(12. + 12. * item.depth as f32))
                        .pr_3()
                        .text_sm()
                        .when(clickable, |d| d.cursor_pointer().hover(|s| s.bg(c(ui.hover))))
                        .child(div().flex_none().max_w_full().truncate().child(item.label))
                        .when(!item.description.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(c(ui.text_muted))
                                    .child(item.description),
                            )
                        })
                        .when(clickable, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.run_plugin_panel_command(plugin_id.clone(), command.clone(), cx)
                            }))
                        }),
                );
            }
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .px_3()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(ui.text_muted))
                    .child(t("plugin_panels.title")),
            )
            .child(div().id("plugin-panels-scroll").flex_1().min_h_0().overflow_y_scroll().child(body))
    }

    pub(crate) fn run_plugin_panel_command(&mut self, plugin_id: String, command: String, cx: &mut Context<Self>) {
        self.plugins.update(cx, |s, cx| s.run_command(plugin_id, command, cx));
    }

    #[cfg(test)]
    pub(crate) fn sidebar_shows_plugin_panels_for_test(&self) -> bool {
        self.sidebar_visible && self.sidebar_view == SidebarView::Plugins
    }

    #[cfg(test)]
    pub(crate) fn show_plugin_panels_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar_view(SidebarView::Plugins, window, cx);
    }

    fn tabs(&self, g: usize, cx: &Context<Self>) -> impl IntoElement {
        let group = &self.groups[g];
        let focused = g == self.group;
        let ui = cx.theme().ui.clone();
        div()
            .id(("tabs", g))
            .flex()
            .h(px(36.))
            .flex_none()
            .bg(c(ui.tab_inactive))
            .border_b_1()
            .border_color(c(ui.border))
            .overflow_x_scroll()
            .track_scroll(&group.tab_scroll)
            .children(group.editors.iter().enumerate().map(|(ix, editor)| {
                let e = editor.read(cx);
                let active = ix == group.active && (g != 0 || self.active_page.is_none());
                let dirty = e.state.is_dirty();
                let title = e.title();
                let name = if g == 0 { format!("tab-{ix}") } else { format!("tab-{g}-{ix}") };
                let hover_group: SharedString = name.clone().into();
                div()
                    .id(("tab", g * 100_000 + ix))
                    .debug_selector(move || name.clone())
                    .group(hover_group.clone())
                    .relative()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .h_full()
                    .flex_none()
                    // Long names are cut off with "…" so the close button stays inside the tab.
                    .max_w(px(MAX_TAB_WIDTH))
                    .cursor_pointer()
                    .border_r_1()
                    .border_color(c(ui.border))
                    .text_sm()
                    .when(active, |d| d.bg(c(ui.tab_active)))
                    .when(!active, |d| d.hover(|s| s.bg(c(ui.hover))))
                    .text_color(c(if active { ui.text } else { ui.text_muted }))
                    // Accent bar on the active tab (muted in groups without focus).
                    .when(active, |d| {
                        d.child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(c(if focused {
                            ui.accent
                        } else {
                            ui.border
                        })))
                    })
                    .child(div().flex_none().child(crate::ui_kit::file_icon(&title, 14.)))
                    .child(
                        div()
                            .id(("tab-title", g * 100_000 + ix))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(dirty, |d| d.italic())
                            .tooltip(crate::ui_kit::tooltip(title.clone(), None))
                            .child(title),
                    )
                    .child(
                        // Close button: always on the active tab, on hover elsewhere.
                        // Unsaved tabs show a dot that turns into the close button on hover.
                        div()
                            .id(("tab-close", g * 100_000 + ix))
                            .debug_selector({
                                let name =
                                    if g == 0 { format!("tab-close-{ix}") } else { format!("tab-close-{g}-{ix}") };
                                move || name.clone()
                            })
                            .flex_none()
                            .tooltip(crate::ui_kit::tooltip(t("tip.close"), Some("ctrl-w")))
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.))
                            .rounded_sm()
                            .hover(|s| s.bg(c(ui.active)))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(px(14.))
                                    .text_color(c(ui.text_muted))
                                    .when(dirty || !active, |s| {
                                        s.invisible().group_hover(hover_group.clone(), |s| s.visible())
                                    }),
                            )
                            .when(dirty, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .group_hover(hover_group.clone(), |s| s.invisible())
                                        .child(svg().path("icons/dot.svg").size(px(14.)).text_color(c(ui.accent))),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab_in(g, ix, window, cx)
                            })),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| this.close_tab_in(g, ix, window, cx)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.group = g;
                        this.activate(ix, window, cx)
                    }))
            }))
            .when(g == 0 && self.settings_page.is_some(), |d| {
                d.child(self.page_tab(Page::Settings, "settings", "icons/settings.svg", cx))
            })
            .when(g == 0 && self.extensions_page.is_some(), |d| {
                d.child(self.page_tab(Page::Extensions, "extensions", "icons/extensions.svg", cx))
            })
            .when(g == 0 && self.keybindings_page.is_some(), |d| {
                d.child(self.page_tab(Page::Keybindings, "keybindings", "icons/command.svg", cx))
            })
    }

    /// The tab of a page (Settings, Extensions, Keyboard Shortcuts).
    fn page_tab(&self, page: Page, name: &'static str, icon: &'static str, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let active = self.active_page == Some(page);
        let group: SharedString = format!("tab-{name}").into();
        div()
            .id(gpui::ElementId::Name(group.clone()))
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .pl_3()
            .pr_1()
            .h_full()
            .flex_none()
            .cursor_pointer()
            .border_r_1()
            .border_color(c(ui.border))
            .text_sm()
            .when(active, |d| d.bg(c(ui.tab_active)))
            .when(!active, |d| d.hover(|s| s.bg(c(ui.hover))))
            .text_color(c(if active { ui.text } else { ui.text_muted }))
            .when(active, |d| d.child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(c(ui.accent))))
            .child(svg().path(icon).size(px(14.)).text_color(c(ui.accent)))
            .child(Self::page_title(page))
            .child(
                div()
                    .id(gpui::ElementId::Name(format!("tab-{name}-close").into()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(20.))
                    .rounded_sm()
                    .hover(|s| s.bg(c(ui.active)))
                    .child(
                        svg()
                            .path("icons/close.svg")
                            .size(px(14.))
                            .text_color(c(ui.text_muted))
                            .when(!active, |s| s.invisible().group_hover(group.clone(), |s| s.visible())),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        match page {
                            Page::Settings => this.close_settings(window, cx),
                            Page::Extensions => this.close_extensions(window, cx),
                            Page::Keybindings => this.close_keybindings(window, cx),
                        }
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| match page {
                Page::Settings => this.on_open_settings(&OpenSettings, window, cx),
                Page::Extensions => this.on_show_extensions(&ShowExtensions, window, cx),
                Page::Keybindings => this.on_open_keyboard_shortcuts(&OpenKeyboardShortcuts, window, cx),
            }))
    }

    /// A column of editor groups stacked top to bottom; `first` is the index
    /// of its top group.
    fn editor_column(&self, first: usize, groups: Vec<AnyElement>, cx: &Context<Self>) -> AnyElement {
        let ui = cx.theme().ui.clone();
        let g = first;
        div()
            .id(("editor-column", g))
            .debug_selector(move || format!("editor-column-{g}"))
            .flex()
            .flex_col()
            .min_w_0()
            .h_full()
            .relative()
            .flex_basis(gpui::relative(0.))
            .flex_grow()
            .map(|mut d| {
                d.style().flex_grow = Some(self.column_share(g));
                d
            })
            .when(g > 0, |d| {
                d.border_l_1().border_color(c(ui.border)).child(
                    // Drag to resize the columns on both sides; double-click to even them out.
                    div()
                        .id(("group-divider", g))
                        .debug_selector(move || format!("group-divider-{g}"))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(-3.))
                        .w(px(6.))
                        .cursor(gpui::CursorStyle::ResizeLeftRight)
                        .hover(|s| s.bg(c(ui.accent.with_alpha(0x66))))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if ev.click_count >= 2 {
                                    for grp in &mut this.groups {
                                        grp.weight = 1.0;
                                    }
                                } else {
                                    this.resizing_group = Some(g);
                                }
                                cx.notify();
                            }),
                        ),
                )
            })
            .children(groups)
            .into_any_element()
    }

    /// One editor group: its tabs, then the page (Settings, Extensions) or
    /// the active editor with its breadcrumbs.
    fn editor_group(&self, g: usize, top: bool, page: Option<AnyElement>, cx: &Context<Self>) -> AnyElement {
        let ui = cx.theme().ui.clone();
        let group = &self.groups[g];
        let focused = g == self.group;
        let body: Option<AnyElement> = match page {
            Some(page) => Some(div().flex_1().min_h_0().child(page).into_any_element()),
            None => group.editors.get(group.active).map(|editor| {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .children(self.breadcrumbs(editor, cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(editor.clone())
                            .when_some(self.visible_find_bar().filter(|_| focused), |d, bar| {
                                d.child(div().absolute().top(px(6.)).right(px(18.)).child(bar))
                            }),
                    )
                    .into_any_element()
            }),
        };
        div()
            .id(("editor-group", g))
            .debug_selector(move || format!("editor-group-{g}"))
            .flex()
            .flex_col()
            .w_full()
            .min_h_0()
            .relative()
            .flex_basis(gpui::relative(0.))
            .flex_grow()
            .map(|mut d| {
                d.style().flex_grow = Some(self.row_share(g));
                d
            })
            .when(!top, |d| {
                d.border_t_1().border_color(c(ui.border)).child(
                    // Drag to resize the groups above and below; double-click to even out the column.
                    div()
                        .id(("group-row-divider", g))
                        .debug_selector(move || format!("group-row-divider-{g}"))
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(-3.))
                        .h(px(6.))
                        .cursor(gpui::CursorStyle::ResizeUpDown)
                        .hover(|s| s.bg(c(ui.accent.with_alpha(0x66))))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if ev.click_count >= 2 {
                                    let col = this.column_of(g);
                                    for grp in &mut this.groups[col] {
                                        grp.height = 1.0;
                                    }
                                } else {
                                    this.resizing_row = Some(g);
                                }
                                cx.notify();
                            }),
                        ),
                )
            })
            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| this.group_clicked(g, window, cx)))
            .child(self.tabs(g, cx))
            .children(body)
            .into_any_element()
    }

    /// "folder › sub › file" for an editor.
    fn breadcrumbs(&self, editor: &Entity<Editor>, cx: &Context<Self>) -> Option<AnyElement> {
        let ui = cx.theme().ui.clone();
        let path = editor.read(cx).path()?.to_path_buf();
        let rel: Vec<String> = match &self.root {
            Some(r) if path.starts_with(&r.path) => std::iter::once(r.name())
                .chain(
                    path.strip_prefix(&r.path).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()),
                )
                .collect(),
            _ => path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect(),
        };
        let last = rel.len().saturating_sub(1);
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                .h(px(24.))
                .px_3()
                .flex_none()
                .bg(c(ui.surface))
                .text_xs()
                .text_color(c(ui.text_muted))
                .overflow_hidden()
                .whitespace_nowrap()
                .children(rel.into_iter().enumerate().flat_map(|(i, part)| {
                    let mut items: Vec<AnyElement> = Vec::new();
                    if i > 0 {
                        items.push(
                            svg()
                                .path("icons/chevron-right.svg")
                                .size(px(10.))
                                .text_color(c(ui.text_disabled))
                                .into_any_element(),
                        );
                    }
                    if i == last {
                        items.push(crate::ui_kit::file_icon(&part, 12.).into_any_element());
                        items.push(div().text_color(c(ui.text)).child(part).into_any_element());
                    } else {
                        items.push(div().child(part).into_any_element());
                    }
                    items
                }))
                .into_any_element(),
        )
    }

    fn welcome(&self, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let row = |label: &'static str, keys: &'static str| {
            div()
                .flex()
                .justify_between()
                .w(px(320.))
                .py_1()
                .child(div().text_color(c(ui.text_muted)).child(label))
                .child(div().text_color(c(ui.text)).child(display_keys(keys)))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_6()
            .bg(c(ui.surface))
            .child(img(logo()).w(px(64.)).h(px(100.)))
            .child(div().text_2xl().font_weight(gpui::FontWeight::SEMIBOLD).child("Ember Code"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_sm()
                    .child(row(t("welcome.open_folder"), "ctrl-k ctrl-o"))
                    .child(row(t("welcome.open_file"), "ctrl-o"))
                    .child(row(t("welcome.go_to_file"), "ctrl-p"))
                    .child(row(t("welcome.command_palette"), "ctrl-shift-p"))
                    .child(row(t("welcome.color_theme"), "ctrl-k ctrl-t")),
            )
            .when(!self.recent.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .w(px(320.))
                        .text_sm()
                        .child(
                            div()
                                .pb_1()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(c(ui.text_muted))
                                .child(t("welcome.recent")),
                        )
                        .children(self.recent.iter().take(6).enumerate().map(|(i, path)| {
                            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let parent = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                            let path = path.clone();
                            div()
                                .id(("recent", i))
                                .flex()
                                .items_center()
                                .gap_2()
                                .py_1()
                                .px_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(ui.hover)))
                                .child(
                                    svg().path("icons/folder.svg").size(px(14.)).flex_none().text_color(c(ui.accent)),
                                )
                                .child(div().flex_none().text_color(c(ui.accent)).child(name))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .text_color(c(ui.text_muted))
                                        .child(parent),
                                )
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.open_folder(path.clone(), window, cx)),
                                )
                        })),
                )
            })
    }

    fn status_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let item = |text: String| div().px_2().child(text);
        let mut right: Vec<AnyElement> = Vec::new();
        for status in self.plugins.read(cx).statuses() {
            right.push(item(status).into_any_element());
        }
        if let Some(editor) = self.active_editor() {
            let e = editor.read(cx);
            let sels = e.state.selections();
            let (line, col) = e.state.buffer.line_col(sels.primary().head);
            let mut pos = tf("status.position", &[("line", &(line + 1)), ("col", &(col + 1))]);
            if sels.len() > 1 {
                pos.push_str(&tf("status.selections", &[("count", &sels.len())]));
            } else if !sels.primary().is_empty() {
                pos.push_str(&tf("status.selected", &[("count", &sels.primary().range().len())]));
            }
            let indent = if e.state.insert_spaces {
                tf("status.spaces", &[("n", &e.state.tab_size)])
            } else {
                tf("status.tab_size", &[("n", &e.state.tab_size)])
            };
            right.push(item(pos).into_any_element());
            right.push(item(indent).into_any_element());
            right.push(item("UTF-8".into()).into_any_element());
            right.push(item(e.state.buffer.line_ending().label().into()).into_any_element());
            right.push(item(e.language().name.into()).into_any_element());
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(24.))
            .flex_none()
            .px_1()
            .bg(c(ui.status_bar))
            .border_t_1()
            .border_color(c(ui.border))
            .text_xs()
            .text_color(c(ui.text_muted))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(item(self.root.as_ref().map(|r| r.name()).unwrap_or_else(|| t("status.no_folder").into())))
                    .children(self.git.read(cx).branch_label().map(|label| {
                        div()
                            .id("status-branch")
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .h_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(ui.hover)))
                            .child(svg().path("icons/git-branch.svg").size(px(12.)).text_color(c(ui.text_muted)))
                            .child(label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_git_switch_branch(&GitSwitchBranch, window, cx)
                            }))
                    }))
                    .children(self.lsp_item(cx))
                    .children(self.update_item(cx)),
            )
            .child(div().flex().items_center().children(right))
    }

    /// Status-bar entry for diagnostics counts and language-server progress.
    fn lsp_item(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let ui = cx.theme().ui.clone();
        let lsp = self.lsp.read(cx);
        let (errors, warnings) = lsp.diagnostic_counts();
        let status = lsp.status();
        if self.root.is_none() && errors == 0 && warnings == 0 && status.is_none() {
            return None;
        }
        let muted = |n: usize, color| if n > 0 { c(color) } else { c(ui.text_muted) };
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("status-problems")
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .cursor_pointer()
                        .hover(|d| d.bg(c(ui.hover)))
                        .tooltip(crate::ui_kit::tooltip(t("cmd.toggle_problems"), Some("ctrl-shift-m")))
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleProblems), cx))
                        .child(div().text_color(muted(errors, ui.error)).child(format!("⊗ {errors}")))
                        .child(div().text_color(muted(warnings, ui.warning)).child(format!("⚠ {warnings}"))),
                )
                .when_some(status, |d, s| d.child(div().px_2().child(s)))
                .into_any_element(),
        )
    }

    /// Status-bar entry for an available / downloading / ready update.
    fn update_item(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let ui = cx.theme().ui.clone();
        let (label, clickable) = match &self.updates.read(cx).status {
            UpdateStatus::Available(o) => (tf("status.update_available", &[("version", &o.version)]), true),
            UpdateStatus::Downloading { received, total, .. } => {
                (tf("status.downloading", &[("percent", &(received * 100 / (*total).max(1)))]), false)
            }
            UpdateStatus::Ready { offer, .. } => (tf("status.restart_update", &[("version", &offer.version)]), true),
            _ => return None,
        };
        Some(
            div()
                .id("update-status")
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .h_full()
                .text_color(c(ui.accent))
                .when(clickable, |d| d.cursor_pointer().hover(|s| s.bg(c(ui.hover))))
                .child(svg().path("icons/refresh.svg").size(px(12.)).text_color(c(ui.accent)))
                .child(label)
                .on_click(cx.listener(|this, _, window, cx| {
                    let status = this.updates.read(cx).status.clone();
                    match status {
                        UpdateStatus::Available(_) => this.updates.update(cx, |u, cx| u.download(cx)),
                        UpdateStatus::Ready { .. } => this.on_restart_to_update(&RestartToUpdate, window, cx),
                        _ => {}
                    }
                }))
                .into_any_element(),
        )
    }

    fn notices(&self, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        div().absolute().bottom(px(34.)).right(px(12.)).flex().flex_col().gap_2().children(self.notices.iter().map(
            |n| {
                let id = n.id;
                let toast = div()
                    .id(("notice", id))
                    .flex()
                    .items_start()
                    .gap_3()
                    .w(px(380.))
                    .p_3()
                    .rounded_md()
                    .bg(c(ui.surface_raised))
                    .border_1()
                    .border_color(c(if n.is_error { ui.error } else { ui.border }))
                    .shadow_md()
                    .text_sm()
                    .child(div().flex_1().child(n.message.clone()))
                    .child(
                        div()
                            .id(("notice-close", id))
                            .cursor_pointer()
                            .child(svg().path("icons/close.svg").size(px(14.)).text_color(c(ui.text_muted)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.notices.retain(|n| n.id != id);
                                cx.notify();
                            })),
                    );
                crate::ui_kit::appear(toast, ("notice-in", id))
            },
        ))
    }
}

/// How to start `program` (looked up on PATH unless it's a path). npm and
/// others install `.cmd` scripts on Windows, which run through `cmd.exe`.
/// A relative path with folders (`.venv/bin/python`) is taken from the open folder.
pub(crate) fn program_profile(
    title: &str,
    program: &str,
    args: &[String],
    root: Option<&Path>,
) -> Option<ember_terminal::Profile> {
    let p = Path::new(program);
    let exe = if p.is_absolute() {
        Some(PathBuf::from(program))
    } else if p.components().count() > 1 {
        let full = root?.join(p);
        full.is_file().then_some(full)
    } else {
        ember_lsp::find_executable(program)
    }?;
    let path = exe.to_string_lossy().into_owned();
    let is_script = exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    Some(if is_script {
        let mut all = vec!["/d", "/c", path.as_str()];
        all.extend(args);
        ember_terminal::Profile::new(title, "cmd.exe", &all)
    } else {
        ember_terminal::Profile::new(title, &path, &args)
    })
}

/// Where the recent-folders list is kept (never in tests).
fn recent_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    ember_settings::data_dir().map(|d| d.join("recent.json"))
}

fn load_recent() -> Vec<PathBuf> {
    recent_path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Vec<PathBuf>>(&b).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.is_dir())
        .collect()
}

fn primary_button(id: &'static str, label: &'static str, ui: &ember_theme::UiColors) -> gpui::Stateful<gpui::Div> {
    let (bg, fg) = (ui.accent, ui.accent_text);
    div()
        .id(id)
        .flex()
        .justify_center()
        .py_1p5()
        .rounded_md()
        .bg(c(bg))
        .text_color(c(fg))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .child(label)
}

/// `canonicalize` on Windows returns `\\?\C:\…`; strip it for display and matching.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p,
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = cx.theme().ui.clone();
        let ui_font = cx.settings().workbench.ui_font_size;
        // The Outline follows the active editor, however it became active.
        let active = self.active_editor().cloned();
        if self.outline.read(cx).editor_id() != active.as_ref().map(|e| e.entity_id()) {
            self.outline.update(cx, |o, cx| o.set_editor(active.as_ref(), cx));
        }
        let page: Option<AnyElement> = match self.active_page {
            Some(Page::Settings) => self.settings_page.as_ref().map(|(p, _)| p.clone().into_any_element()),
            Some(Page::Extensions) => self.extensions_page.clone().map(|p| p.into_any_element()),
            Some(Page::Keybindings) => self.keybindings_page.as_ref().map(|(p, _)| p.clone().into_any_element()),
            None => None,
        };
        let has_tabs = self.groups.iter().any(|g| !g.editors.is_empty())
            || self.settings_page.is_some()
            || self.extensions_page.is_some()
            || self.keybindings_page.is_some();
        let main: AnyElement = if has_tabs {
            let mut page = page;
            let mut columns: Vec<AnyElement> = Vec::new();
            for r in self.columns() {
                let groups: Vec<AnyElement> = r
                    .clone()
                    .map(|g| self.editor_group(g, g == r.start, if g == 0 { page.take() } else { None }, cx))
                    .collect();
                columns.push(self.editor_column(r.start, groups, cx));
            }
            let bounds = self.groups_bounds.clone();
            div()
                .relative()
                .flex()
                .size_full()
                .children(columns)
                // Remembers where the groups are, for dragging the dividers.
                .child(gpui::canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full())
                .into_any_element()
        } else {
            self.welcome(cx).into_any_element()
        };
        div()
            .id("workspace")
            // Files dropped from the OS open in tabs; a folder opens as the workspace.
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                for p in paths.paths() {
                    if p.is_dir() {
                        this.open_folder(p.clone(), window, cx);
                    } else {
                        this.open_file(p.clone(), window, cx);
                    }
                }
            }))
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_open_file))
            .on_action(cx.listener(Self::on_new_file))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_split_editor_right))
            .on_action(cx.listener(Self::on_split_editor_down))
            .on_action(cx.listener(Self::on_focus_next_group))
            .on_action(cx.listener(Self::on_focus_previous_group))
            .on_action(cx.listener(Self::on_move_editor_to_next_group))
            .on_action(cx.listener(Self::on_move_editor_to_previous_group))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_minimap))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_run_task))
            .on_action(cx.listener(Self::on_install_plugin_package))
            .on_action(cx.listener(Self::on_install_plugin_url))
            .on_action(cx.listener(Self::on_rerun_task))
            .on_action(cx.listener(Self::on_open_settings_file))
            .on_action(cx.listener(Self::on_import_vscode_settings))
            .on_action(cx.listener(Self::on_import_vscode_keybindings))
            .on_action(cx.listener(Self::on_toggle_word_wrap))
            .on_action(cx.listener(Self::on_show_explorer))
            .on_action(cx.listener(Self::on_show_extensions))
            .on_action(cx.listener(Self::on_open_keyboard_shortcuts))
            .on_action(cx.listener(Self::on_go_to_symbol))
            .on_action(cx.listener(Self::on_go_to_workspace_symbol))
            .on_action(cx.listener(Self::on_show_claude))
            .on_action(cx.listener(Self::on_open_keybindings_file))
            .on_action(cx.listener(Self::on_show_run_and_debug))
            .on_action(cx.listener(Self::on_start_debugging))
            .on_action(cx.listener(Self::on_stop_debugging))
            .on_action(cx.listener(Self::on_restart_debugging))
            .on_action(cx.listener(Self::on_pause_debugging))
            .on_action(cx.listener(Self::on_step_over))
            .on_action(cx.listener(Self::on_step_into))
            .on_action(cx.listener(Self::on_step_out))
            .on_action(cx.listener(Self::on_command_palette))
            .on_action(cx.listener(Self::on_quick_open))
            .on_action(cx.listener(Self::on_select_theme))
            .on_action(cx.listener(Self::on_select_language))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_find_replace))
            .on_action(cx.listener(Self::on_find_in_files))
            .on_action(cx.listener(Self::on_replace_in_files))
            .on_action(cx.listener(Self::on_toggle_terminal))
            .on_action(cx.listener(Self::on_toggle_problems))
            .on_action(cx.listener(Self::on_show_source_control))
            .on_action(cx.listener(Self::on_install_plugin))
            .on_action(cx.listener(Self::on_show_plugins))
            .on_action(cx.listener(Self::on_open_plugins_folder))
            .on_action(cx.listener(Self::on_git_switch_branch))
            .on_action(cx.listener(Self::on_git_pull))
            .on_action(cx.listener(Self::on_git_push))
            .on_action(cx.listener(Self::on_git_fetch))
            .on_action(cx.listener(Self::on_git_open_changes))
            .on_action(cx.listener(Self::on_git_file_history))
            .on_action(cx.listener(Self::on_git_open_changes_side))
            .on_action(cx.listener(Self::on_git_stash))
            .on_action(cx.listener(Self::on_git_stash_pop))
            .on_action(cx.listener(Self::on_git_refresh))
            .on_action(cx.listener(Self::on_new_terminal))
            .on_action(cx.listener(Self::on_kill_terminal))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_prev))
            .on_action(cx.listener(Self::on_check_for_updates))
            .on_action(cx.listener(Self::on_restart_to_update))
            .on_action(cx.listener(Self::on_show_release_notes))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                if let Some(g) = this.resizing_group {
                    if !ev.dragging() {
                        this.resizing_group = None;
                        return;
                    }
                    let b = this.groups_bounds.get();
                    this.drag_group_divider(g, f32::from(ev.position.x - b.left()), f32::from(b.size.width));
                    cx.notify();
                }
                if let Some(g) = this.resizing_row {
                    if !ev.dragging() {
                        this.resizing_row = None;
                        return;
                    }
                    let b = this.groups_bounds.get();
                    this.drag_row_divider(g, f32::from(ev.position.y - b.top()), f32::from(b.size.height));
                    cx.notify();
                }
                if this.resizing_chat {
                    if !ev.dragging() {
                        this.resizing_chat = false;
                        return;
                    }
                    // Between 280 px and half the window, measured from the right edge.
                    let window_w = f32::from(window.viewport_size().width);
                    this.chat_width = (window_w - f32::from(ev.position.x)).clamp(280., (window_w / 2.).max(280.));
                    cx.notify();
                }
                if this.resizing_terminal {
                    if !ev.dragging() {
                        this.resizing_terminal = false;
                        return;
                    }
                    // Status bar is 24 px tall; keep at least 80 px for each side.
                    let window_h = f32::from(window.viewport_size().height);
                    let from_bottom = window_h - f32::from(ev.position.y) - 24.;
                    this.terminal_height = from_bottom.clamp(80., (window_h - 200.).max(80.));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.resizing_terminal = false;
                    this.resizing_group = None;
                    this.resizing_row = None;
                    this.resizing_chat = false;
                }),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(c(ui.background))
            .text_color(c(ui.text))
            .text_size(px(ui_font))
            .child(self.titlebar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.activity_bar(cx))
                    .when(self.sidebar_visible, |d| d.child(self.sidebar(cx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().flex_1().min_h_0().child(main))
                            .when_some(
                                self.terminal
                                    .as_ref()
                                    .filter(|_| self.terminal_visible)
                                    .map(|(p, _)| p.clone().into_any_element())
                                    .or_else(|| {
                                        self.problems_visible.then(|| self.problems.clone().into_any_element())
                                    }),
                                |d, panel| {
                                    d.child(
                                        // Drag handle to resize the panel.
                                        div()
                                            .id("terminal-resize")
                                            .h(px(4.))
                                            .flex_none()
                                            .cursor(gpui::CursorStyle::ResizeUpDown)
                                            .border_t_1()
                                            .border_color(c(ui.border))
                                            .hover(|s| s.bg(c(ui.accent)))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.resizing_terminal = true;
                                                    cx.stop_propagation();
                                                }),
                                            ),
                                    )
                                    .child(div().h(px(self.terminal_height)).flex_none().child(panel))
                                },
                            ),
                    )
                    // AI chats live on the right, beside the editors.
                    .when(self.chat_visible, |d| {
                        d.child(
                            div()
                                .id("chat-resize")
                                .w(px(4.))
                                .flex_none()
                                .cursor(gpui::CursorStyle::ResizeLeftRight)
                                .border_l_1()
                                .border_color(c(ui.border))
                                .hover(|s| s.bg(c(ui.accent)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.resizing_chat = true;
                                        cx.stop_propagation();
                                    }),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(|| "chat-panel".into())
                                .w(px(self.chat_width))
                                .flex_none()
                                .bg(c(ui.sidebar))
                                .child(self.claude.clone()),
                        )
                    }),
            )
            .child(self.status_bar(cx))
            .when_some(self.palette.as_ref().map(|(p, _)| p.clone()), |d, palette| {
                d.child(
                    div()
                        .id("palette-backdrop")
                        .absolute()
                        .inset_0()
                        .flex()
                        .justify_center()
                        .pt(px(46.))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if let Some(name) = this.theme_before_preview.take() {
                                    cx.set_global(ThemeState(ember_theme::builtin_theme(&name)));
                                }
                                this.close_palette(window, cx)
                            }),
                        )
                        .child(crate::ui_kit::appear(
                            div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(palette),
                            ("palette-in", self.palette_seq),
                        )),
                )
            })
            .child(self.notices(cx))
    }
}

/// The Ember flame, loaded from embedded assets (a plain string would be read
/// from the filesystem). Rendered by `img` so its gradient keeps its colors.
fn logo() -> gpui::ImageSource {
    gpui::ImageSource::Resource(gpui::Resource::Embedded("ember-mark.svg".into()))
}
