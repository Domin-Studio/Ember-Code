//! Installed plugins: discovery, the permission prompt, palette commands,
//! status-bar text. Plugin code runs on background threads.

use ember_i18n::{t, tf};
use ember_plugin_host::{Effect, Host, Installed, Plugin};
use gpui::{AppContext, Context, EventEmitter};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub enum PluginEvent {
    Notice(String, bool),
    /// A plugin wants to run; the user must approve its permissions first.
    NeedsApproval {
        id: String,
        name: String,
        permissions: Vec<String>,
    },
}

/// What the user allowed, per plugin (`plugins/approvals.toml`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Approval {
    version: String,
    permissions: Vec<String>,
    allowed: bool,
}

pub struct PluginCommand {
    pub plugin_id: String,
    pub id: String,
    pub label: String,
}

pub struct PluginStore {
    dir: Option<PathBuf>,
    host: Option<Arc<Host>>,
    plugins: Arc<Mutex<Vec<Plugin>>>,
    /// Discovered but not yet approved.
    waiting: Vec<Installed>,
    approvals: BTreeMap<String, Approval>,
    workspace: Option<PathBuf>,
    active_file: Option<String>,
}

impl EventEmitter<PluginEvent> for PluginStore {}

impl PluginStore {
    /// `dir`: where plugins are installed (None disables plugins, e.g. in tests).
    pub fn new(dir: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let approvals = dir
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.join("approvals.toml")).ok())
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        let mut store = Self {
            dir,
            host: None,
            plugins: Arc::default(),
            waiting: Vec::new(),
            approvals,
            workspace: None,
            active_file: None,
        };
        store.load_all(cx);
        store
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Finds installed plugins; approved ones load, new ones ask first.
    fn load_all(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else { return };
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { ember_plugin_host::discover(&dir) }).await;
            this.update(cx, |this, cx| {
                for item in found {
                    match item {
                        Ok(installed) => this.consider(installed, cx),
                        Err(e) => cx.emit(PluginEvent::Notice(tf("plugins.unreadable", &[("error", &e)]), true)),
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn consider(&mut self, installed: Installed, cx: &mut Context<Self>) {
        let m = &installed.manifest;
        match self.approvals.get(&m.id) {
            Some(a) if a.version == m.version && a.permissions == m.permissions => {
                if a.allowed {
                    self.start(installed, cx);
                }
            }
            // New plugin, new version or changed permissions: ask.
            _ => {
                cx.emit(PluginEvent::NeedsApproval {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    permissions: m.permission_descriptions(),
                });
                self.waiting.push(installed);
            }
        }
    }

    /// The user's answer to `NeedsApproval`.
    pub fn approve(&mut self, id: &str, allowed: bool, cx: &mut Context<Self>) {
        let Some(ix) = self.waiting.iter().position(|i| i.manifest.id == id) else { return };
        let installed = self.waiting.remove(ix);
        let m = &installed.manifest;
        self.approvals
            .insert(m.id.clone(), Approval { version: m.version.clone(), permissions: m.permissions.clone(), allowed });
        self.save_approvals();
        if allowed {
            self.start(installed, cx);
        }
    }

    fn save_approvals(&self) {
        if let Some(dir) = &self.dir
            && let Ok(text) = toml::to_string(&self.approvals)
        {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join("approvals.toml"), text);
        }
    }

    fn host(&mut self) -> Option<Arc<Host>> {
        if self.host.is_none() {
            self.host = Host::new().ok().map(Arc::new);
        }
        self.host.clone()
    }

    /// Compiles, instantiates and activates a plugin on a background thread.
    fn start(&mut self, installed: Installed, cx: &mut Context<Self>) {
        let Some(host) = self.host() else { return };
        let plugins = self.plugins.clone();
        let workspace = self.workspace.clone();
        let active = self.active_file.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let m = installed.manifest;
                    let entry = m.entry.clone().ok_or_else(|| format!("{} has no code to run", m.name))?;
                    let wasm = std::fs::read(installed.dir.join(&entry)).map_err(|e| format!("{}: {e}", m.name))?;
                    let granted: HashSet<String> = m.permissions.iter().cloned().collect();
                    let mut p = host.load(m, &wasm, granted, workspace).map_err(|e| e.to_string())?;
                    let mut effects = p.activate().map_err(|e| e.to_string())?;
                    effects.extend(p.set_active_file(active).map_err(|e| e.to_string())?);
                    plugins.lock().unwrap_or_else(|e| e.into_inner()).push(p);
                    Ok::<_, String>(effects)
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(effects) => this.apply(effects, cx),
                Err(e) => cx.emit(PluginEvent::Notice(e, true)),
            })
            .ok();
        })
        .detach();
    }

    fn apply(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for e in effects {
            match e {
                Effect::Notice { message, is_error } => cx.emit(PluginEvent::Notice(message, is_error)),
                Effect::Log(line) => log_line(&line),
                Effect::Status(_) => {}
            }
        }
        cx.notify();
    }

    /// Runs `f` on every plugin in the background, then applies the effects.
    fn each(
        &mut self,
        f: impl Fn(&mut Plugin) -> anyhow::Result<Vec<Effect>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let plugins = self.plugins.clone();
        cx.spawn(async move |this, cx| {
            let effects = cx
                .background_spawn(async move {
                    let mut out = Vec::new();
                    for p in plugins.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
                        match f(p) {
                            Ok(e) => out.extend(e),
                            Err(e) => out.push(Effect::Notice { message: e.to_string(), is_error: true }),
                        }
                    }
                    out
                })
                .await;
            this.update(cx, |this, cx| this.apply(effects, cx)).ok();
        })
        .detach();
    }

    pub fn set_workspace(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.workspace = root.clone();
        self.each(
            move |p| {
                p.set_workspace(root.clone());
                Ok(Vec::new())
            },
            cx,
        );
    }

    /// `path` relative to the open folder.
    pub fn set_active_file(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if self.active_file == path {
            return;
        }
        self.active_file = path.clone();
        self.each(move |p| p.set_active_file(path.clone()), cx);
    }

    pub fn commands(&self) -> Vec<PluginCommand> {
        let plugins = self.plugins.lock().unwrap_or_else(|e| e.into_inner());
        plugins
            .iter()
            .flat_map(|p| {
                p.commands.iter().map(|(id, title)| PluginCommand {
                    plugin_id: p.manifest.id.clone(),
                    id: id.clone(),
                    label: format!("{}: {title}", p.manifest.name),
                })
            })
            .collect()
    }

    pub fn run_command(&mut self, plugin_id: String, command: String, cx: &mut Context<Self>) {
        self.each(move |p| if p.manifest.id == plugin_id { p.run_command(&command) } else { Ok(Vec::new()) }, cx);
    }

    /// Non-empty status texts, in plugin order.
    pub fn statuses(&self) -> Vec<String> {
        let plugins = self.plugins.lock().unwrap_or_else(|e| e.into_inner());
        plugins.iter().map(|p| p.status.clone()).filter(|s| !s.is_empty()).collect()
    }

    pub fn installed_summary(&self) -> String {
        let plugins = self.plugins.lock().unwrap_or_else(|e| e.into_inner());
        if plugins.is_empty() {
            return t("plugins.none_running").into();
        }
        plugins.iter().map(|p| format!("{} {}", p.manifest.name, p.manifest.version)).collect::<Vec<_>>().join(", ")
    }

    /// Installs from a folder containing `plugin.toml` and its `.wasm`.
    pub fn install_folder(&mut self, src: PathBuf, cx: &mut Context<Self>) {
        let (Some(dir), Some(host)) = (self.dir.clone(), self.host()) else { return };
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_spawn(async move { ember_plugin_host::install_from_folder(&host, &src, &dir) }).await;
            this.update(cx, |this, cx| match result {
                Ok(installed) => {
                    let name = installed.manifest.name.clone();
                    cx.emit(PluginEvent::Notice(tf("plugins.installed", &[("name", &name)]), false));
                    // Reinstalling replaces a running copy only after a restart.
                    this.approvals.remove(&installed.manifest.id);
                    this.consider(installed, cx);
                }
                Err(e) => {
                    cx.emit(PluginEvent::Notice(tf("plugins.install_failed", &[("error", &format!("{e:#}"))]), true))
                }
            })
            .ok();
        })
        .detach();
    }
}

fn log_line(line: &str) {
    #[cfg(debug_assertions)]
    eprintln!("[plugin] {line}");
    #[cfg(not(debug_assertions))]
    let _ = line;
}
