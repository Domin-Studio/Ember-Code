//! The plugin host. Plugins are WebAssembly components implementing the
//! `ember:plugin` WIT world (`sdk/wit`). They run in Wasmtime with:
//!
//! - **no WASI**: no files, network, clock or environment of their own;
//! - only the host functions in the WIT `host` interface, each checking the
//!   permissions the user granted (an ungranted call is refused and logged);
//! - a **memory cap** per plugin and a **fuel budget** per call, so a runaway
//!   plugin traps instead of freezing the editor.

mod manifest;
pub mod package;
pub mod secrets;

pub use manifest::{
    Engines, FormatterSpec, IconThemeSpec, LanguageServerSpec, Manifest, PLUGIN_API, SUPPORTED_APIS, SettingKind,
    SettingSpec, SettingValue, SnippetSpec,
};

use anyhow::{Context as _, Result, anyhow};
use secrets::SecretStore;
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use wasmtime::component::{Component as WasmComponent, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

/// The optional `language` exports, bound separately so plugins without them still load.
mod language_world {
    wasmtime::component::bindgen!({
        world: "language-extension",
        path: "../../sdk/wit",
    });
}
pub use language_world::exports::ember::plugin::language::Location;

wasmtime::component::bindgen!({
    world: "extension",
    path: "../../sdk/wit",
});

/// Memory a plugin may allocate.
pub const MEMORY_LIMIT: usize = 64 << 20;
/// Fuel (≈ WebAssembly instructions) per call into a plugin.
pub const FUEL_PER_CALL: u64 = 500_000_000;
/// Notifications a plugin may show per call.
const NOTICES_PER_CALL: u32 = 3;
/// Largest file a plugin may read.
const MAX_READ: u64 = 4 << 20;

/// Something a plugin asked the editor to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Log(String),
    Notice {
        message: String,
        is_error: bool,
    },
    Status(String),
    /// Set (`Some(details, state)`) or clear (`None`) this plugin's Discord presence.
    Discord {
        plugin: String,
        client_id: String,
        activity: Option<(String, String)>,
    },
    /// Open a terminal tab running a program.
    OpenTerminal {
        title: String,
        program: String,
        args: Vec<String>,
    },
    /// Show places in the open folder's files; choosing one opens it.
    ShowLocations {
        title: String,
        items: Vec<Found>,
    },
    /// The plugin's panel changed (read it from [`Plugin::panel`]).
    Panel,
}

/// A row of a plugin's panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelItem {
    pub label: String,
    pub description: String,
    pub depth: u32,
    /// Run with `run-command` when clicked; empty: not clickable.
    pub command: String,
}

/// At most this many rows in a panel, and this deep.
const MAX_PANEL_ITEMS: usize = 2000;
const MAX_PANEL_DEPTH: u32 = 8;

/// A place a plugin points at: a path relative to the open folder, a 0-based
/// line and character column, and the text shown for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub text: String,
}

/// At most this many items in one `show-locations` list.
const MAX_LOCATIONS: usize = 5000;
/// `fetch` limits: requests per call, response size, time.
const FETCHES_PER_CALL: u32 = 20;
const MAX_RESPONSE: u64 = 8 << 20;
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Whether a granted `net:` permission covers `host`: `net:api.example.com`
/// (that host), `net:*.example.com` (its subdomains) or `net:*` (any).
pub fn net_allowed<'a>(granted: impl IntoIterator<Item = &'a String>, host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    granted.into_iter().filter_map(|p| p.strip_prefix("net:")).any(|pattern| {
        let pattern = pattern.to_ascii_lowercase();
        match pattern.strip_prefix("*.") {
            _ if pattern == "*" => true,
            Some(domain) => host.ends_with(&format!(".{domain}")),
            None => host == pattern,
        }
    })
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

/// The HTTP client plugins' requests go through.
fn http_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        // `ring`, as in the updater (see ember-updater's http.rs).
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent("Ember-Code-plugin")
            .timeout_global(Some(FETCH_TIMEOUT))
            .build()
            .into()
    })
}

/// The open folder as a plugin sees it, shared with the app so it can be
/// changed while the plugin is running (a call may take a while in `fetch`).
pub type WorkspaceHandle = Arc<std::sync::RwLock<Option<PathBuf>>>;

impl State {
    fn workspace(&self) -> Option<PathBuf> {
        self.workspace.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub struct State {
    plugin_id: String,
    granted: HashSet<String>,
    secrets: Arc<dyn SecretStore>,
    /// `fetch` calls in the current call into the plugin.
    fetches: u32,
    /// The plugin's panel (title, rows); `None` when hidden.
    panel: Option<(String, Vec<PanelItem>)>,
    /// This plugin's own settings (`[plugins."<id>"]`), as text.
    config: BTreeMap<String, String>,
    /// The Discord application last used, so `discord-clear` knows it.
    discord_client: Option<String>,
    workspace: WorkspaceHandle,
    active_file: Option<String>,
    effects: Vec<Effect>,
    notices: u32,
    limits: StoreLimits,
}

impl State {
    fn allowed(&mut self, permission: &str, what: &str) -> bool {
        let ok = self.granted.contains(permission);
        if !ok {
            self.effects.push(Effect::Log(format!("refused {what}: permission \"{permission}\" not granted")));
        }
        ok
    }
}

/// Resolves a plugin-supplied relative path inside `root`, refusing escapes.
fn confine(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err("only paths inside the open folder are allowed".into());
    }
    // Symlinks could still point outside: compare canonical paths.
    let canon_root = root.canonicalize().map_err(|e| e.to_string())?;
    let canon = root.join(p).canonicalize().map_err(|_| format!("{rel}: not found"))?;
    if !canon.starts_with(&canon_root) {
        return Err("only paths inside the open folder are allowed".into());
    }
    Ok(canon)
}

impl ember::plugin::host::Host for State {
    fn log(&mut self, message: String) {
        self.effects.push(Effect::Log(message));
    }

    fn notify(&mut self, message: String, is_error: bool) {
        if self.notices < NOTICES_PER_CALL {
            self.notices += 1;
            self.effects.push(Effect::Notice { message, is_error });
        }
    }

    fn set_status(&mut self, text: String) {
        if self.allowed("ui.statusbar", "set-status") {
            self.effects.push(Effect::Status(text.chars().take(80).collect()));
        }
    }

    fn active_file(&mut self) -> Option<String> {
        if self.allowed("workspace.read", "active-file") { self.active_file.clone() } else { None }
    }

    fn read_file(&mut self, path: String) -> Result<String, String> {
        if !self.allowed("workspace.read", "read-file") {
            return Err("permission \"workspace.read\" not granted".into());
        }
        let root = self.workspace().ok_or("no folder is open")?;
        let full = confine(&root, &path)?;
        let meta = std::fs::metadata(&full).map_err(|e| e.to_string())?;
        if meta.len() > MAX_READ {
            return Err(format!("{path} is larger than {} MB", MAX_READ >> 20));
        }
        std::fs::read_to_string(&full).map_err(|e| format!("{path}: {e}"))
    }
}

impl ember::plugin::integrations::Host for State {
    fn discord_set_activity(&mut self, client_id: String, details: String, state: String) -> Result<(), String> {
        if !self.allowed("ipc:discord", "discord-set-activity") {
            return Err("permission \"ipc:discord\" not granted".into());
        }
        if client_id.is_empty() || client_id.len() > 32 || !client_id.chars().all(|c| c.is_ascii_digit()) {
            return Err("the Discord application id is a number from the Discord Developer Portal".into());
        }
        let clip = |s: String| s.chars().take(128).collect::<String>();
        self.discord_client = Some(client_id.clone());
        self.effects.push(Effect::Discord {
            plugin: self.plugin_id.clone(),
            client_id,
            activity: Some((clip(details), clip(state))),
        });
        Ok(())
    }

    fn discord_clear(&mut self) {
        if self.allowed("ipc:discord", "discord-clear")
            && let Some(client_id) = self.discord_client.clone()
        {
            self.effects.push(Effect::Discord { plugin: self.plugin_id.clone(), client_id, activity: None });
        }
    }

    fn open_terminal(&mut self, title: String, program: String, args: Vec<String>) -> Result<(), String> {
        if !self.allowed("terminal.run", "open-terminal") {
            return Err("permission \"terminal.run\" not granted".into());
        }
        if program.trim().is_empty() {
            return Err("no program given".into());
        }
        self.effects.push(Effect::OpenTerminal { title: title.chars().take(60).collect(), program, args });
        Ok(())
    }

    fn get_config(&mut self, key: String) -> Option<String> {
        self.config.get(&key).cloned()
    }

    fn workspace_name(&mut self) -> Option<String> {
        if !self.allowed("workspace.read", "workspace-name") {
            return None;
        }
        self.workspace()?.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    fn platform(&mut self) -> String {
        if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        }
        .into()
    }

    fn show_locations(&mut self, title: String, items: Vec<ember::plugin::integrations::Found>) {
        if !self.allowed("workspace.read", "show-locations") {
            return;
        }
        let items = items
            .into_iter()
            .take(MAX_LOCATIONS)
            .map(|f| Found { path: f.path, line: f.line, column: f.column, text: f.text.chars().take(200).collect() })
            .collect();
        self.effects.push(Effect::ShowLocations { title: title.chars().take(80).collect(), items });
    }

    fn fetch(
        &mut self,
        request: ember::plugin::integrations::HttpRequest,
    ) -> Result<ember::plugin::integrations::HttpResponse, String> {
        use ureq::http;
        let uri: http::Uri = request.url.parse().map_err(|_| format!("not a URL: {}", request.url))?;
        let host = uri.host().unwrap_or_default().to_string();
        match uri.scheme_str() {
            Some("https") => {}
            Some("http") if is_loopback(&host) => {}
            _ => return Err("only https:// URLs (http:// just for localhost)".into()),
        }
        if !net_allowed(&self.granted, &host) {
            self.effects.push(Effect::Log(format!("refused fetch: permission \"net:{host}\" not granted")));
            return Err(format!("permission \"net:{host}\" not granted"));
        }
        if self.fetches >= FETCHES_PER_CALL {
            return Err(format!("at most {FETCHES_PER_CALL} requests at a time"));
        }
        self.fetches += 1;
        let method = request.method.to_ascii_uppercase();
        if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD") {
            return Err(format!("unsupported method {method}"));
        }
        let mut builder = http::Request::builder().method(method.as_str()).uri(uri);
        for (k, v) in &request.headers {
            builder = builder.header(k, v);
        }
        let req = builder.body(request.body.unwrap_or_default()).map_err(|e| e.to_string())?;
        let started = std::time::Instant::now();
        let result = http_agent().run(req);
        let mut resp = match result {
            Ok(r) => r,
            Err(e) => {
                self.effects.push(Effect::Log(format!("fetch {method} {host}: {e}")));
                return Err(e.to_string());
            }
        };
        let status = resp.status().as_u16();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let body = if method == "HEAD" {
            Vec::new()
        } else {
            resp.body_mut().with_config().limit(MAX_RESPONSE).read_to_vec().map_err(|e| e.to_string())?
        };
        self.effects.push(Effect::Log(format!(
            "fetch {method} {host} → {status} ({} bytes, {} ms)",
            body.len(),
            started.elapsed().as_millis()
        )));
        Ok(ember::plugin::integrations::HttpResponse { status, headers, body })
    }

    fn secret_get(&mut self, key: String) -> Result<Option<String>, String> {
        if !self.allowed("secrets", "secret-get") {
            return Err("permission \"secrets\" not granted".into());
        }
        secrets::check_key(&key)?;
        self.secrets.get(&self.plugin_id, &key)
    }

    fn secret_set(&mut self, key: String, value: String) -> Result<(), String> {
        if !self.allowed("secrets", "secret-set") {
            return Err("permission \"secrets\" not granted".into());
        }
        secrets::check_key(&key)?;
        if value.len() > secrets::MAX_SECRET {
            return Err(format!("a secret is at most {} bytes", secrets::MAX_SECRET));
        }
        self.secrets.set(&self.plugin_id, &key, &value)
    }

    fn secret_delete(&mut self, key: String) -> Result<(), String> {
        if !self.allowed("secrets", "secret-delete") {
            return Err("permission \"secrets\" not granted".into());
        }
        secrets::check_key(&key)?;
        self.secrets.delete(&self.plugin_id, &key)
    }

    fn set_panel(&mut self, title: String, items: Vec<ember::plugin::integrations::PanelItem>) {
        if !self.allowed("ui.panel", "set-panel") {
            return;
        }
        let clip = |s: String, n: usize| s.replace(['\n', '\r', '\t'], " ").chars().take(n).collect::<String>();
        let title = clip(title, 60);
        self.panel = (!title.trim().is_empty()).then(|| {
            let rows = items
                .into_iter()
                .take(MAX_PANEL_ITEMS)
                .map(|i| PanelItem {
                    label: clip(i.label, 200),
                    description: clip(i.description, 200),
                    depth: i.depth.min(MAX_PANEL_DEPTH),
                    command: i.command.chars().take(200).collect(),
                })
                .collect();
            (title, rows)
        });
        self.effects.push(Effect::Panel);
    }

    fn find_files(&mut self, pattern: String, limit: u32) -> Vec<String> {
        if !self.allowed("workspace.read", "find-files") {
            return Vec::new();
        }
        let Some(root) = self.workspace() else { return Vec::new() };
        find_files(&root, &pattern, limit.min(MAX_FIND) as usize)
    }
}

/// At most this many results from `find-files`.
const MAX_FIND: u32 = 2000;

/// Files under `root` matching a glob (relative, `/`-separated paths), the
/// way a project search sees them: .gitignore'd and hidden files are skipped.
fn find_files(root: &Path, pattern: &str, limit: usize) -> Vec<String> {
    let mut overrides = ignore::overrides::OverrideBuilder::new(root);
    if overrides.add(pattern).is_err() {
        return Vec::new();
    }
    let Ok(overrides) = overrides.build() else { return Vec::new() };
    let mut out = Vec::new();
    for entry in ignore::WalkBuilder::new(root).overrides(overrides).build().flatten() {
        if out.len() >= limit {
            break;
        }
        if entry.file_type().is_some_and(|t| t.is_file())
            && let Ok(rel) = entry.path().strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    out.sort();
    out
}

/// Accepts a component, or a core module built with `wit-bindgen` (which
/// embeds the component type), and returns component bytes.
pub fn componentize(wasm: &[u8]) -> Result<Vec<u8>> {
    if wasm.len() < 8 || &wasm[..4] != b"\0asm" {
        return Err(anyhow!("not a WebAssembly file"));
    }
    // Version field: modules are 1; components carry layer 1 in the high half.
    if wasm[4..8] == [0x0d, 0x00, 0x01, 0x00] {
        return Ok(wasm.to_vec());
    }
    wit_component::ComponentEncoder::default()
        .module(wasm)
        .context("this module wasn't built for the Ember plugin API (missing component type)")?
        .validate(true)
        .encode()
        .context("couldn't turn the module into a component")
}

pub struct Host {
    engine: Engine,
    linker: Linker<State>,
    secrets: Arc<dyn SecretStore>,
}

impl Host {
    pub fn new() -> Result<Host> {
        let mut config = Config::new();
        config.wasm_component_model(true).consume_fuel(true);
        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);
        Extension::add_to_linker::<State, HasSelf<State>>(&mut linker, |s| s)?;
        // Until the app chooses a store, secrets last only as long as the process.
        Ok(Host { engine, linker, secrets: Arc::new(secrets::MemorySecrets::default()) })
    }

    /// Where plugins' secrets go (for plugins loaded after this call).
    pub fn set_secrets(&mut self, store: Arc<dyn SecretStore>) {
        self.secrets = store;
    }

    /// Checks that `wasm` is a plugin for this API version (it must export
    /// the `ember:plugin/plugin` interface), without running it.
    pub fn check(&self, wasm: &[u8]) -> Result<()> {
        let component = WasmComponent::new(&self.engine, componentize(wasm)?)?;
        let ty = component.component_type();
        let exported = ty.exports(&self.engine).any(|(name, _)| name == "ember:plugin/plugin@0.1.0");
        if exported {
            Ok(())
        } else {
            Err(anyhow!("this isn't an Ember Code plugin (plugin API {})", SUPPORTED_APIS.join(" / ")))
        }
    }

    /// Compiles and instantiates a plugin. `granted`: the permissions the user
    /// approved; `config`: the plugin's own settings.
    pub fn load(
        &self,
        manifest: Manifest,
        wasm: &[u8],
        granted: HashSet<String>,
        workspace: Option<PathBuf>,
        config: BTreeMap<String, String>,
    ) -> Result<Plugin> {
        let component = WasmComponent::new(&self.engine, componentize(wasm)?)?;
        let state = State {
            plugin_id: manifest.id.clone(),
            granted,
            secrets: self.secrets.clone(),
            fetches: 0,
            panel: None,
            config,
            discord_client: None,
            workspace: Arc::new(std::sync::RwLock::new(workspace)),
            active_file: None,
            effects: Vec::new(),
            notices: 0,
            limits: StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).instances(4).build(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store.set_fuel(FUEL_PER_CALL)?;
        let instance = self
            .linker
            .instantiate(&mut store, &component)
            .map_err(|e| anyhow!("{} couldn't start: {e:#}", manifest.name))?;
        let bindings =
            Extension::new(&mut store, &instance).map_err(|e| anyhow!("{} couldn't start: {e:#}", manifest.name))?;
        // Plugins that answer language features also export `language`.
        let language = language_world::LanguageExtension::new(&mut store, &instance).ok();
        Ok(Plugin {
            manifest,
            store,
            bindings,
            language,
            languages: Vec::new(),
            commands: Vec::new(),
            status: String::new(),
        })
    }
}

pub struct Plugin {
    pub manifest: Manifest,
    store: Store<State>,
    bindings: Extension,
    language: Option<language_world::LanguageExtension>,
    /// The languages it answers language features for (after `activate`).
    pub languages: Vec<String>,
    /// (id, title) of the plugin's palette commands.
    pub commands: Vec<(String, String)>,
    /// The plugin's status-bar text.
    pub status: String,
}

impl Plugin {
    /// Runs one call with a fresh fuel budget and collects its effects.
    /// Calls into the `language` exports (callers check `language` first).
    fn call_language<R>(
        &mut self,
        f: impl FnOnce(&language_world::exports::ember::plugin::language::Guest, &mut Store<State>) -> wasmtime::Result<R>,
    ) -> Result<(R, Vec<Effect>)> {
        let Some(lang) = self.language.take() else {
            return Err(anyhow!("{} has no language features", self.manifest.name));
        };
        let result = self.call(|_, store| f(lang.ember_plugin_language(), store));
        self.language = Some(lang);
        result
    }

    /// Where the symbol at (line, column) is defined, per the plugin.
    pub fn definition(
        &mut self,
        path: &str,
        text: &str,
        line: u32,
        column: u32,
    ) -> Result<(Vec<Location>, Vec<Effect>)> {
        self.call_language(|l, s| l.call_definition(s, path, text, line, column))
    }

    /// Hover text for (line, column), per the plugin.
    pub fn hover(&mut self, path: &str, text: &str, line: u32, column: u32) -> Result<(Option<String>, Vec<Effect>)> {
        self.call_language(|l, s| l.call_hover(s, path, text, line, column))
    }

    fn call<R>(
        &mut self,
        f: impl FnOnce(&Extension, &mut Store<State>) -> wasmtime::Result<R>,
    ) -> Result<(R, Vec<Effect>)> {
        self.store.set_fuel(FUEL_PER_CALL)?;
        self.store.data_mut().notices = 0;
        self.store.data_mut().fetches = 0;
        let result = f(&self.bindings, &mut self.store);
        let effects = std::mem::take(&mut self.store.data_mut().effects);
        for e in &effects {
            if let Effect::Status(s) = e {
                self.status = s.clone();
            }
        }
        match result {
            Ok(r) => Ok((r, effects)),
            Err(e) if self.store.get_fuel().is_ok_and(|f| f == 0) => {
                let _ = e;
                Err(anyhow!("{} took too long and was stopped", self.manifest.name))
            }
            Err(e) => Err(anyhow!("{} failed: {e:#}", self.manifest.name)),
        }
    }

    pub fn activate(&mut self) -> Result<Vec<Effect>> {
        let (commands, mut effects) = self.call(|b, s| b.ember_plugin_plugin().call_activate(s))?;
        if self.language.is_some() {
            let (languages, more) = self.call_language(|l, s| l.call_languages(s))?;
            self.languages = languages;
            effects.extend(more);
        }
        // Only a plugin that offers commands needs `ui.commands`.
        let allowed = commands.is_empty() || self.store.data_mut().allowed("ui.commands", "commands");
        self.commands = if allowed { commands.into_iter().map(|c| (c.id, c.title)).collect() } else { Vec::new() };
        // A refusal is reported with this call, not the next one.
        effects.append(&mut self.store.data_mut().effects);
        Ok(effects)
    }

    pub fn run_command(&mut self, id: &str) -> Result<Vec<Effect>> {
        let (result, mut effects) = self.call(|b, s| b.ember_plugin_plugin().call_run_command(s, id))?;
        if let Err(message) = result {
            effects.push(Effect::Notice { message: format!("{}: {message}", self.manifest.name), is_error: true });
        }
        Ok(effects)
    }

    /// Tells the plugin which file is active (relative to the open folder).
    pub fn set_active_file(&mut self, path: Option<String>) -> Result<Vec<Effect>> {
        self.store.data_mut().active_file = path.clone();
        let ((), effects) = self.call(|b, s| b.ember_plugin_plugin().call_active_file_changed(s, path.as_deref()))?;
        Ok(effects)
    }

    /// The plugin's panel: its title and rows, if it shows one.
    pub fn panel(&self) -> Option<&(String, Vec<PanelItem>)> {
        self.store.data().panel.as_ref()
    }

    pub fn set_workspace(&mut self, root: Option<PathBuf>) {
        *self.store.data().workspace.write().unwrap_or_else(|e| e.into_inner()) = root;
    }

    /// The plugin's open folder, to change without waiting for a running call.
    pub fn workspace_handle(&self) -> WorkspaceHandle {
        self.store.data().workspace.clone()
    }
}

/// A plugin found on disk: `<dir>/plugin.toml` plus its entry `.wasm`.
pub struct Installed {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

/// Lists plugins in `plugins_dir` (one folder each). Broken ones are returned as errors.
pub fn discover(plugins_dir: &Path) -> Vec<Result<Installed, String>> {
    let Ok(entries) = std::fs::read_dir(plugins_dir) else { return Vec::new() };
    let mut out: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let dir = e.path();
            let text = std::fs::read_to_string(dir.join("plugin.toml"))
                .map_err(|err| format!("{}: {err}", dir.join("plugin.toml").display()))?;
            let manifest = Manifest::parse(&text).map_err(|err| format!("{}: {err}", dir.display()))?;
            Ok(Installed { dir, manifest })
        })
        .collect();
    out.sort_by_key(|r| r.as_ref().map(|i| i.manifest.id.clone()).unwrap_or_default());
    out
}

/// Copies a plugin folder into `plugins_dir/<id>` after validating it.
pub fn install_from_folder(host: &Host, src: &Path, plugins_dir: &Path) -> Result<Installed> {
    // The same files and checks as a package: manifest, entry, icons, extras.
    let (_, bytes) = package::pack(src)?;
    install_package(host, &bytes, plugins_dir)
}

/// Public keys (base64 ed25519) whose signatures mark a registry package as
/// official. The private half is kept by the owner (`ember-plugin keygen`).
pub const OFFICIAL_SIGNING_KEYS: &[&str] = &["M191vyBpmmmOX3NQj4/3PKW6AezRvMQELl1X59Y7U+I="];

pub fn official_keys() -> Vec<ed25519_dalek::VerifyingKey> {
    use base64::Engine as _;
    OFFICIAL_SIGNING_KEYS
        .iter()
        .filter_map(|k| base64::engine::general_purpose::STANDARD.decode(k).ok())
        .filter_map(|b| <[u8; 32]>::try_from(b).ok())
        .filter_map(|b| ed25519_dalek::VerifyingKey::from_bytes(&b).ok())
        .collect()
}

/// Installs a `.ember-plugin` package into `plugins_dir/<id>` after checking
/// that its entry is a valid plugin.
pub fn install_package(host: &Host, bytes: &[u8], plugins_dir: &Path) -> Result<Installed> {
    let contents = package::unpack(bytes)?;
    if let Some(entry) = &contents.manifest.entry {
        let wasm = contents.files.iter().find(|(n, _)| n == entry).map(|(_, b)| b.as_slice()).unwrap_or_default();
        host.check(wasm)?;
    }
    let dir = package::write_installed(&contents, plugins_dir)?;
    Ok(Installed { dir, manifest: contents.manifest })
}

#[cfg(test)]
mod tests;
