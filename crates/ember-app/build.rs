//! Windows: puts the app icon (resource 1, which GPUI uses for the window and
//! the taskbar) and version information into `ember.exe`.

fn main() {
    let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/icons/ember.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    // "0.2.0-beta.1" -> 0,2,0,0 for the numeric fields; the text keeps the suffix.
    let mut numbers: Vec<u16> = version.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect();
    numbers.resize(4, 0);
    let numeric = numbers.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    let icon = icon.canonicalize().expect("packaging/icons/ember.ico exists");
    // rc.exe wants backslashes escaped in string literals, and no \\?\ prefix.
    let icon = icon.display().to_string().trim_start_matches(r"\\?\").replace('\\', "\\\\");
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numeric}
PRODUCTVERSION {numeric}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Domin Studio"
      VALUE "FileDescription", "Ember Code"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "ember"
      VALUE "LegalCopyright", "MIT OR Apache-2.0"
      VALUE "OriginalFilename", "ember.exe"
      VALUE "ProductName", "Ember Code"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("ember.rc");
    std::fs::write(&out, rc).expect("write ember.rc");
    embed_resource::compile(&out, embed_resource::NONE).manifest_optional().expect("compile the icon resource");
}
