//! AI providers' API keys in the system's credential store (the Windows
//! Credential Manager, the macOS Keychain, or on Linux a file only you can
//! read), filed under Ember Code's own name where no plugin can reach them.

use crate::ai_panel::KeyStore;
use ember_ai::Provider;
use std::sync::Arc;

/// The name a provider's key is stored under.
fn key_name(provider: Provider) -> String {
    format!("ai.{}", provider.id())
}

struct SystemKeys(ember_plugin_host::secrets::SystemSecrets);

impl KeyStore for SystemKeys {
    fn get(&self, provider: Provider) -> Result<Option<String>, String> {
        self.0.get_app(&key_name(provider))
    }
    fn set(&self, provider: Provider, key: &str) -> Result<(), String> {
        if key.len() > ember_plugin_host::secrets::MAX_SECRET {
            return Err(format!("the key is longer than {} characters", ember_plugin_host::secrets::MAX_SECRET));
        }
        self.0.set_app(&key_name(provider), key)
    }
    fn delete(&self, provider: Provider) -> Result<(), String> {
        self.0.delete_app(&key_name(provider))
    }
}

/// A store that refuses everything (no configuration folder to keep a file in).
struct NoKeys;

impl KeyStore for NoKeys {
    fn get(&self, _: Provider) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn set(&self, _: Provider, _: &str) -> Result<(), String> {
        Err("there is nowhere to keep the key".into())
    }
    fn delete(&self, _: Provider) -> Result<(), String> {
        Ok(())
    }
}

/// The real store. Never used by tests, which must not touch the user's credentials.
pub fn system() -> Arc<dyn KeyStore> {
    match ember_settings::config_dir() {
        Some(dir) => Arc::new(SystemKeys(ember_plugin_host::secrets::SystemSecrets::new(dir.join("secrets.toml")))),
        None => Arc::new(NoKeys),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_has_a_valid_key_name() {
        for p in Provider::ALL {
            ember_plugin_host::secrets::check_key(&key_name(p)).unwrap();
        }
    }
}
