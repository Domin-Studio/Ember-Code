//! The plugin registry (`Ember-Code-Plugins/registry/index.json`): fetching
//! it (only when the Extensions page asks), choosing versions, and
//! downloading packages with their size, SHA-256 and signature checked.

use serde::Deserialize;
use std::path::PathBuf;

#[cfg_attr(test, allow(dead_code))] // tests never download the registry
pub const REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/Domin-Studio/Ember-Code-Plugins/main/registry/index.json";
/// Packages may only come from the organisation's GitHub (as the schema requires).
const DOWNLOAD_PREFIX: &str = "https://github.com/Domin-Studio/";
#[cfg_attr(test, allow(dead_code))] // tests never download the registry
const MAX_INDEX_BYTES: u64 = 4 << 20;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Index {
    pub schema_version: u32,
    #[serde(default)]
    pub plugins: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub publisher: String,
    pub description: String,
    #[serde(default)]
    pub categories: Vec<String>,
    /// "official", "verified" or "community".
    pub trust: String,
    #[serde(default)]
    pub featured: bool,
    pub versions: Vec<Version>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Version {
    pub version: String,
    pub download_url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub yanked: bool,
}

impl Entry {
    /// The newest version that hasn't been withdrawn.
    pub fn latest(&self) -> Option<&Version> {
        self.versions
            .iter()
            .filter(|v| !v.yanked)
            .filter_map(|v| semver::Version::parse(&v.version).ok().map(|s| (s, v)))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, v)| v)
    }
}

/// Whether `installed` is older than `available` (both SemVer).
pub fn is_newer(available: &str, installed: &str) -> bool {
    match (semver::Version::parse(available), semver::Version::parse(installed)) {
        (Ok(a), Ok(i)) => a > i,
        _ => false,
    }
}

pub fn parse(bytes: &[u8]) -> Result<Index, String> {
    let index: Index = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if index.schema_version != 1 {
        return Err(format!("unsupported registry version {}", index.schema_version));
    }
    Ok(index)
}

#[cfg_attr(test, allow(dead_code))] // tests never download the registry
fn cache_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    ember_settings::data_dir().map(|d| d.join("plugin-registry.json"))
}

/// Downloads the index (falling back to the last copy if offline). The
/// second value says whether it came from the cache.
#[cfg_attr(test, allow(dead_code))] // tests never download the registry
pub fn fetch() -> Result<(Index, bool), String> {
    use ember_updater::http::Http as _;
    let http = ember_updater::http::UreqHttp::new(concat!("Ember Code/", env!("CARGO_PKG_VERSION")));
    let fresh = http
        .get(REGISTRY_URL, &[])
        .map_err(|e| e.to_string())
        .and_then(|r| if r.status == 200 { Ok(r) } else { Err(format!("HTTP {}", r.status)) })
        .and_then(|r| ember_updater::http::read_limited(r.body, MAX_INDEX_BYTES).map_err(|e| e.to_string()));
    match fresh {
        Ok(bytes) => {
            let index = parse(&bytes)?;
            if let Some(path) = cache_path() {
                let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
                let _ = std::fs::write(path, &bytes);
            }
            Ok((index, false))
        }
        Err(e) => match cache_path().and_then(|p| std::fs::read(p).ok()) {
            Some(bytes) => parse(&bytes).map(|i| (i, true)),
            None => Err(e),
        },
    }
}

/// Checks a downloaded package against its registry entry. The flag says
/// whether a pinned official key signed it.
pub fn verify_package(v: &Version, bytes: &[u8]) -> Result<bool, String> {
    if bytes.len() as u64 != v.size {
        return Err(format!("expected {} bytes, got {}", v.size, bytes.len()));
    }
    if ember_plugin_host::package::sha256_hex(bytes) != v.sha256 {
        return Err("the package doesn't match the registry's SHA-256".into());
    }
    let keys = ember_plugin_host::official_keys();
    let Some(signature) = &v.signature else { return Ok(false) };
    // Until official keys are pinned in the app there is nothing to check against.
    if keys.is_empty() {
        return Ok(false);
    }
    use base64::Engine as _;
    let raw =
        base64::engine::general_purpose::STANDARD.decode(signature).map_err(|_| "malformed signature".to_string())?;
    let sig = ed25519_dalek::Signature::from_slice(&raw).map_err(|_| "malformed signature".to_string())?;
    if ember_plugin_host::package::verify(&v.sha256, &sig, &keys) {
        Ok(true)
    } else {
        Err("the package signature is not valid".into())
    }
}

/// Downloads and verifies a registry package.
pub fn download(v: &Version) -> Result<(Vec<u8>, bool), String> {
    use ember_updater::http::Http as _;
    if !v.download_url.starts_with(DOWNLOAD_PREFIX) {
        return Err(format!("refusing a download outside {DOWNLOAD_PREFIX}"));
    }
    let http = ember_updater::http::UreqHttp::new(concat!("Ember Code/", env!("CARGO_PKG_VERSION")));
    let resp = http.get(&v.download_url, &[]).map_err(|e| e.to_string())?;
    if resp.status != 200 {
        return Err(format!("HTTP {}", resp.status));
    }
    let bytes = ember_updater::http::read_limited(resp.body, v.size.min(ember_plugin_host::package::MAX_PACKAGE_BYTES))
        .map_err(|e| e.to_string())?;
    let signed = verify_package(v, &bytes)?;
    Ok((bytes, signed))
}

#[cfg(test)]
pub(crate) fn sample_index() -> Index {
    parse(
        br#"{"schema_version": 1, "signing_keys": [], "plugins": [{
            "id": "ember.word-count", "name": "Word Count", "publisher": "ember",
            "description": "Words in the status bar.", "categories": ["utilities"], "trust": "official",
            "versions": [
                {"version": "0.1.0", "engines": {}, "download_url": "https://github.com/Domin-Studio/x/0.1.0.ember-plugin",
                 "sha256": "00", "size": 1, "published_at": "2026-01-01T00:00:00Z", "permissions": ["ui.statusbar"]},
                {"version": "0.3.0", "engines": {}, "download_url": "https://github.com/Domin-Studio/x/0.3.0.ember-plugin",
                 "sha256": "00", "size": 1, "published_at": "2026-03-01T00:00:00Z", "permissions": [], "yanked": true},
                {"version": "0.2.0", "engines": {}, "download_url": "https://github.com/Domin-Studio/x/0.2.0.ember-plugin",
                 "sha256": "00", "size": 1, "published_at": "2026-02-01T00:00:00Z", "permissions": ["ui.statusbar", "workspace.read"]}
            ]}]}"#,
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_unyanked_version() {
        let index = sample_index();
        assert_eq!(index.plugins[0].latest().unwrap().version, "0.2.0", "0.3.0 is yanked");
        assert!(is_newer("0.2.0", "0.1.0") && !is_newer("0.1.0", "0.1.0") && !is_newer("x", "0.1.0"));
        assert!(parse(br#"{"schema_version": 2, "plugins": []}"#).is_err());
        assert_eq!(parse(br#"{"schema_version": 1, "plugins": []}"#).unwrap().plugins.len(), 0);
    }

    #[test]
    fn packages_must_match_the_registry() {
        let bytes = b"package bytes".to_vec();
        let mut v = sample_index().plugins[0].versions[0].clone();
        v.size = bytes.len() as u64;
        v.sha256 = ember_plugin_host::package::sha256_hex(&bytes);
        assert_eq!(verify_package(&v, &bytes), Ok(false), "valid, but no official signature");
        assert!(verify_package(&v, b"package bytez").is_err(), "different content");
        v.size += 1;
        assert!(verify_package(&v, &bytes).is_err(), "different size");
        v.size -= 1;
        v.signature = Some("AAAA".into());
        if ember_plugin_host::official_keys().is_empty() {
            assert_eq!(verify_package(&v, &bytes), Ok(false), "no pinned keys yet: can't be checked");
        } else {
            assert!(verify_package(&v, &bytes).is_err(), "a bad signature is refused");
        }
        let mut outside = v.clone();
        outside.download_url = "https://example.com/x.ember-plugin".into();
        assert!(download(&outside).unwrap_err().contains("refusing"));
    }
}
