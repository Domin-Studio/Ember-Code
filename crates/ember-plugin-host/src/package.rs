//! `.ember-plugin` packages: a zip of `plugin.toml`, the entry `.wasm` and
//! optional extras (README, LICENSE, icon). Official packages are listed in
//! the registry with the SHA-256 of the package and an ed25519 signature
//! over that hash; sideloaded packages carry no signature.

use crate::manifest::Manifest;
use anyhow::{Context, Result, anyhow, bail};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

/// Packages bigger than this (packed or unpacked) are refused.
pub const MAX_PACKAGE_BYTES: u64 = 64 << 20;
/// Enough for an icon theme.
const MAX_FILES: usize = 1024;
/// Files other than the manifest and entry that go into a package if present.
const EXTRAS: &[&str] = &["README.md", "LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "CHANGELOG.md", "icon.png"];

/// The files of an unpacked package (names are plain relative paths).
pub struct Contents {
    pub manifest: Manifest,
    pub manifest_text: String,
    pub files: Vec<(String, Vec<u8>)>,
}

/// Packs the plugin in `dir` (its `plugin.toml`, entry and extras).
pub fn pack(dir: &Path) -> Result<(Manifest, Vec<u8>)> {
    let text = std::fs::read_to_string(dir.join("plugin.toml")).context("no plugin.toml in that folder")?;
    let manifest = Manifest::parse(&text).map_err(|e| anyhow!(e))?;
    // Plugins that only bring language servers or formatters have no entry.
    let mut names = vec!["plugin.toml".to_string()];
    names.extend(manifest.entry.clone());
    if let Some(theme) = &manifest.icon_theme {
        names.extend(theme.files().into_iter().map(str::to_string));
    }
    for s in &manifest.snippets {
        if !names.contains(&s.path) {
            names.push(s.path.clone());
        }
    }
    names.extend(EXTRAS.iter().filter(|n| dir.join(n).is_file()).map(|n| n.to_string()));
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for name in names {
        let bytes = std::fs::read(dir.join(&name)).with_context(|| format!("missing {name}"))?;
        zip.start_file(name.as_str(), options)?;
        zip.write_all(&bytes)?;
    }
    let bytes = zip.finish()?.into_inner();
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        bail!("the package is larger than {} MB", MAX_PACKAGE_BYTES >> 20);
    }
    Ok((manifest, bytes))
}

/// Reads a package, refusing unsafe paths, too many files or too much data.
pub fn unpack(bytes: &[u8]) -> Result<Contents> {
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        bail!("the package is larger than {} MB", MAX_PACKAGE_BYTES >> 20);
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("not a .ember-plugin package")?;
    if archive.len() > MAX_FILES {
        bail!("the package has more than {MAX_FILES} files");
    }
    let mut files = Vec::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut f = archive.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name()?.replace('\\', "/");
        let safe = !name.is_empty()
            && !name.starts_with('/')
            && !name.contains(':')
            && name.split('/').all(|part| !part.is_empty() && part != "..");
        if !safe {
            bail!("unsafe path in package: {name}");
        }
        let mut data = Vec::new();
        f.by_ref().take(MAX_PACKAGE_BYTES + 1).read_to_end(&mut data)?;
        total += data.len() as u64;
        if total > MAX_PACKAGE_BYTES {
            bail!("the package unpacks to more than {} MB", MAX_PACKAGE_BYTES >> 20);
        }
        files.push((name, data));
    }
    let text = files
        .iter()
        .find(|(n, _)| n == "plugin.toml")
        .map(|(_, b)| String::from_utf8_lossy(b).into_owned())
        .ok_or_else(|| anyhow!("the package has no plugin.toml"))?;
    let manifest = Manifest::parse(&text).map_err(|e| anyhow!(e))?;
    if let Some(entry) = &manifest.entry
        && !files.iter().any(|(n, _)| n == entry)
    {
        bail!("the package is missing its entry {entry}");
    }
    Ok(Contents { manifest, manifest_text: text, files })
}

/// Writes unpacked contents to `plugins_dir/<id>`, replacing an older copy.
pub fn write_installed(contents: &Contents, plugins_dir: &Path) -> Result<PathBuf> {
    let dest = plugins_dir.join(&contents.manifest.id);
    if dest.exists() {
        std::fs::remove_dir_all(&dest).with_context(|| format!("couldn't replace {}", dest.display()))?;
    }
    for (name, data) in &contents.files {
        let path = dest.join(name);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, data)?;
    }
    Ok(dest)
}

/// Lower-case hex SHA-256 of a package.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Signs a package's SHA-256 (as its hex text, which is what the registry lists).
pub fn sign(sha256: &str, key: &SigningKey) -> Signature {
    key.sign(sha256.as_bytes())
}

/// Whether one of `keys` signed this package hash.
pub fn verify(sha256: &str, signature: &Signature, keys: &[VerifyingKey]) -> bool {
    keys.iter().any(|k| k.verify(sha256.as_bytes(), signature).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"manifest_version = 1
id = "test.hello"
name = "Hello"
version = "1.0.0"
description = "d"
publisher = "test"
license = "MIT"
entry = "plugin.wasm"

[engines]
ember = ">=0.1.0"
plugin_api = "0.1"
"#;

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plugin.toml"), MANIFEST).unwrap();
        std::fs::write(dir.path().join("plugin.wasm"), b"\0asm fake").unwrap();
        std::fs::write(dir.path().join("README.md"), "# Hello").unwrap();
        std::fs::write(dir.path().join("secret.env"), "TOKEN=x").unwrap();
        dir
    }

    #[test]
    fn pack_unpack_install() {
        let src = folder();
        let (manifest, bytes) = pack(src.path()).unwrap();
        assert_eq!(manifest.id, "test.hello");
        let contents = unpack(&bytes).unwrap();
        let names: Vec<&str> = contents.files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["plugin.toml", "plugin.wasm", "README.md"], "only the manifest, entry and known extras");
        let plugins = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(plugins.path().join("test.hello/old")).unwrap();
        let dest = write_installed(&contents, plugins.path()).unwrap();
        assert_eq!(std::fs::read(dest.join("plugin.wasm")).unwrap(), b"\0asm fake");
        assert!(!dest.join("old").exists(), "an older copy is replaced");
    }

    #[test]
    fn snippet_files_are_packed() {
        let src = folder();
        let manifest = format!("{MANIFEST}\n[[snippets]]\nlanguages = [\"javascript\"]\npath = \"snippets/js.json\"\n");
        std::fs::write(src.path().join("plugin.toml"), manifest).unwrap();
        std::fs::create_dir(src.path().join("snippets")).unwrap();
        std::fs::write(src.path().join("snippets/js.json"), "{}").unwrap();
        let (_, bytes) = pack(src.path()).unwrap();
        let contents = unpack(&bytes).unwrap();
        let names: Vec<&str> = contents.files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["plugin.toml", "plugin.wasm", "snippets/js.json", "README.md"]);
    }

    #[test]
    fn unsafe_or_broken_packages_are_refused() {
        let zip_with = |name: &str| {
            let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file("plugin.toml", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(MANIFEST.as_bytes()).unwrap();
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"x").unwrap();
            zip.finish().unwrap().into_inner()
        };
        for evil in ["../evil.dll", "/etc/passwd", "C:/x.wasm", "a/../../b"] {
            let err = unpack(&zip_with(evil)).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(err.contains("unsafe path"), "{evil}: {err}");
        }
        let err = unpack(&zip_with("other.wasm")).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("missing its entry"), "{err}");
        assert!(unpack(b"not a zip").is_err());
    }

    #[test]
    fn signatures() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let other = SigningKey::from_bytes(&[8u8; 32]);
        let hash = sha256_hex(b"package bytes");
        assert_eq!(hash.len(), 64);
        let sig = sign(&hash, &key);
        assert!(verify(&hash, &sig, &[other.verifying_key(), key.verifying_key()]));
        assert!(!verify(&hash, &sig, &[other.verifying_key()]), "wrong key");
        assert!(!verify(&sha256_hex(b"tampered"), &sig, &[key.verifying_key()]), "different package");
    }

    #[test]
    fn a_plugin_without_code_packs_and_unpacks() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = "manifest_version = 1
id = \"acme.fmt\"
name = \"Fmt\"
version = \"1.0.0\"
description = \"d\"
publisher = \"acme\"
license = \"MIT\"
permissions = [\"process:fmt\"]
[engines]
ember = \">=0.1\"
plugin_api = \"0.2\"
[[formatters]]
name = \"Fmt\"
command = \"fmt\"
languages = [\"css\"]
";
        std::fs::write(dir.path().join("plugin.toml"), manifest).unwrap();
        std::fs::write(dir.path().join("README.md"), "hi").unwrap();
        let (m, bytes) = pack(dir.path()).unwrap();
        assert_eq!(m.formatters.len(), 1);
        let contents = unpack(&bytes).unwrap();
        let names: Vec<&str> = contents.files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["plugin.toml", "README.md"]);
    }
}
