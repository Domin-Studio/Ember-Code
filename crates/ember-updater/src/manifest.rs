//! The signed `update-manifest.json` attached to every release.
//!
//! The manifest, not GitHub's release metadata, is the source of truth for
//! the version and for every file's SHA-256. Its ed25519 signature is checked
//! against the public key(s) compiled into the app, so a compromised release
//! page or download host cannot make Ember Code install anything else.

use crate::{Result, UpdateError, hex};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MANIFEST_NAME: &str = "update-manifest.json";
pub const SIGNATURE_NAME: &str = "update-manifest.json.sig";
pub const PRODUCT: &str = "ember-code";
/// Largest package we will ever download (sanity bound, not a quota).
pub const MAX_PACKAGE_SIZE: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub product: String,
    pub version: Version,
    /// Oldest version that may update to this one in-app. Older installs are
    /// told to download the release manually.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_from_version: Option<Version>,
    /// Platform key (see [`crate::platform`]) → package.
    pub assets: BTreeMap<String, Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    /// File name of the release asset (also the name it is staged under).
    pub name: String,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
    pub size: u64,
}

impl Manifest {
    pub fn validate(&self) -> Result<()> {
        if self.schema != 1 {
            return Err(UpdateError::Invalid(format!("unsupported manifest schema {}", self.schema)));
        }
        if self.product != PRODUCT {
            return Err(UpdateError::Invalid(format!("manifest is for '{}', not {PRODUCT}", self.product)));
        }
        for (platform, asset) in &self.assets {
            let ok_name = !asset.name.is_empty()
                && asset.name.len() <= 128
                && !asset.name.starts_with('.')
                && asset.name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
            if !ok_name {
                return Err(UpdateError::Invalid(format!("unsafe asset name for {platform}: {:?}", asset.name)));
            }
            if asset.sha256.len() != 64 || !asset.sha256.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
                return Err(UpdateError::Invalid(format!("bad sha256 for {platform}")));
            }
            if asset.size == 0 || asset.size > MAX_PACKAGE_SIZE {
                return Err(UpdateError::Invalid(format!("bad size for {platform}")));
            }
        }
        Ok(())
    }
}

/// Signs the exact manifest bytes; the result is the hex text of the `.sig` file.
pub fn sign(manifest_bytes: &[u8], key: &SigningKey) -> String {
    hex::encode(&key.sign(manifest_bytes).to_bytes())
}

/// Verifies `signature` (hex) over the exact `manifest_bytes` with any of `keys`,
/// then parses and validates the manifest.
pub fn verify(manifest_bytes: &[u8], signature: &str, keys: &[VerifyingKey], label: &str) -> Result<Manifest> {
    let bad = || UpdateError::BadSignature(label.to_string());
    let sig: [u8; 64] = hex::decode(signature.trim()).and_then(|v| v.try_into().ok()).ok_or_else(bad)?;
    let sig = Signature::from_bytes(&sig);
    if !keys.iter().any(|k| k.verify_strict(manifest_bytes, &sig).is_ok()) {
        return Err(bad());
    }
    let manifest: Manifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| UpdateError::Invalid(format!("{label}: manifest is not valid JSON: {e}")))?;
    manifest.validate()?;
    Ok(manifest)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    pub fn sample(version: &str) -> Manifest {
        let mut assets = BTreeMap::new();
        assets.insert(
            "windows-x86_64".into(),
            Asset { name: "ember-windows-x86_64.exe".into(), sha256: "ab".repeat(32), size: 10 },
        );
        Manifest {
            schema: 1,
            product: PRODUCT.into(),
            version: version.parse().unwrap(),
            min_from_version: None,
            assets,
        }
    }

    #[test]
    fn signed_manifest_verifies_and_tampering_fails() {
        let k = key(7);
        let bytes = serde_json::to_vec_pretty(&sample("0.2.0")).unwrap();
        let sig = sign(&bytes, &k);
        assert_eq!(verify(&bytes, &sig, &[k.verifying_key()], "v0.2.0").unwrap().version.to_string(), "0.2.0");

        // One changed byte (e.g. a swapped checksum) breaks the signature.
        let mut tampered = bytes.clone();
        let pos = tampered.iter().position(|&b| b == b'a').unwrap();
        tampered[pos] = b'c';
        assert!(matches!(verify(&tampered, &sig, &[k.verifying_key()], "x"), Err(UpdateError::BadSignature(_))));
        // Signed by someone else.
        assert!(matches!(
            verify(&bytes, &sign(&bytes, &key(8)), &[k.verifying_key()], "x"),
            Err(UpdateError::BadSignature(_))
        ));
        // Garbage signature text.
        assert!(matches!(verify(&bytes, "zz", &[k.verifying_key()], "x"), Err(UpdateError::BadSignature(_))));
        // No keys at all never verifies.
        assert!(verify(&bytes, &sig, &[], "x").is_err());
    }

    #[test]
    fn validation_rejects_path_traversal_and_bad_hashes() {
        let mut m = sample("0.2.0");
        m.assets.get_mut("windows-x86_64").unwrap().name = "../../evil.exe".into();
        assert!(m.validate().is_err());
        let mut m = sample("0.2.0");
        m.assets.get_mut("windows-x86_64").unwrap().sha256 = "AB".repeat(32);
        assert!(m.validate().is_err());
        let mut m = sample("0.2.0");
        m.product = "something-else".into();
        assert!(m.validate().is_err());
        assert!(sample("0.2.0").validate().is_ok());
    }
}
