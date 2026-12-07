//! Where plugins keep secrets (API tokens and the like), one namespace per
//! plugin: the Windows Credential Manager, the macOS Keychain, or on Linux a
//! file only the user can read.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// Longest key a plugin may use.
pub const MAX_KEY: usize = 64;
/// Largest secret (the Windows Credential Manager stores at most 2560 bytes).
pub const MAX_SECRET: usize = 2048;

pub trait SecretStore: Send + Sync {
    fn get(&self, plugin: &str, key: &str) -> Result<Option<String>, String>;
    fn set(&self, plugin: &str, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, plugin: &str, key: &str) -> Result<(), String>;
}

/// Checks a plugin-chosen key: letters, digits, `.`, `_` and `-`.
pub fn check_key(key: &str) -> Result<(), String> {
    let ok = !key.is_empty()
        && key.len() <= MAX_KEY
        && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if ok { Ok(()) } else { Err(format!("a secret's key is 1–{MAX_KEY} letters, digits, '.', '_' or '-'")) }
}

/// Secrets in memory, for tests (and when no store is available).
#[derive(Default)]
pub struct MemorySecrets {
    values: Mutex<BTreeMap<(String, String), String>>,
}

impl SecretStore for MemorySecrets {
    fn get(&self, plugin: &str, key: &str) -> Result<Option<String>, String> {
        Ok(self.values.lock().unwrap_or_else(|e| e.into_inner()).get(&(plugin.into(), key.into())).cloned())
    }
    fn set(&self, plugin: &str, key: &str, value: &str) -> Result<(), String> {
        self.values.lock().unwrap_or_else(|e| e.into_inner()).insert((plugin.into(), key.into()), value.into());
        Ok(())
    }
    fn delete(&self, plugin: &str, key: &str) -> Result<(), String> {
        self.values.lock().unwrap_or_else(|e| e.into_inner()).remove(&(plugin.into(), key.into()));
        Ok(())
    }
}

/// The service name a plugin's secrets are filed under.
fn service(plugin: &str) -> String {
    format!("ember-code.plugin.{plugin}")
}

/// Where Ember Code keeps its own secrets, such as AI providers' API keys.
/// No plugin can reach it: plugins' services all start with `ember-code.plugin.`.
const APP_SERVICE: &str = "ember-code.app";

impl SystemSecrets {
    /// One of Ember Code's own secrets (not a plugin's).
    pub fn get_app(&self, key: &str) -> Result<Option<String>, String> {
        check_key(key)?;
        self.get_in(APP_SERVICE, key)
    }
    pub fn set_app(&self, key: &str, value: &str) -> Result<(), String> {
        check_key(key)?;
        self.set_in(APP_SERVICE, key, value)
    }
    pub fn delete_app(&self, key: &str) -> Result<(), String> {
        check_key(key)?;
        self.delete_in(APP_SERVICE, key)
    }
}

/// The operating system's credential store.
#[cfg(any(windows, target_os = "macos"))]
pub struct SystemSecrets {
    ready: Result<(), String>,
}

#[cfg(any(windows, target_os = "macos"))]
impl SystemSecrets {
    /// `_file` is only used on Linux.
    pub fn new(_file: PathBuf) -> Self {
        static READY: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
        let ready = READY
            .get_or_init(|| {
                #[cfg(windows)]
                let store = windows_native_keyring_store::Store::new();
                #[cfg(target_os = "macos")]
                let store = apple_native_keyring_store::keychain::Store::new();
                let store = store.map_err(|e| e.to_string())?;
                keyring_core::set_default_store(store);
                Ok(())
            })
            .clone();
        Self { ready }
    }

    fn entry(&self, service: &str, key: &str) -> Result<keyring_core::Entry, String> {
        self.ready.clone()?;
        keyring_core::Entry::new(service, key).map_err(|e| e.to_string())
    }

    fn get_in(&self, service: &str, key: &str) -> Result<Option<String>, String> {
        match self.entry(service, key)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set_in(&self, service: &str, key: &str, value: &str) -> Result<(), String> {
        self.entry(service, key)?.set_password(value).map_err(|e| e.to_string())
    }
    fn delete_in(&self, service: &str, key: &str) -> Result<(), String> {
        match self.entry(service, key)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// On Linux: a TOML file readable only by the user (no keyring daemon is
/// assumed).
#[cfg(not(any(windows, target_os = "macos")))]
pub struct SystemSecrets {
    file: PathBuf,
    lock: Mutex<()>,
}

#[cfg(not(any(windows, target_os = "macos")))]
impl SystemSecrets {
    pub fn new(file: PathBuf) -> Self {
        Self { file, lock: Mutex::new(()) }
    }

    fn load(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        std::fs::read_to_string(&self.file).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    fn save(&self, all: &BTreeMap<String, BTreeMap<String, String>>) -> Result<(), String> {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = toml::to_string(all).map_err(|e| e.to_string())?;
        let tmp = self.file.with_extension("tmp");
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.file).map_err(|e| e.to_string())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
impl SystemSecrets {
    fn get_in(&self, service: &str, key: &str) -> Result<Option<String>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        Ok(self.load().get(service).and_then(|m| m.get(key)).cloned())
    }
    fn set_in(&self, service: &str, key: &str, value: &str) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.load();
        all.entry(service.into()).or_default().insert(key.into(), value.into());
        self.save(&all)
    }
    fn delete_in(&self, service: &str, key: &str) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.load();
        if let Some(m) = all.get_mut(service) {
            m.remove(key);
            if m.is_empty() {
                all.remove(service);
            }
        }
        self.save(&all)
    }
}

impl SecretStore for SystemSecrets {
    fn get(&self, plugin: &str, key: &str) -> Result<Option<String>, String> {
        self.get_in(&service(plugin), key)
    }
    fn set(&self, plugin: &str, key: &str, value: &str) -> Result<(), String> {
        self.set_in(&service(plugin), key, value)
    }
    fn delete(&self, plugin: &str, key: &str) -> Result<(), String> {
        self.delete_in(&service(plugin), key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_checked() {
        assert!(check_key("github.token").is_ok());
        assert!(check_key("").is_err());
        assert!(check_key("a/b").is_err());
        assert!(check_key(&"k".repeat(MAX_KEY + 1)).is_err());
    }

    /// On Linux the store is a file in a folder of the app's choosing, so
    /// it can be tested in a temporary one.
    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn the_linux_file_is_private_and_per_plugin() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub/secrets.toml");
        let store = SystemSecrets::new(file.clone());
        store.set("a.plugin", "token", "one").unwrap();
        store.set("b.plugin", "token", "two").unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let again = SystemSecrets::new(file);
        assert_eq!(again.get("a.plugin", "token").unwrap().as_deref(), Some("one"));
        assert_eq!(again.get("b.plugin", "token").unwrap().as_deref(), Some("two"));
        again.delete("a.plugin", "token").unwrap();
        assert_eq!(again.get("a.plugin", "token").unwrap(), None);
        assert_eq!(again.get("b.plugin", "token").unwrap().as_deref(), Some("two"));

        // Ember Code's own secrets are apart from every plugin's.
        again.set_app("ai.openai", "sk-app").unwrap();
        assert_eq!(again.get_app("ai.openai").unwrap().as_deref(), Some("sk-app"));
        assert_eq!(again.get("app", "ai.openai").unwrap(), None);
        again.delete_app("ai.openai").unwrap();
        assert_eq!(again.get_app("ai.openai").unwrap(), None);
    }

    #[test]
    fn no_plugin_id_reaches_the_app_secrets() {
        assert!(!APP_SERVICE.starts_with("ember-code.plugin."));
        for id in ["app", "ember-code.app", "", "."] {
            assert_ne!(service(id), APP_SERVICE, "{id}");
        }
    }

    /// Writes, reads and deletes one entry in the real store, under a
    /// throwaway plugin id. Opt-in: it touches the user's credential store.
    #[test]
    #[ignore]
    fn the_system_store_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = SystemSecrets::new(dir.path().join("secrets.toml"));
        let plugin = format!("ember-test-{}", std::process::id());
        assert_eq!(store.get(&plugin, "token").unwrap(), None);
        store.set(&plugin, "token", "s3cret ✓").unwrap();
        assert_eq!(store.get(&plugin, "token").unwrap().as_deref(), Some("s3cret ✓"));
        store.set(&plugin, "token", "changed").unwrap();
        assert_eq!(store.get(&plugin, "token").unwrap().as_deref(), Some("changed"));
        store.delete(&plugin, "token").unwrap();
        assert_eq!(store.get(&plugin, "token").unwrap(), None);
        store.delete(&plugin, "token").unwrap();
    }
}
