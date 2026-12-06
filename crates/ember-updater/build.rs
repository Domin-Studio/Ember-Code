//! Embeds the update-signing public key(s) from `update-key.pub`, if present.
//!
//! The file holds public keys only (one hex-encoded ed25519 key per line, `#`
//! comments allowed). Without it the build still works, but in-app updates
//! are disabled because nothing could be verified.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let key_file = manifest_dir.join("update-key.pub");
    println!("cargo:rerun-if-changed={}", key_file.display());
    println!("cargo:rerun-if-env-changed=EMBER_OFFICIAL_BUILD");
    let keys = std::fs::read_to_string(&key_file).unwrap_or_default();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("update_keys.txt");
    std::fs::write(out, keys).expect("write OUT_DIR/update_keys.txt");
}
