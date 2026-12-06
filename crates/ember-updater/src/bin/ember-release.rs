//! Release tooling for in-app updates. Not shipped to users.
//!
//! ```text
//! ember-release keygen <private-key-file>
//! ember-release manifest --version 0.2.0 [--min-from 0.1.0] --asset windows-x86_64=path/ember.exe ... --out update-manifest.json
//! ember-release sign <update-manifest.json>      (key from EMBER_UPDATE_SIGNING_KEY or --key-file <file>)
//! ember-release verify <update-manifest.json> [--sig <file>] [--pubkey <hex>]   (default: keys in update-key.pub)
//! ```

use ed25519_dalek::SigningKey;
use ember_updater::manifest::{self, Asset, Manifest, PRODUCT, SIGNATURE_NAME};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keygen") => keygen(&args[1..]),
        Some("manifest") => make_manifest(&args[1..]),
        Some("sign") => sign(&args[1..]),
        Some("verify") => verify(&args[1..]),
        _ => Err("usage: ember-release <keygen|manifest|sign|verify> … (see source header)".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type R = Result<(), String>;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex32(text: &str) -> Result<[u8; 32], String> {
    let t = text.trim();
    if t.len() != 64 {
        return Err("expected 64 hex characters".into());
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).map_err(|_| "invalid hex")?;
    }
    Ok(out)
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn keygen(args: &[String]) -> R {
    let path = PathBuf::from(args.first().ok_or("keygen needs the private key output path")?);
    if path.exists() {
        return Err(format!("{} already exists; refusing to overwrite a signing key", path.display()));
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("no OS randomness: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    std::fs::write(&path, format!("{}\n", hex(&seed))).map_err(|e| e.to_string())?;
    println!("Private key written to {} — keep it secret, back it up, never commit it.", path.display());
    println!("Store it as the GitHub Actions secret EMBER_UPDATE_SIGNING_KEY.");
    println!("Public key (add this line to crates/ember-updater/update-key.pub):");
    println!("{}", hex(key.verifying_key().as_bytes()));
    Ok(())
}

fn make_manifest(args: &[String]) -> R {
    let version = flag(args, "--version").ok_or("--version is required")?.parse().map_err(|e| format!("{e}"))?;
    let min_from_version = flag(args, "--min-from").map(str::parse).transpose().map_err(|e| format!("{e}"))?;
    let out = PathBuf::from(flag(args, "--out").ok_or("--out is required")?);
    let mut assets = BTreeMap::new();
    for pair in args.windows(2).filter(|w| w[0] == "--asset").map(|w| &w[1]) {
        let (platform, file) = pair.split_once('=').ok_or("--asset expects platform=path")?;
        let path = Path::new(file);
        let name = path.file_name().and_then(|n| n.to_str()).ok_or("bad asset file name")?.to_string();
        let size = std::fs::metadata(path).map_err(|e| format!("{file}: {e}"))?.len();
        let sha256 = ember_updater::download::sha256_file(path).map_err(|e| format!("{file}: {e}"))?;
        assets.insert(platform.to_string(), Asset { name, sha256, size });
    }
    if assets.is_empty() {
        return Err("at least one --asset is required".into());
    }
    let m = Manifest { schema: 1, product: PRODUCT.into(), version, min_from_version, assets };
    m.validate().map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())? + "\n";
    std::fs::write(&out, json).map_err(|e| e.to_string())?;
    println!("wrote {}", out.display());
    Ok(())
}

fn sign(args: &[String]) -> R {
    let manifest_path = PathBuf::from(args.first().ok_or("sign needs the manifest path")?);
    let secret = match flag(args, "--key-file") {
        Some(f) => std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?,
        None => {
            std::env::var("EMBER_UPDATE_SIGNING_KEY").map_err(|_| "set EMBER_UPDATE_SIGNING_KEY or pass --key-file")?
        }
    };
    let key = SigningKey::from_bytes(&unhex32(&secret).map_err(|e| format!("signing key: {e}"))?);
    let bytes = std::fs::read(&manifest_path).map_err(|e| e.to_string())?;
    let parsed: Manifest = serde_json::from_slice(&bytes).map_err(|e| format!("manifest: {e}"))?;
    parsed.validate().map_err(|e| e.to_string())?;
    let sig_path = manifest_path.with_file_name(SIGNATURE_NAME);
    std::fs::write(&sig_path, manifest::sign(&bytes, &key) + "\n").map_err(|e| e.to_string())?;
    println!("wrote {} (public key {})", sig_path.display(), hex(key.verifying_key().as_bytes()));
    Ok(())
}

fn verify(args: &[String]) -> R {
    let manifest_path = PathBuf::from(args.first().ok_or("verify needs the manifest path")?);
    let sig_path =
        flag(args, "--sig").map(PathBuf::from).unwrap_or_else(|| manifest_path.with_file_name(SIGNATURE_NAME));
    let keys = match flag(args, "--pubkey") {
        Some(hex_key) => ember_updater::parse_keys(hex_key),
        None => ember_updater::embedded_keys(),
    };
    if keys.is_empty() {
        return Err("no public key: pass --pubkey <hex> or add one to update-key.pub".into());
    }
    let bytes = std::fs::read(&manifest_path).map_err(|e| e.to_string())?;
    let sig = std::fs::read_to_string(&sig_path).map_err(|e| format!("{}: {e}", sig_path.display()))?;
    let m = manifest::verify(&bytes, &sig, &keys, &manifest_path.display().to_string()).map_err(|e| e.to_string())?;
    println!("OK: {} {} for {}", m.product, m.version, m.assets.keys().cloned().collect::<Vec<_>>().join(", "));
    Ok(())
}
