//! AI providers' API keys in the system's credential store (the Windows
//! Credential Manager, the macOS Keychain, or on Linux a file only you can
//! read), filed under Ember Code's own name where no plugin can reach them.

use crate::ai_panel::KeyStore;
use ember_ai::Provider;
use std::sync::Arc;

/// The name a provider's key in `slot` is stored under: `ai.<provider>` for the
/// first (as before there were several), then `ai.<provider>.2`, `.3`…
fn key_name(provider: Provider, slot: usize) -> String {
    if slot == 0 { format!("ai.{}", provider.id()) } else { format!("ai.{}.{}", provider.id(), slot + 1) }
}

struct SystemKeys(ember_plugin_host::secrets::SystemSecrets);

impl KeyStore for SystemKeys {
    fn get(&self, provider: Provider, slot: usize) -> Result<Option<String>, String> {
        self.0.get_app(&key_name(provider, slot))
    }
    fn set(&self, provider: Provider, slot: usize, key: &str) -> Result<(), String> {
        if key.len() > ember_plugin_host::secrets::MAX_SECRET {
            return Err(format!("the key is longer than {} characters", ember_plugin_host::secrets::MAX_SECRET));
        }
        self.0.set_app(&key_name(provider, slot), key)
    }
    fn delete(&self, provider: Provider, slot: usize) -> Result<(), String> {
        self.0.delete_app(&key_name(provider, slot))
    }
}

/// A store that refuses everything (no configuration folder to keep a file in).
struct NoKeys;

impl KeyStore for NoKeys {
    fn get(&self, _: Provider, _: usize) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn set(&self, _: Provider, _: usize, _: &str) -> Result<(), String> {
        Err("there is nowhere to keep the key".into())
    }
    fn delete(&self, _: Provider, _: usize) -> Result<(), String> {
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
    fn every_provider_and_slot_has_a_valid_distinct_key_name() {
        let mut names = std::collections::BTreeSet::new();
        for p in Provider::ALL {
            for slot in 0..ember_ai::MAX_KEYS {
                let name = key_name(p, slot);
                ember_plugin_host::secrets::check_key(&name).unwrap();
                assert!(names.insert(name), "names are unique");
            }
        }
        // The first slot keeps the name a single key had, so a key saved earlier still works.
        assert_eq!(key_name(Provider::OpenAi, 0), "ai.openai");
    }
}
