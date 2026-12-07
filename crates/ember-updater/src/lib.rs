//! In-app updates from GitHub Releases (see `ARCHITECTURE.md` → *In-app updates*).
//!
//! 1. [`check`]: list releases on `Domin-Studio/Ember-Code`, pick the newest one
//!    allowed by the user's channel, download its `update-manifest.json` and
//!    verify the ed25519 signature against the key(s) compiled into the app.
//! 2. [`download`]: fetch the package for this platform (resumable) and verify
//!    its SHA-256 and size against the signed manifest.
//! 3. [`install`]: swap the executable, restart, and roll back automatically if
//!    the new version doesn't start.
//!
//! Nothing here touches the UI; `ember-ui` drives it on a background thread.

pub mod check;
pub mod download;
mod error;
mod hex;
pub mod http;
pub mod install;
pub mod manifest;

pub use check::{CheckResult, Offer};
pub use error::{Result, UpdateError};
pub use install::{Installer, Notice, Startup};

use ed25519_dalek::VerifyingKey;
use semver::Version;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub const REPOSITORY: &str = "Domin-Studio/Ember-Code";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Only full releases.
    Stable,
    /// Pre-releases too.
    Preview,
}

/// The version of the running app.
pub fn current_version() -> Version {
    env!("CARGO_PKG_VERSION").parse().expect("CARGO_PKG_VERSION is SemVer")
}

/// The manifest key for this build's platform, if updates are published for it.
pub fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("windows-x86_64"),
        ("windows", "aarch64") => Some("windows-aarch64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("macos", "x86_64") => Some("macos-x86_64"),
        ("macos", "aarch64") => Some("macos-aarch64"),
        _ => None,
    }
}

/// True for binaries built by the release workflow (`EMBER_OFFICIAL_BUILD=1`
/// at compile time). Builds from source never replace themselves.
pub fn is_official_build() -> bool {
    matches!(option_env!("EMBER_OFFICIAL_BUILD"), Some("1"))
}

/// True when `exe` was installed by a system package (a Linux `.deb` puts it in
/// `/usr/bin`): the package manager updates it, never Ember Code itself.
pub fn installed_by_package_manager(exe: &Path) -> bool {
    cfg!(target_os = "linux") && ["/usr/", "/opt/", "/snap/", "/app/"].iter().any(|p| exe.starts_with(p))
}

/// True when `exe` runs from inside a macOS app bundle (`….app/Contents/MacOS/`).
/// Replacing the binary there would break the bundle's signature, so a new
/// version comes as a new disk image instead.
pub fn inside_app_bundle(exe: &Path) -> bool {
    let parts: Vec<_> = exe.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    parts.windows(3).any(|w| w[0].ends_with(".app") && w[1] == "Contents" && w[2] == "MacOS")
}

/// Public keys allowed to sign update manifests (from `update-key.pub`).
pub fn embedded_keys() -> Vec<VerifyingKey> {
    parse_keys(include_str!(concat!(env!("OUT_DIR"), "/update_keys.txt")))
}

pub fn parse_keys(text: &str) -> Vec<VerifyingKey> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(hex::decode)
        .filter_map(|b| <[u8; 32]>::try_from(b).ok())
        .filter_map(|b| VerifyingKey::from_bytes(&b).ok())
        .collect()
}

/// Everything the UI needs, bundled.
pub struct Updater {
    http: http::UreqHttp,
    keys: Vec<VerifyingKey>,
    data_dir: PathBuf,
    current: Version,
}

impl Updater {
    pub fn new(data_dir: PathBuf) -> Self {
        let current = current_version();
        let ua = format!("Ember-Code/{current} (+https://github.com/{REPOSITORY})");
        Self { http: http::UreqHttp::new(&ua), keys: embedded_keys(), data_dir, current }
    }

    /// Why this build can't update itself, if it can't.
    pub fn disabled_reason(&self) -> Option<&'static str> {
        if !is_official_build() {
            Some("this is not an official release build")
        } else if self.keys.is_empty() {
            Some("no update signing key is embedded")
        } else if platform().is_none() {
            Some("no updates are published for this platform")
        } else if std::env::current_exe().is_ok_and(|exe| installed_by_package_manager(&exe)) {
            Some("it was installed by the system's package manager; update it there")
        } else if cfg!(target_os = "macos") && std::env::current_exe().is_ok_and(|exe| inside_app_bundle(&exe)) {
            Some("macOS apps are updated by installing the newer disk image from the Releases page")
        } else {
            None
        }
    }

    pub fn current(&self) -> &Version {
        &self.current
    }

    pub fn check(&self, channel: Channel) -> Result<CheckResult> {
        if let Some(reason) = self.disabled_reason() {
            return Err(UpdateError::Disabled(reason));
        }
        check::Checker {
            http: &self.http,
            api_url: format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=20"),
            keys: &self.keys,
            platform: platform().expect("checked by disabled_reason"),
            current: self.current.clone(),
            cache: Some(self.data_dir.join("updates").join("releases-cache.json")),
        }
        .check(channel)
    }

    pub fn download(&self, offer: &Offer, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf> {
        let dir = self.data_dir.join("updates").join(offer.version.to_string());
        download::download(&self.http, offer, &dir, cancel, progress)
    }

    pub fn installer(&self) -> Result<Installer> {
        let exe = std::env::current_exe().map_err(UpdateError::io("locate", "the running executable"))?;
        Ok(Installer::new(&self.data_dir, exe))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_file_parsing_skips_comments_and_garbage() {
        let k = manifest::tests::key(3).verifying_key();
        let text = format!("# Ember Code release key\n\n{}\nnot-hex\n{}\n", hex::encode(k.as_bytes()), "ab".repeat(16));
        assert_eq!(parse_keys(&text), vec![k]);
    }

    #[test]
    fn package_installs_are_left_to_the_package_manager() {
        let linux = cfg!(target_os = "linux");
        assert_eq!(installed_by_package_manager(Path::new("/usr/bin/ember")), linux);
        assert_eq!(installed_by_package_manager(Path::new("/opt/ember-code/ember")), linux);
        assert!(!installed_by_package_manager(Path::new("/home/me/.local/bin/ember")));
        assert!(!installed_by_package_manager(Path::new("/usr-local-ish/ember")));
    }

    #[test]
    fn mac_app_bundles_are_recognised() {
        assert!(inside_app_bundle(Path::new("/Applications/Ember Code.app/Contents/MacOS/ember")));
        assert!(!inside_app_bundle(Path::new("/Applications/Ember Code.app/Contents/Resources/ember")));
        assert!(!inside_app_bundle(Path::new("/Users/me/bin/ember")));
        assert!(!inside_app_bundle(Path::new("/Users/me/app/Contents/MacOS/ember")));
    }

    #[test]
    fn platform_is_known_for_ci_targets() {
        if cfg!(any(target_os = "windows", target_os = "linux")) && cfg!(target_arch = "x86_64") {
            assert!(platform().is_some());
        }
    }
}
