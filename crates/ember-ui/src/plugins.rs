//! Installed plugins: discovery, the permission prompt, palette commands,
//! status-bar text. Plugin code runs on background threads.

use ember_i18n::{t, tf};
use ember_plugin_host::{Effect, Host, Installed, Manifest, Plugin};
use gpui::{AppContext, Context, EventEmitter};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub enum PluginEvent {
    Notice(String, bool),
    /// The language servers or formatters enabled plugins bring changed.
    ContributionsChanged,
    /// A plugin (with `terminal.run`) wants a program in a terminal tab.
    OpenTerminal {
        title: String,
        program: String,
        args: Vec<String>,
    },
    /// A plugin lists places in the open folder (Todo Tree and the like).
    ShowLocations {
        title: String,
        items: Vec<ember_plugin_host::Found>,
    },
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

/// A panel a plugin shows in the Plugins view.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginPanel {
    pub plugin_id: String,
    pub plugin_name: String,
    pub title: String,
    pub items: Vec<ember_plugin_host::PanelItem>,
}

#[derive(Clone)]
pub struct PluginCommand {
    pub plugin_id: String,
    pub id: String,
    pub label: String,
}

/// What the UI reads about running plugins, copied while no plugin call
/// holds the list (a call can take a while, e.g. in `fetch`), so drawing
/// never waits for a plugin.
#[derive(Clone, Default)]
struct Snapshot {
    statuses: Vec<String>,
    commands: Vec<PluginCommand>,
    languages: HashSet<String>,
    summary: Vec<String>,
    panels: Vec<PluginPanel>,
}

impl Snapshot {
    fn of(plugins: &[Plugin]) -> Self {
        Self {
            statuses: plugins.iter().map(|p| p.status.clone()).filter(|s| !s.is_empty()).collect(),
            commands: plugins
                .iter()
                .flat_map(|p| {
                    p.commands.iter().map(|(id, title)| PluginCommand {
                        plugin_id: p.manifest.id.clone(),
                        id: id.clone(),
                        label: format!("{}: {title}", p.manifest.name),
                    })
                })
                .collect(),
            languages: plugins.iter().flat_map(|p| p.languages.iter().cloned()).collect(),
            summary: plugins.iter().map(|p| format!("{} {}", p.manifest.name, p.manifest.version)).collect(),
            panels: plugins
                .iter()
                .filter_map(|p| {
                    let (title, items) = p.panel()?;
                    Some(PluginPanel {
                        plugin_id: p.manifest.id.clone(),
                        plugin_name: p.manifest.name.clone(),
                        title: title.clone(),
                        items: items.clone(),
                    })
                })
                .collect(),
        }
    }
}

pub struct PluginStore {
    dir: Option<PathBuf>,
    host: Option<Arc<Host>>,
    plugins: Arc<Mutex<Vec<Plugin>>>,
    /// Read by the UI instead of locking `plugins` (see [`Snapshot`]).
    snapshot: std::cell::RefCell<Snapshot>,
    /// Each running plugin's open folder, changed without waiting for its calls.
    workspaces: Arc<Mutex<Vec<ember_plugin_host::WorkspaceHandle>>>,
    /// Discovered but not yet approved.
    waiting: Vec<Installed>,
    approvals: BTreeMap<String, Approval>,
    workspace: Option<PathBuf>,
    active_file: Option<String>,
    /// Every plugin found on disk (running or not), by id.
    installed: BTreeMap<String, (PathBuf, Manifest)>,
    /// Discord presences plugins set (by plugin id), and when this session began.
    presences: BTreeMap<String, (String, ember_discord::Presence)>,
    session_start: u64,
    /// The settings each plugin was last started with, to restart it when they change.
    started_with: BTreeMap<String, BTreeMap<String, String>>,
    /// Approved plugins without code (they only contribute servers, formatters, …).
    active_data: HashSet<String>,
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
            snapshot: Default::default(),
            workspaces: Arc::default(),
            waiting: Vec::new(),
            approvals,
            workspace: None,
            active_file: None,
            installed: BTreeMap::new(),
            presences: BTreeMap::new(),
            session_start: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            started_with: BTreeMap::new(),
            active_data: HashSet::new(),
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
        self.installed.insert(installed.manifest.id.clone(), (installed.dir.clone(), installed.manifest.clone()));
        cx.notify();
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
            let host = Host::new().ok();
            // Plugins' secrets go to the system's credential store (on Linux,
            // a file only the user can read). Tests keep the host's in-memory store.
            #[cfg(not(test))]
            let host = host.map(|mut host| {
                if let Some(dir) = ember_settings::config_dir() {
                    let file = dir.join("plugin-secrets.toml");
                    host.set_secrets(Arc::new(ember_plugin_host::secrets::SystemSecrets::new(file)));
                }
                host
            });
            self.host = host.map(Arc::new);
        }
        self.host.clone()
    }

    /// Compiles, instantiates and activates a plugin on a background thread.
    fn start(&mut self, installed: Installed, cx: &mut Context<Self>) {
        if installed.manifest.entry.is_none() {
            // Nothing to run: what it contributes is enabled now.
            self.active_data.insert(installed.manifest.id.clone());
            cx.emit(PluginEvent::ContributionsChanged);
            cx.notify();
            return;
        }
        let has_contributions = !installed.manifest.language_servers.is_empty()
            || !installed.manifest.formatters.is_empty()
            || installed.manifest.icon_theme.is_some()
            || !installed.manifest.snippets.is_empty();
        let Some(host) = self.host() else { return };
        let config = config_for(&installed.manifest, cx);
        self.started_with.insert(installed.manifest.id.clone(), config.clone());
        let plugins = self.plugins.clone();
        let workspaces = self.workspaces.clone();
        let workspace = self.workspace.clone();
        let active = self.active_file.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let m = installed.manifest;
                    let entry = m.entry.clone().ok_or_else(|| format!("{} has no code to run", m.name))?;
                    let wasm = std::fs::read(installed.dir.join(&entry)).map_err(|e| format!("{}: {e}", m.name))?;
                    let granted: HashSet<String> = m.permissions.iter().cloned().collect();
                    let mut p = host.load(m, &wasm, granted, workspace, config).map_err(|e| e.to_string())?;
                    workspaces.lock().unwrap_or_else(|e| e.into_inner()).push(p.workspace_handle());
                    let mut effects = p.activate().map_err(|e| e.to_string())?;
                    effects.extend(p.set_active_file(active).map_err(|e| e.to_string())?);
                    let mut plugins = plugins.lock().unwrap_or_else(|e| e.into_inner());
                    plugins.retain(|old| old.manifest.id != p.manifest.id); // a restart replaces it
                    plugins.push(p);
                    Ok::<_, String>(effects)
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok(effects) => {
                    this.apply(effects, cx);
                    if has_contributions {
                        cx.emit(PluginEvent::ContributionsChanged);
                    }
                }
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
                Effect::ShowLocations { title, items } => cx.emit(PluginEvent::ShowLocations { title, items }),
                Effect::OpenTerminal { title, program, args } => {
                    cx.emit(PluginEvent::OpenTerminal { title, program, args })
                }
                Effect::Discord { plugin, client_id, activity } => self.set_presence(plugin, client_id, activity),
                // Read through `panels`; the notify below redraws it.
                Effect::Panel => {}
            }
        }
        cx.notify();
    }

    /// Shows (or clears) a plugin's Discord presence through the local Discord app.
    fn set_presence(&mut self, plugin: String, client_id: String, activity: Option<(String, String)>) {
        let Some((details, state)) = activity else {
            self.presences.remove(&plugin); // dropping it clears the presence
            return;
        };
        if self.presences.get(&plugin).is_none_or(|(id, _)| *id != client_id) {
            // Tests never talk to a Discord app that may be running on the machine.
            let p = if cfg!(test) {
                ember_discord::Presence::detached()
            } else {
                ember_discord::Presence::start(client_id.clone())
            };
            self.presences.insert(plugin.clone(), (client_id, p));
        }
        if let Some((_, p)) = self.presences.get(&plugin) {
            p.update(Some(ember_discord::Activity {
                details,
                state,
                start: self.session_start,
                large_image: "ember-code".into(),
                large_text: "Ember Code".into(),
            }));
        }
    }

    #[cfg(test)]
    pub(crate) fn plugins_for_test(&self) -> Arc<Mutex<Vec<Plugin>>> {
        self.plugins.clone()
    }

    #[cfg(test)]
    pub(crate) fn plugin_workspaces_for_test(&self) -> Vec<Option<PathBuf>> {
        let handles = self.workspaces.lock().unwrap();
        handles.iter().filter(|h| Arc::strong_count(h) > 1).map(|h| h.read().unwrap().clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn apply_for_test(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        self.apply(effects, cx);
    }

    #[cfg(test)]
    pub(crate) fn presences_for_test(&self) -> Vec<(String, String)> {
        self.presences.iter().map(|(p, (id, _))| (p.clone(), id.clone())).collect()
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

    /// Takes effect at once (it only stores the path), so plugin calls queued
    /// after it, such as the active file of the new folder, already see it.
    pub fn set_workspace(&mut self, root: Option<PathBuf>, _cx: &mut Context<Self>) {
        self.workspace = root.clone();
        let mut handles = self.workspaces.lock().unwrap_or_else(|e| e.into_inner());
        handles.retain(|h| Arc::strong_count(h) > 1); // plugins that stopped
        for h in handles.iter() {
            *h.write().unwrap_or_else(|e| e.into_inner()) = root.clone();
        }
    }

    /// The UI's view of the running plugins: fresh unless a plugin call is
    /// running, then as of the last time none was.
    fn snapshot(&self) -> std::cell::Ref<'_, Snapshot> {
        let fresh = match self.plugins.try_lock() {
            Ok(plugins) => Some(Snapshot::of(&plugins)),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(Snapshot::of(&e.into_inner())),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        if let Some(s) = fresh {
            *self.snapshot.borrow_mut() = s;
        }
        self.snapshot.borrow()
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
        self.snapshot().commands.clone()
    }

    pub fn run_command(&mut self, plugin_id: String, command: String, cx: &mut Context<Self>) {
        self.each(move |p| if p.manifest.id == plugin_id { p.run_command(&command) } else { Ok(Vec::new()) }, cx);
    }

    /// The panels plugins show, in plugin order.
    pub fn panels(&self) -> Vec<PluginPanel> {
        self.snapshot().panels.clone()
    }

    /// Non-empty status texts, in plugin order.
    pub fn statuses(&self) -> Vec<String> {
        self.snapshot().statuses.clone()
    }

    pub fn installed_summary(&self) -> String {
        let summary = self.snapshot().summary.clone();
        if summary.is_empty() {
            return t("plugins.none_running").into();
        }
        summary.join(", ")
    }

    /// Installs from a folder containing `plugin.toml` and its `.wasm`.
    pub fn install_folder(&mut self, src: PathBuf, cx: &mut Context<Self>) {
        self.install(Source::Folder(src), cx);
    }

    /// Installed plugins with whether each is running.
    pub fn installed_plugins(&self) -> Vec<(Manifest, bool)> {
        let running = self.plugins.lock().unwrap_or_else(|e| e.into_inner());
        self.installed
            .values()
            .map(|(_, m)| {
                (m.clone(), self.active_data.contains(&m.id) || running.iter().any(|p| p.manifest.id == m.id))
            })
            .collect()
    }

    fn is_enabled(&self, id: &str) -> bool {
        self.active_data.contains(id)
            || self.plugins.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p.manifest.id == id)
    }

    /// Asks every plugin that answers language features for `language`, on a
    /// background thread. None when no plugin does.
    pub fn language_request<R: Send + 'static>(
        &mut self,
        language: &str,
        f: impl Fn(&mut Plugin) -> anyhow::Result<(R, Vec<Effect>)> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Task<Vec<R>>> {
        let answers = self.snapshot().languages.contains(language);
        if !answers {
            return None;
        }
        let plugins = self.plugins.clone();
        let language = language.to_string();
        Some(cx.spawn(async move |this, cx| {
            let (results, effects) = cx
                .background_spawn(async move {
                    let mut results = Vec::new();
                    let mut effects = Vec::new();
                    for p in plugins.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
                        if !p.languages.contains(&language) {
                            continue;
                        }
                        match f(p) {
                            Ok((r, e)) => {
                                results.push(r);
                                effects.extend(e);
                            }
                            Err(e) => effects.push(Effect::Notice { message: e.to_string(), is_error: true }),
                        }
                    }
                    (results, effects)
                })
                .await;
            this.update(cx, |this, cx| this.apply(effects, cx)).ok();
            results
        }))
    }

    /// Icon themes of enabled plugins: (plugin id, theme name).
    pub fn icon_themes(&self) -> Vec<(String, String)> {
        self.installed
            .values()
            .filter(|(_, m)| self.is_enabled(&m.id))
            .filter_map(|(_, m)| m.icon_theme.as_ref().map(|t| (m.id.clone(), t.name.clone())))
            .collect()
    }

    /// The icon theme of an enabled plugin, with the folder its files are in.
    pub fn icon_theme(&self, id: &str) -> Option<crate::ui_kit::IconTheme> {
        let (dir, m) = self.installed.get(id).filter(|_| self.is_enabled(id))?;
        Some(crate::ui_kit::IconTheme::new(dir.clone(), m.icon_theme.clone()?))
    }

    /// Snippets of enabled plugins by language, and messages for files that
    /// could not be read.
    pub fn snippets(&self) -> (crate::editor::snippet::PluginSnippets, Vec<String>) {
        let running: HashSet<String> =
            self.plugins.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.manifest.id.clone()).collect();
        let mut map: HashMap<String, Vec<crate::editor::snippet::SnippetDef>> = HashMap::new();
        let mut errors = Vec::new();
        for (dir, m) in self.installed.values() {
            if !(running.contains(&m.id) || self.active_data.contains(&m.id)) {
                continue;
            }
            for spec in &m.snippets {
                let file = spec.path.split('/').fold(dir.clone(), |p, part| p.join(part));
                match std::fs::read_to_string(&file)
                    .map_err(|e| e.to_string())
                    .and_then(|t| crate::editor::snippet::load_snippet_file(&t))
                {
                    Ok(defs) => {
                        for lang in &spec.languages {
                            map.entry(lang.clone()).or_default().extend(defs.iter().cloned());
                        }
                    }
                    Err(e) => errors.push(format!("{}: {}: {e}", m.name, spec.path)),
                }
            }
        }
        (crate::editor::snippet::PluginSnippets(map), errors)
    }

    /// Language servers and formatters of enabled plugins, for the LSP store.
    pub fn contributions(&self) -> (Vec<ember_lsp::ServerConfig>, Vec<crate::lsp::FormatterConfig>) {
        let running: HashSet<String> =
            self.plugins.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.manifest.id.clone()).collect();
        let enabled = self
            .installed
            .values()
            .map(|(_, m)| m)
            .filter(|m| running.contains(&m.id) || self.active_data.contains(&m.id));
        let mut servers = Vec::new();
        let mut formatters = Vec::new();
        for m in enabled {
            for s in &m.language_servers {
                let mut config = ember_lsp::ServerConfig::new(
                    &s.name,
                    &s.command,
                    &s.args.iter().map(String::as_str).collect::<Vec<_>>(),
                    &s.languages.iter().map(String::as_str).collect::<Vec<_>>(),
                );
                config.additional = s.additional;
                config.configuration = s.configuration.as_ref().and_then(|t| ember_lsp::serde_json::to_value(t).ok());
                config.install = s.install.clone();
                servers.push(config);
            }
            formatters.extend(m.formatters.iter().map(|f| crate::lsp::FormatterConfig {
                name: f.name.clone(),
                command: f.command.clone(),
                args: f.args.clone(),
                languages: f.languages.clone(),
                install: f.install.clone(),
            }));
        }
        (servers, formatters)
    }

    /// Restarts running plugins whose settings changed, so they see the new values.
    pub fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let running: Vec<String> =
            self.plugins.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.manifest.id.clone()).collect();
        for id in running {
            let Some((dir, manifest)) = self.installed.get(&id).cloned() else { continue };
            if self.started_with.get(&id) != Some(&config_for(&manifest, cx)) {
                self.presences.remove(&id); // the new instance sets its own
                self.start(Installed { dir, manifest }, cx);
            }
        }
    }

    /// Installed plugins that declare settings: (id, name, settings), by name.
    pub fn plugin_settings(&self) -> Vec<(String, String, Vec<ember_plugin_host::SettingSpec>)> {
        let mut out: Vec<_> = self
            .installed
            .values()
            .filter(|(_, m)| !m.settings.is_empty())
            .map(|(_, m)| (m.id.clone(), m.name.clone(), m.settings.clone()))
            .collect();
        out.sort_by_key(|p| p.1.to_lowercase());
        out
    }

    #[cfg(test)]
    pub(crate) fn started_with_for_test(&self, id: &str) -> Option<BTreeMap<String, String>> {
        self.started_with.get(id).cloned()
    }

    /// Stops a plugin, forgets its approval and deletes its folder.
    pub fn uninstall(&mut self, id: &str, cx: &mut Context<Self>) {
        self.plugins.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p.manifest.id != id);
        self.waiting.retain(|w| w.manifest.id != id);
        if self.approvals.remove(id).is_some() {
            self.save_approvals();
        }
        self.presences.remove(id);
        self.started_with.remove(id);
        let had_contributions = self
            .installed
            .get(id)
            .is_some_and(|(_, m)| !m.language_servers.is_empty() || !m.formatters.is_empty() || m.icon_theme.is_some());
        self.active_data.remove(id);
        if had_contributions {
            cx.emit(PluginEvent::ContributionsChanged);
        }
        if let Some((dir, manifest)) = self.installed.remove(id) {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => cx.emit(PluginEvent::Notice(tf("plugins.uninstalled", &[("name", &manifest.name)]), false)),
                Err(e) => cx.emit(PluginEvent::Notice(tf("plugins.install_failed", &[("error", &e)]), true)),
            }
        }
        cx.notify();
    }

    /// Downloads a registry package, checks it against the registry, installs it.
    pub fn install_from_registry(&mut self, version: crate::marketplace::Version, cx: &mut Context<Self>) {
        let (Some(dir), Some(host)) = (self.dir.clone(), self.host()) else { return };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let (bytes, official) =
                        test_download(&version).unwrap_or_else(|| crate::marketplace::download(&version))?;
                    ember_plugin_host::install_package(&host, &bytes, &dir)
                        .map(|i| (i, official))
                        .map_err(|e| format!("{e:#}"))
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok((installed, official)) => {
                    let name = installed.manifest.name.clone();
                    let key = if official { "plugins.installed_official" } else { "plugins.installed" };
                    cx.emit(PluginEvent::Notice(tf(key, &[("name", &name)]), false));
                    this.approvals.remove(&installed.manifest.id);
                    this.consider(installed, cx);
                }
                Err(e) => cx.emit(PluginEvent::Notice(tf("plugins.install_failed", &[("error", &e)]), true)),
            })
            .ok();
        })
        .detach();
    }

    /// Installs a plugin (sideloaded: it still asks for permission before it runs).
    pub fn install(&mut self, source: Source, cx: &mut Context<Self>) {
        let (Some(dir), Some(host)) = (self.dir.clone(), self.host()) else { return };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    match source {
                        Source::Folder(src) => ember_plugin_host::install_from_folder(&host, &src, &dir),
                        Source::Package(file) => {
                            let bytes = std::fs::read(&file)?;
                            ember_plugin_host::install_package(&host, &bytes, &dir)
                        }
                        Source::Url(url) => install_from_url(&host, &url, &dir),
                    }
                })
                .await;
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

/// Where a sideloaded plugin comes from.
pub enum Source {
    Folder(PathBuf),
    /// A `.ember-plugin` file.
    Package(PathBuf),
    /// An `https://` address of a `.ember-plugin` file, or of a Git repository
    /// whose top level holds `plugin.toml` and the built `.wasm`.
    Url(String),
}

#[derive(Debug, PartialEq, Eq)]
enum UrlKind {
    Package,
    Git,
}

fn classify(url: &str) -> anyhow::Result<UrlKind> {
    let url = url.trim();
    if !url.starts_with("https://") {
        anyhow::bail!("{}", t("plugins.https_only"));
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    Ok(if path.ends_with(".ember-plugin") { UrlKind::Package } else { UrlKind::Git })
}

fn install_from_url(
    host: &ember_plugin_host::Host,
    url: &str,
    dir: &Path,
) -> anyhow::Result<ember_plugin_host::Installed> {
    use ember_updater::http::Http as _;
    let url = url.trim();
    match classify(url)? {
        UrlKind::Package => {
            let http = ember_updater::http::UreqHttp::new(concat!("Ember Code/", env!("CARGO_PKG_VERSION")));
            let resp = http.get(url, &[]).map_err(|e| anyhow::anyhow!("{e}"))?;
            if resp.status != 200 {
                anyhow::bail!("{url}: HTTP {}", resp.status);
            }
            let bytes = ember_updater::http::read_limited(resp.body, ember_plugin_host::package::MAX_PACKAGE_BYTES)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            ember_plugin_host::install_package(host, &bytes, dir)
        }
        UrlKind::Git => {
            let tmp = tempfile::tempdir()?;
            let mut git = std::process::Command::new("git");
            git.args(["clone", "--depth", "1", "--quiet", "--", url]).arg(tmp.path().join("repo"));
            git.env("GIT_TERMINAL_PROMPT", "0");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                git.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let out = git.output().map_err(|e| anyhow::anyhow!("git: {e}"))?;
            if !out.status.success() {
                anyhow::bail!(
                    "git clone failed: {}",
                    String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("")
                );
            }
            let repo = tmp.path().join("repo");
            if !repo.join("plugin.toml").is_file() {
                anyhow::bail!("{}", t("plugins.no_manifest_in_repo"));
            }
            ember_plugin_host::install_from_folder(host, &repo, dir)
        }
    }
}

/// Tests serve registry downloads from here instead of the network (shared
/// across threads: downloads run in the background).
#[cfg(test)]
pub(crate) static TEST_DOWNLOADS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, Vec<u8>>>> =
    std::sync::LazyLock::new(Default::default);

/// A test's stand-in for a registry download (checked like a real one).
fn test_download(v: &crate::marketplace::Version) -> Option<Result<(Vec<u8>, bool), String>> {
    #[cfg(test)]
    {
        let bytes = TEST_DOWNLOADS.lock().unwrap_or_else(|e| e.into_inner()).get(&v.download_url).cloned()?;
        Some(crate::marketplace::verify_package(v, &bytes).map(|signed| (bytes, signed)))
    }
    #[cfg(not(test))]
    {
        let _ = v;
        None
    }
}

/// What a plugin sees through `get-config`: its declared defaults, then the
/// user's `[plugins."<id>"]` values as text.
fn config_for(manifest: &Manifest, cx: &gpui::App) -> BTreeMap<String, String> {
    let user = cx
        .try_global::<crate::theme::SettingsState>()
        .and_then(|s| s.0.plugins.get(&manifest.id))
        .map(|t| {
            t.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string)))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    manifest.config(user)
}

fn log_line(line: &str) {
    #[cfg(debug_assertions)]
    eprintln!("[plugin] {line}");
    #[cfg(not(debug_assertions))]
    let _ = line;
}

#[cfg(test)]
mod url_tests {
    use super::{UrlKind, classify};

    #[test]
    fn urls_are_https_packages_or_git_repositories() {
        assert_eq!(classify("https://example.com/x/acme.hello-1.0.0.ember-plugin").unwrap(), UrlKind::Package);
        assert_eq!(classify("https://example.com/a.ember-plugin?download=1").unwrap(), UrlKind::Package);
        assert_eq!(classify("https://github.com/acme/hello").unwrap(), UrlKind::Git);
        assert_eq!(classify("https://github.com/acme/hello.git").unwrap(), UrlKind::Git);
        for bad in ["http://example.com/a.ember-plugin", "file:///C:/x", "git@github.com:a/b.git", "ftp://x"] {
            assert!(classify(bad).is_err(), "{bad} must be refused");
        }
    }
}
