//! Loads real plugins built from source for wasm32-unknown-unknown.

use super::*;
use std::sync::OnceLock;

/// Builds a plugin crate once per test run and returns its `.wasm`.
fn build(dir: &str, artifact: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target_dir = root.join("../../target/plugin-fixtures");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = std::process::Command::new(cargo)
        .args(["build", "--release", "-q", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(root.join(dir).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir)
        .status()
        .expect("run cargo");
    assert!(status.success(), "building {dir} failed (is `rustup target add wasm32-unknown-unknown` done?)");
    std::fs::read(target_dir.join("wasm32-unknown-unknown/release").join(artifact)).unwrap()
}

fn word_count() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| build("../../sdk/examples/word-count", "word_count.wasm"))
}

fn integrations() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| build("tests/fixtures/integrations", "integrations_plugin.wasm"))
}

fn spin() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| build("tests/fixtures/spin", "spin_plugin.wasm"))
}

fn manifest(perms: &[&str]) -> Manifest {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/examples/word-count/plugin.toml"),
    )
    .unwrap();
    let mut m = Manifest::parse(&text).unwrap();
    m.permissions = perms.iter().map(|s| s.to_string()).collect();
    m
}

fn grant(perms: &[&str]) -> HashSet<String> {
    perms.iter().map(|s| s.to_string()).collect()
}

fn notices(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Notice { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn word_count_plugin_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "one two three\nfour\n").unwrap();
    let all = ["workspace.read", "ui.statusbar", "ui.commands"];
    let host = Host::new().unwrap();
    let mut p = host
        .load(manifest(&all), word_count(), grant(&all), Some(dir.path().to_path_buf()), Default::default())
        .unwrap();

    let effects = p.activate().unwrap();
    assert_eq!(p.commands, [("count".to_string(), "Count Words in Active File".to_string())]);
    assert!(effects.contains(&Effect::Log("word-count activated".into())));

    p.set_active_file(Some("a.txt".into())).unwrap();
    assert_eq!(p.status, "4 words");

    let effects = p.run_command("count").unwrap();
    assert_eq!(notices(&effects), ["a.txt: 4 words, 2 lines"]);

    let effects = p.run_command("nope").unwrap();
    assert_eq!(notices(&effects), ["Word Count: unknown command nope"]);
}

#[test]
fn permissions_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "secret words").unwrap();
    let host = Host::new().unwrap();
    // Nothing granted: no commands, no status, no file access.
    let mut p =
        host.load(manifest(&[]), word_count(), grant(&[]), Some(dir.path().to_path_buf()), Default::default()).unwrap();
    let effects = p.activate().unwrap();
    assert!(p.commands.is_empty(), "ui.commands not granted");
    assert!(
        effects.iter().any(|e| matches!(e, Effect::Log(l) if l.contains("ui.commands"))),
        "refusal comes with activate"
    );
    let effects = p.set_active_file(Some("a.txt".into())).unwrap();
    assert!(!effects.iter().any(|e| matches!(e, Effect::Log(l) if l.contains("ui.commands"))), "and not again later");
    assert_eq!(p.status, "");
    assert!(effects.iter().any(|e| matches!(e, Effect::Log(l) if l.contains("workspace.read"))), "{effects:?}");
    let effects = p.run_command("count").unwrap();
    assert_eq!(notices(&effects), ["No file is open."], "active-file is hidden without workspace.read");
}

#[test]
fn plugins_cannot_read_outside_the_folder() {
    let outer = tempfile::tempdir().unwrap();
    std::fs::write(outer.path().join("outside.txt"), "private").unwrap();
    let ws = outer.path().join("ws");
    std::fs::create_dir(&ws).unwrap();
    let host = Host::new().unwrap();
    let mut p = host
        .load(manifest(&["workspace.read"]), spin(), grant(&["workspace.read"]), Some(ws), Default::default())
        .unwrap();
    p.activate().unwrap();
    let effects = p.run_command("escape").unwrap();
    assert_eq!(notices(&effects), ["Word Count: only paths inside the open folder are allowed"]);
}

#[test]
fn runaway_plugins_are_stopped() {
    let host = Host::new().unwrap();
    let mut p = host.load(manifest(&[]), spin(), grant(&[]), None, Default::default()).unwrap();
    p.activate().unwrap();
    let started = std::time::Instant::now();
    let err = p.run_command("spin").unwrap_err().to_string();
    assert!(err.contains("took too long"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
    let err = p.run_command("alloc").unwrap_err().to_string();
    assert!(err.contains("failed"), "allocating past the memory limit traps: {err}");
}

#[test]
fn install_discover_and_reject_garbage() {
    let src = tempfile::tempdir().unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/examples/word-count/plugin.toml"),
        src.path().join("plugin.toml"),
    )
    .unwrap();
    std::fs::write(src.path().join("plugin.wasm"), word_count()).unwrap();
    let plugins = tempfile::tempdir().unwrap();
    let host = Host::new().unwrap();
    let installed = install_from_folder(&host, src.path(), plugins.path()).unwrap();
    assert_eq!(installed.manifest.id, "ember.word-count");
    let found = discover(plugins.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].as_ref().unwrap().manifest.name, "Word Count");

    assert!(componentize(b"not wasm at all").is_err());
    // A valid but empty module: it becomes a component, yet isn't a plugin.
    let plain = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let err = host.check(&plain).unwrap_err().to_string();
    assert!(err.contains("isn't an Ember Code plugin"), "{err}");
    std::fs::write(src.path().join("plugin.wasm"), plain).unwrap();
    assert!(install_from_folder(&host, src.path(), plugins.path()).is_err());
    assert!(host.check(word_count()).is_ok());
}

#[test]
fn integrations_follow_permissions_and_config() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("my-project");
    std::fs::create_dir(&ws).unwrap();
    let host = Host::new().unwrap();
    let config: BTreeMap<String, String> = [("client_id".to_string(), "1234".to_string())].into();
    let all = ["ui.commands", "ipc:discord", "terminal.run", "workspace.read"];
    let mut m = manifest(&all);
    m.id = "test.integrations".into();
    let mut p = host.load(m.clone(), integrations(), grant(&all), Some(ws.clone()), config.clone()).unwrap();
    p.activate().unwrap();
    let effects = p.run_command("all").unwrap();
    assert!(effects.contains(&Effect::Log("config=1234 workspace=my-project".into())), "{effects:?}");
    let discord = |a: Option<(&str, &str)>| Effect::Discord {
        plugin: "test.integrations".into(),
        client_id: "1234".into(),
        activity: a.map(|(d, s)| (d.to_string(), s.to_string())),
    };
    assert!(effects.contains(&discord(Some(("Editing", "in my-project")))));
    assert!(effects.contains(&discord(None)), "cleared");
    assert!(effects.contains(&Effect::OpenTerminal {
        title: "Tool".into(),
        program: "tool".into(),
        args: vec!["--flag".into()]
    }));
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    assert!(effects.contains(&Effect::Log(format!("platform={os}"))), "{effects:?}");
    let found = |line| Found { path: "src/a.rs".into(), line, column: 3, text: "TODO: tidy".into() };
    assert!(effects.contains(&Effect::ShowLocations { title: "TODOs".into(), items: vec![found(4), found(9)] }));

    // Without the permissions nothing reaches Discord or a terminal.
    let few = ["ui.commands"];
    let mut p = host.load(m, integrations(), grant(&few), Some(ws), config).unwrap();
    p.activate().unwrap();
    let effects = p.run_command("all").unwrap();
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::Discord { .. } | Effect::OpenTerminal { .. } | Effect::ShowLocations { .. })),
        "{effects:?}"
    );
    assert!(effects.contains(&Effect::Log("config=1234 workspace=-".into())), "no workspace.read: no name");
    assert!(notices(&effects).iter().any(|n| n.contains("ipc:discord")), "the refusal reaches the plugin as an error");
}

fn language() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| build("tests/fixtures/language", "language_plugin.wasm"))
}

#[test]
fn plugins_answer_definition_and_hover() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("lib")).unwrap();
    std::fs::write(dir.path().join("lib/words.txt"), "intro\n  def apple here\n").unwrap();
    std::fs::write(dir.path().join("notes.md"), "def apple (not a .txt)\n").unwrap();
    let host = Host::new().unwrap();
    let perms = ["workspace.read"];
    let mut p = host
        .load(manifest(&perms), language(), grant(&perms), Some(dir.path().to_path_buf()), Default::default())
        .unwrap();
    p.activate().unwrap();
    assert_eq!(p.languages, ["plaintext"]);
    let (hover, _) = p.hover("a.txt", "eat an apple", 0, 9).unwrap();
    assert_eq!(hover.as_deref(), Some("the word apple"));
    let (defs, _) = p.definition("a.txt", "eat an apple", 0, 9).unwrap();
    assert_eq!(defs.len(), 1, "{defs:?}");
    let d = &defs[0];
    assert_eq!((d.path.as_str(), d.line, d.column, d.end_column), ("lib/words.txt", 1, 6, 11));

    // find-files needs workspace.read.
    let mut p =
        host.load(manifest(&[]), language(), grant(&[]), Some(dir.path().to_path_buf()), Default::default()).unwrap();
    p.activate().unwrap();
    assert!(p.definition("a.txt", "eat an apple", 0, 9).unwrap().0.is_empty());

    // Plugins without the language exports still load, and have no languages.
    let mut wc = host.load(manifest(&perms), word_count(), grant(&perms), None, Default::default()).unwrap();
    wc.activate().unwrap();
    assert!(wc.languages.is_empty());
    assert!(wc.hover("a", "b", 0, 0).is_err());
}

#[test]
fn find_files_matches_globs_and_skips_ignored_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for f in ["a.css", "src/b.scss", "src/c.ts", "node_modules/x.css", "build/d.css"] {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }
    std::fs::write(root.join(".gitignore"), "build/\n").unwrap();
    std::fs::create_dir(root.join(".git")).unwrap(); // so .gitignore applies
    let found = find_files(root, "**/*.{css,scss}", 100);
    assert_eq!(found, ["a.css", "node_modules/x.css", "src/b.scss"]);
    assert_eq!(find_files(root, "**/*.{css,scss}", 1).len(), 1, "the limit holds");
    assert!(find_files(root, "[", 10).is_empty(), "a bad pattern finds nothing");
}
