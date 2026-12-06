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

pub use manifest::{
    Engines, FormatterSpec, LanguageServerSpec, Manifest, PLUGIN_API, SUPPORTED_APIS, SettingKind, SettingSpec,
    SettingValue,
};

use anyhow::{Context as _, Result, anyhow};
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};
use wasmtime::component::{Component as WasmComponent, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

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
}

pub struct State {
    plugin_id: String,
    granted: HashSet<String>,
    /// This plugin's own settings (`[plugins."<id>"]`), as text.
    config: BTreeMap<String, String>,
    /// The Discord application last used, so `discord-clear` knows it.
    discord_client: Option<String>,
    workspace: Option<PathBuf>,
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
        let root = self.workspace.clone().ok_or("no folder is open")?;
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
        self.workspace.as_ref()?.file_name().map(|n| n.to_string_lossy().into_owned())
    }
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
}

impl Host {
    pub fn new() -> Result<Host> {
        let mut config = Config::new();
        config.wasm_component_model(true).consume_fuel(true);
        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);
        Extension::add_to_linker::<State, HasSelf<State>>(&mut linker, |s| s)?;
        Ok(Host { engine, linker })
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
            config,
            discord_client: None,
            workspace,
            active_file: None,
            effects: Vec::new(),
            notices: 0,
            limits: StoreLimitsBuilder::new().memory_size(MEMORY_LIMIT).instances(4).build(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store.set_fuel(FUEL_PER_CALL)?;
        let bindings = Extension::instantiate(&mut store, &component, &self.linker)
            .map_err(|e| anyhow!("{} couldn't start: {e:#}", manifest.name))?;
        Ok(Plugin { manifest, store, bindings, commands: Vec::new(), status: String::new() })
    }
}

pub struct Plugin {
    pub manifest: Manifest,
    store: Store<State>,
    bindings: Extension,
    /// (id, title) of the plugin's palette commands.
    pub commands: Vec<(String, String)>,
    /// The plugin's status-bar text.
    pub status: String,
}

impl Plugin {
    /// Runs one call with a fresh fuel budget and collects its effects.
    fn call<R>(
        &mut self,
        f: impl FnOnce(&Extension, &mut Store<State>) -> wasmtime::Result<R>,
    ) -> Result<(R, Vec<Effect>)> {
        self.store.set_fuel(FUEL_PER_CALL)?;
        self.store.data_mut().notices = 0;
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

    pub fn set_workspace(&mut self, root: Option<PathBuf>) {
        self.store.data_mut().workspace = root;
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
    let text = std::fs::read_to_string(src.join("plugin.toml")).context("no plugin.toml in that folder")?;
    let manifest = Manifest::parse(&text).map_err(|e| anyhow!(e))?;
    let entry = manifest.entry.clone().ok_or_else(|| anyhow!("the plugin has no entry .wasm"))?;
    let wasm = std::fs::read(src.join(&entry)).with_context(|| format!("missing {entry}"))?;
    host.check(&wasm)?; // reject anything that isn't a valid plugin before copying
    let dest = plugins_dir.join(&manifest.id);
    std::fs::create_dir_all(&dest)?;
    std::fs::write(dest.join("plugin.toml"), text)?;
    std::fs::write(dest.join(&entry), wasm)?;
    Ok(Installed { dir: dest, manifest })
}

/// Public keys (base64 ed25519) whose signatures mark a registry package as
/// official. Empty until the owner generates the signing key
/// (`ember-plugin keygen`) and adds its public half here.
pub const OFFICIAL_SIGNING_KEYS: &[&str] = &[];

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
