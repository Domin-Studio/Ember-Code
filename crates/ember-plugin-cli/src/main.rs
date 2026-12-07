//! `ember-plugin` — the plugin author's tool.
//!
//! ```text
//! ember-plugin new <publisher.name> [dir]   scaffold a Rust plugin
//! ember-plugin build [dir]                  cargo build for wasm32, copy to the entry .wasm
//! ember-plugin package [dir] [-o file]      check and pack <id>-<version>.ember-plugin
//! ember-plugin keygen <key-file>            make an ed25519 signing key (prints the public key)
//! ember-plugin sign <package> <key-file>    print the registry fields (sha256, size, signature)
//! ember-plugin verify <package> <signature> <public-key>
//! ember-plugin import-icons <vscode-extension-dir> <publisher.name> [out-dir] [--theme id]
//! ```

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use ember_plugin_host::package;
use std::path::{Path, PathBuf};
use std::process::Command;

mod import_icons;

const WIT: &str = include_str!("../../../sdk/wit/ember-plugin.wit");

const USAGE: &str = "ember-plugin - create, build, package and sign Ember Code plugins

  ember-plugin new <publisher.name> [dir]   scaffold a Rust plugin
  ember-plugin build [dir]                  build for wasm32 and copy to the entry .wasm
  ember-plugin package [dir] [-o file]      check it loads, then pack <id>-<version>.ember-plugin
  ember-plugin keygen <key-file>            create an ed25519 signing key (prints the public key)
  ember-plugin sign <package> <key-file>    print the registry fields (sha256, size, signature)
  ember-plugin verify <package> <signature> <public-key>
  ember-plugin import-icons <vscode-extension-dir> <publisher.name> [out-dir] [--theme id]
                                            convert a VS Code file icon theme into a plugin";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<()> {
    let arg = |i: usize| args.get(i).map(String::as_str);
    match arg(0) {
        Some("new") => {
            let id = arg(1).ok_or_else(|| anyhow!("usage: ember-plugin new <publisher.name> [dir]"))?;
            let dir = PathBuf::from(arg(2).unwrap_or_else(|| id.split('.').nth(1).unwrap_or(id)));
            new_plugin(id, &dir)?;
            println!("Created {}. Next: cd into it and run `ember-plugin build`.", dir.display());
        }
        Some("build") => {
            let wasm = build(Path::new(arg(1).unwrap_or(".")))?;
            println!("Built {}", wasm.display());
        }
        Some("package") => {
            let dir = Path::new(match arg(1) {
                Some(a) if a != "-o" => a,
                _ => ".",
            });
            let out = args.iter().position(|a| a == "-o").and_then(|i| args.get(i + 1)).map(PathBuf::from);
            let (path, sha, size) = package_dir(dir, out)?;
            println!("{}\nsha256 {sha}\nsize   {size} bytes", path.display());
        }
        Some("keygen") => {
            let file = arg(1).ok_or_else(|| anyhow!("usage: ember-plugin keygen <key-file>"))?;
            let public = keygen(Path::new(file))?;
            println!("Wrote the secret key to {file} — keep it private and out of Git.\npublic key {public}");
        }
        Some("sign") => {
            let (pkg, key) = (arg(1), arg(2));
            let (Some(pkg), Some(key)) = (pkg, key) else { bail!("usage: ember-plugin sign <package> <key-file>") };
            println!("{}", serde_json::to_string_pretty(&sign(Path::new(pkg), Path::new(key))?)?);
        }
        Some("verify") => {
            let (Some(pkg), Some(sig), Some(public)) = (arg(1), arg(2), arg(3)) else {
                bail!("usage: ember-plugin verify <package> <signature> <public-key>")
            };
            if verify(Path::new(pkg), sig, public)? {
                println!("valid signature");
            } else {
                bail!("the signature does not match this package and key");
            }
        }
        Some("import-icons") => {
            let usage =
                "usage: ember-plugin import-icons <vscode-extension-dir> <publisher.name> [out-dir] [--theme id]";
            let theme_at = args.iter().position(|a| a == "--theme");
            let theme = theme_at.and_then(|i| args.get(i + 1)).map(String::as_str);
            let positional: Vec<&str> = args
                .iter()
                .enumerate()
                .skip(1)
                .filter(|(i, _)| theme_at.is_none_or(|t| *i != t && *i != t + 1))
                .map(|(_, a)| a.as_str())
                .collect();
            let (Some(ext), Some(id)) = (positional.first(), positional.get(1)) else { bail!(usage) };
            let out = PathBuf::from(positional.get(2).copied().unwrap_or_else(|| id.split('.').nth(1).unwrap_or(id)));
            let r = import_icons::import(Path::new(ext), id, &out, theme)?;
            println!("Created {} with {} icons and {} name mappings.", out.display(), r.icons_copied, r.mappings);
            if r.skipped_icons > 0 {
                println!("Skipped {} mappings whose icon is a font glyph or not an SVG/PNG file.", r.skipped_icons);
            }
            if r.skipped_language_ids > 0 {
                println!("Skipped {} language-id mappings (Ember picks icons by file name).", r.skipped_language_ids);
            }
            if r.licence_copied {
                println!(
                    "The original licence is in LICENSE-ICONS. Check that it allows redistribution before publishing."
                );
            } else {
                println!("No licence file was found: check the icons' licence before publishing.");
            }
        }
        _ => println!("{USAGE}"),
    }
    Ok(())
}

/// Creates a plugin project in `dir` (which must not exist yet).
fn new_plugin(id: &str, dir: &Path) -> Result<()> {
    let (publisher, name) = id.split_once('.').ok_or_else(|| anyhow!("the id is publisher.name, e.g. acme.hello"))?;
    if dir.exists() {
        bail!("{} already exists", dir.display());
    }
    let title: String = name
        .split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ");
    std::fs::create_dir_all(dir.join("src"))?;
    std::fs::create_dir_all(dir.join("wit"))?;
    std::fs::write(dir.join("wit/ember-plugin.wit"), WIT)?;
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
publish = false

# Built on its own for wasm32-unknown-unknown.
[workspace]

[lib]
crate-type = ["cdylib"]

[dependencies]
wit-bindgen = "0.64"

[profile.release]
opt-level = "s"
lto = true
strip = true
"#
        ),
    )?;
    std::fs::write(
        dir.join("plugin.toml"),
        format!(
            r#"manifest_version = 1
id = "{id}"
name = "{title}"
version = "0.1.0"
description = "Describe what {title} does."
publisher = "{publisher}"
license = "MIT"
categories = ["utilities"]
entry = "plugin.wasm"
# Ask only for what the plugin needs; users see this list before it runs.
permissions = ["ui.commands"]

[engines]
ember = ">=0.1.0"
plugin_api = "{api}"
"#,
            api = ember_plugin_host::PLUGIN_API
        ),
    )?;
    std::fs::write(
        dir.join("src/lib.rs"),
        format!(
            r#"//! {title} — an Ember Code plugin. Build with `ember-plugin build`.

wit_bindgen::generate!({{
    world: "extension",
    path: "wit",
}});

use ember::plugin::host;
use exports::ember::plugin::plugin::{{Command, Guest}};

struct Plugin;

impl Guest for Plugin {{
    fn activate() -> Vec<Command> {{
        vec![Command {{ id: "hello".into(), title: "Say Hello".into() }}]
    }}

    fn run_command(id: String) -> Result<(), String> {{
        match id.as_str() {{
            "hello" => {{
                host::notify("Hello from {title}!", false);
                Ok(())
            }}
            other => Err(format!("unknown command {{other}}")),
        }}
    }}

    fn active_file_changed(_path: Option<String>) {{}}
}}

export!(Plugin);
"#
        ),
    )?;
    std::fs::write(dir.join(".gitignore"), "/target\n*.ember-plugin\n*.key\n")?;
    std::fs::write(dir.join("README.md"), format!("# {title}\n\nAn Ember Code plugin (`{id}`).\n"))?;
    Ok(())
}

/// Builds the plugin and copies the module to the manifest's entry path.
fn build(dir: &Path) -> Result<PathBuf> {
    let manifest = read_manifest(dir)?;
    let entry = manifest.entry.clone().ok_or_else(|| anyhow!("plugin.toml has no `entry`"))?;
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    // Cargo reports where it wrote the module, wherever the target directory is
    // (CARGO_TARGET_DIR, a workspace, .cargo/config.toml).
    let output = Command::new(cargo)
        .current_dir(dir)
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--message-format=json-render-diagnostics"])
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("couldn't run cargo")?;
    if !output.status.success() {
        bail!("cargo build failed (is the target installed? `rustup target add wasm32-unknown-unknown`)");
    }
    let built = wasm_artifact(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| anyhow!("cargo built no .wasm; is `crate-type = [\"cdylib\"]` set in Cargo.toml?"))?;
    let dest = dir.join(&entry);
    std::fs::copy(&built, &dest).with_context(|| format!("missing {}", built.display()))?;
    Ok(dest)
}

/// The last `.wasm` file in cargo's JSON build messages (the plugin's cdylib).
fn wasm_artifact(messages: &str) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact")
        .flat_map(|m| m["filenames"].as_array().cloned().unwrap_or_default())
        .filter_map(|f| f.as_str().map(PathBuf::from))
        .rfind(|f| f.extension().is_some_and(|e| e == "wasm"))
}

fn read_manifest(dir: &Path) -> Result<ember_plugin_host::Manifest> {
    let text = std::fs::read_to_string(dir.join("plugin.toml")).context("no plugin.toml here")?;
    ember_plugin_host::Manifest::parse(&text).map_err(|e| anyhow!(e))
}

/// Checks the plugin loads, then writes the package. Returns (path, sha256, size).
fn package_dir(dir: &Path, out: Option<PathBuf>) -> Result<(PathBuf, String, usize)> {
    let manifest = read_manifest(dir)?;
    if let Some(entry) = &manifest.entry {
        let wasm =
            std::fs::read(dir.join(entry)).with_context(|| format!("missing {entry}; run `ember-plugin build`"))?;
        ember_plugin_host::Host::new()?.check(&wasm).context("the .wasm isn't a valid Ember Code plugin")?;
    }
    let (manifest, bytes) = package::pack(dir)?;
    let path = out.unwrap_or_else(|| dir.join(format!("{}-{}.ember-plugin", manifest.id, manifest.version)));
    std::fs::write(&path, &bytes)?;
    Ok((path, package::sha256_hex(&bytes), bytes.len()))
}

/// Writes a new secret key (base64) and returns the public key (base64).
fn keygen(file: &Path) -> Result<String> {
    if file.exists() {
        bail!("{} already exists; not overwriting a key", file.display());
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow!("no randomness: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    std::fs::write(file, B64.encode(key.to_bytes()))?;
    Ok(B64.encode(key.verifying_key().to_bytes()))
}

fn load_key(file: &Path) -> Result<SigningKey> {
    let bytes = B64.decode(std::fs::read_to_string(file)?.trim()).context("the key file isn't base64")?;
    let seed: [u8; 32] = bytes.try_into().map_err(|_| anyhow!("the key file has the wrong length"))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// The registry fields for a package signed with `key_file`.
fn sign(pkg: &Path, key_file: &Path) -> Result<serde_json::Value> {
    let bytes = std::fs::read(pkg)?;
    package::unpack(&bytes).context("not a valid package")?;
    let key = load_key(key_file)?;
    let sha = package::sha256_hex(&bytes);
    let sig = package::sign(&sha, &key);
    Ok(serde_json::json!({
        "sha256": sha,
        "size": bytes.len(),
        "signature": B64.encode(sig.to_bytes()),
        "signing_key": B64.encode(key.verifying_key().to_bytes()),
    }))
}

fn verify(pkg: &Path, signature: &str, public: &str) -> Result<bool> {
    let sha = package::sha256_hex(&std::fs::read(pkg)?);
    let sig: [u8; 64] = B64.decode(signature)?.try_into().map_err(|_| anyhow!("bad signature length"))?;
    let key: [u8; 32] = B64.decode(public)?.try_into().map_err(|_| anyhow!("bad public key length"))?;
    let key = VerifyingKey::from_bytes(&key)?;
    Ok(package::verify(&sha, &Signature::from_bytes(&sig), &[key]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffold_has_a_valid_manifest_and_sources() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("hello");
        new_plugin("acme.hello-world", &target).unwrap();
        let m = read_manifest(&target).unwrap();
        assert_eq!((m.id.as_str(), m.name.as_str()), ("acme.hello-world", "Hello World"));
        assert!(std::fs::read_to_string(target.join("src/lib.rs")).unwrap().contains("Hello from Hello World!"));
        assert!(target.join("wit/ember-plugin.wit").is_file());
        assert!(new_plugin("acme.hello-world", &target).is_err(), "never overwrites");
        assert!(new_plugin("no-dot", &dir.path().join("x")).is_err());
    }

    #[test]
    fn keys_sign_and_verify() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("signing.key");
        let public = keygen(&key).unwrap();
        assert!(keygen(&key).is_err(), "never overwrites a key");
        // A package without a real plugin check: pack a folder by hand.
        let plugin = dir.path().join("p");
        std::fs::create_dir(&plugin).unwrap();
        std::fs::write(
            plugin.join("plugin.toml"),
            "manifest_version = 1\nid = \"a.b\"\nname = \"B\"\nversion = \"1.0.0\"\ndescription = \"d\"\npublisher = \"a\"\nlicense = \"MIT\"\nentry = \"plugin.wasm\"\n[engines]\nember = \">=0.1\"\nplugin_api = \"0.1\"\n",
        )
        .unwrap();
        std::fs::write(plugin.join("plugin.wasm"), b"x").unwrap();
        let (_, bytes) = package::pack(&plugin).unwrap();
        let pkg = dir.path().join("a.b-1.0.0.ember-plugin");
        std::fs::write(&pkg, &bytes).unwrap();
        let fields = sign(&pkg, &key).unwrap();
        assert_eq!(fields["sha256"], package::sha256_hex(&bytes));
        assert_eq!(fields["signing_key"], public);
        let sig = fields["signature"].as_str().unwrap();
        assert!(verify(&pkg, sig, &public).unwrap());
        std::fs::write(&pkg, b"tampered").unwrap();
        assert!(!verify(&pkg, sig, &public).unwrap());
    }

    #[test]
    fn finds_the_wasm_wherever_cargo_put_it() {
        let messages = concat!(
            r#"{"reason":"compiler-artifact","filenames":["D:/t/release/deps/libwit_bindgen.rlib"]}"#,
            "
",
            r#"{"reason":"compiler-artifact","filenames":["D:/shared/wasm32-unknown-unknown/release/my_plugin.wasm"]}"#,
            "
",
            r#"{"reason":"build-finished","success":true}"#,
        );
        assert_eq!(
            wasm_artifact(messages),
            Some(PathBuf::from("D:/shared/wasm32-unknown-unknown/release/my_plugin.wasm"))
        );
        assert_eq!(wasm_artifact(r#"{"reason":"build-finished","success":true}"#), None);
    }

    #[test]
    fn packaging_checks_the_plugin_really_loads() {
        let dir = tempfile::tempdir().unwrap();
        new_plugin("acme.hello", &dir.path().join("hello")).unwrap();
        std::fs::write(dir.path().join("hello/plugin.wasm"), b"not wasm").unwrap();
        let err = package_dir(&dir.path().join("hello"), None).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("isn't a valid Ember Code plugin"), "{err}");
    }
}
