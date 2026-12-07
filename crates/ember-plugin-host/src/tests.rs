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

fn net_secrets() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| build("tests/fixtures/net-secrets", "net_secrets_plugin.wasm"))
}

/// An HTTP/1.1 server on localhost that answers every request with what it
/// got ("got <METHOD> <path> x-test=<header> body=<body>"), keeping
/// connections open. Returns its base URL and the number of requests seen.
fn echo_server() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut out = stream;
                loop {
                    let mut first = String::new();
                    if reader.read_line(&mut first).unwrap_or(0) == 0 {
                        return;
                    }
                    let (mut length, mut test) = (0, String::new());
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        let line = line.trim_end();
                        if line.is_empty() {
                            break;
                        }
                        let (k, v) = line.split_once(':').unwrap();
                        match k.to_ascii_lowercase().as_str() {
                            "content-length" => length = v.trim().parse().unwrap(),
                            "x-test" => test = v.trim().to_string(),
                            _ => {}
                        }
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let mut parts = first.split_whitespace();
                    let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
                    let text = format!("got {method} {path} x-test={test} body={}", String::from_utf8_lossy(&body));
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
                        text.len()
                    );
                    out.write_all(head.as_bytes()).unwrap();
                    out.write_all(text.as_bytes()).unwrap();
                }
            });
        }
    });
    (url, count)
}

fn logs(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Log(m) => Some(m.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn fetch_follows_net_permissions() {
    let (base, count) = echo_server();
    let host = Host::new().unwrap();
    let config: BTreeMap<String, String> = [("url".to_string(), format!("{base}/data?q=1"))].into();
    let all = ["ui.commands", "net:127.0.0.1"];
    let mut m = manifest(&all);
    m.id = "test.net".into();
    let mut p = host.load(m.clone(), net_secrets(), grant(&all), None, config.clone()).unwrap();
    p.activate().unwrap();

    let effects = p.run_command("fetch").unwrap();
    let log = logs(&effects);
    assert!(log.contains(&"status=200 type=text/plain body=got GET /data?q=1 x-test=yes body=".to_string()), "{log:?}");
    assert!(log.iter().any(|l| l.starts_with("fetch GET 127.0.0.1 → 200")), "requests are logged: {log:?}");

    let log = logs(&p.run_command("post").unwrap());
    assert!(log.contains(&"status=200 body=got POST /data?q=1 x-test= body={\"a\":1}".to_string()), "{log:?}");

    // At most 20 requests per call; the next call starts again.
    let before = count.load(std::sync::atomic::Ordering::SeqCst);
    let log = logs(&p.run_command("many").unwrap());
    assert!(log.contains(&"fetched 20, then: at most 20 requests at a time".to_string()), "{log:?}");
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst) - before, 20);
    assert!(logs(&p.run_command("fetch").unwrap()).iter().any(|l| l.starts_with("status=200")));

    // Another host's permission doesn't cover this one; nothing is sent.
    let other = ["ui.commands", "net:*.example.com"];
    let mut p = host.load(m.clone(), net_secrets(), grant(&other), None, config).unwrap();
    p.activate().unwrap();
    let before = count.load(std::sync::atomic::Ordering::SeqCst);
    let effects = p.run_command("fetch").unwrap();
    assert!(notices(&effects).iter().any(|n| n.contains("\"net:127.0.0.1\" not granted")), "{effects:?}");
    assert!(logs(&effects).iter().any(|l| l.starts_with("refused fetch")));
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), before);

    // Plain http only for localhost.
    let config: BTreeMap<String, String> = [("url".to_string(), "http://example.com/".to_string())].into();
    let plain = ["ui.commands", "net:example.com"];
    let mut p = host.load(m, net_secrets(), grant(&plain), None, config).unwrap();
    p.activate().unwrap();
    let effects = p.run_command("fetch").unwrap();
    assert!(notices(&effects).iter().any(|n| n.contains("only https://")), "{effects:?}");
}

#[test]
fn net_permissions_match_hosts() {
    let g = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(net_allowed(&g(&["net:api.example.com"]), "API.example.com"));
    assert!(!net_allowed(&g(&["net:api.example.com"]), "example.com"));
    assert!(net_allowed(&g(&["net:*.example.com"]), "a.b.example.com"));
    assert!(!net_allowed(&g(&["net:*.example.com"]), "example.com"), "subdomains only");
    assert!(!net_allowed(&g(&["net:*.example.com"]), "badexample.com"));
    assert!(net_allowed(&g(&["net:*"]), "anything.org"));
    assert!(!net_allowed(&g(&["workspace.read"]), "example.com"));

    let example = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/examples/word-count/plugin.toml"),
    )
    .unwrap();
    let parse = |perm: &str| {
        Manifest::parse(&example.replace(
            "permissions = [\"workspace.read\", \"ui.statusbar\", \"ui.commands\"]",
            &format!("permissions = [\"{perm}\"]"),
        ))
    };
    for good in ["net:api.example.com", "net:*.example.com", "net:*", "net:localhost", "net:127.0.0.1"] {
        assert!(parse(good).is_ok(), "{good}: {:?}", parse(good).err());
    }
    for bad in ["net:https://example.com", "net:example.com/path", "net:example.com:443", "net:.example.com", "net:a b"]
    {
        assert!(parse(bad).is_err(), "{bad} should be refused");
    }
}

#[test]
fn secrets_are_per_plugin_and_need_permission() {
    let mut host = Host::new().unwrap();
    host.set_secrets(Arc::new(secrets::MemorySecrets::default()));
    let all = ["ui.commands", "secrets"];
    let mut m = manifest(&all);
    m.id = "test.secrets".into();
    let mut p = host.load(m.clone(), net_secrets(), grant(&all), None, Default::default()).unwrap();
    p.activate().unwrap();
    let log = logs(&p.run_command("secrets").unwrap());
    assert_eq!(
        log[..4],
        [
            "before=None",
            "after=Some(\"abc123\")",
            "deleted=None",
            "bad key: a secret's key is 1–64 letters, digits, '.', '_' or '-'"
        ],
        "{log:?}"
    );

    // The same plugin sees its secret after a restart; another plugin doesn't.
    let mut again = host.load(m.clone(), net_secrets(), grant(&all), None, Default::default()).unwrap();
    again.activate().unwrap();
    assert!(logs(&again.run_command("read-secret").unwrap()).contains(&"kept=Some(\"still here\")".to_string()));
    let mut other_manifest = m.clone();
    other_manifest.id = "test.other".into();
    let mut other = host.load(other_manifest, net_secrets(), grant(&all), None, Default::default()).unwrap();
    other.activate().unwrap();
    assert!(logs(&other.run_command("read-secret").unwrap()).contains(&"kept=None".to_string()));

    // Without the permission the plugin gets an error.
    let few = ["ui.commands"];
    let mut p = host.load(m, net_secrets(), grant(&few), None, Default::default()).unwrap();
    p.activate().unwrap();
    let effects = p.run_command("read-secret").unwrap();
    assert!(notices(&effects).iter().any(|n| n.contains("\"secrets\" not granted")), "{effects:?}");
}

/// A real HTTPS request (TLS with the system's certificates). Opt-in: needs the network.
#[test]
#[ignore]
fn fetch_over_https() {
    let host = Host::new().unwrap();
    let config: BTreeMap<String, String> = [("url".to_string(), "https://api.github.com/zen".to_string())].into();
    let all = ["ui.commands", "net:api.github.com"];
    let mut p = host.load(manifest(&all), net_secrets(), grant(&all), None, config).unwrap();
    p.activate().unwrap();
    let log = logs(&p.run_command("fetch").unwrap());
    assert!(log.iter().any(|l| l.starts_with("status=200")), "{log:?}");
}

fn panel() -> &'static [u8] {
    static W: OnceLock<Vec<u8>> = OnceLock::new();
    W.get_or_init(|| build("tests/fixtures/panel", "panel_plugin.wasm"))
}

#[test]
fn panels_show_rows_and_run_their_commands() {
    let host = Host::new().unwrap();
    let all = ["ui.commands", "ui.panel"];
    let mut p = host.load(manifest(&all), panel(), grant(&all), None, Default::default()).unwrap();
    let effects = p.activate().unwrap();
    assert!(effects.contains(&Effect::Panel));
    let row = |label: &str, description: &str, depth, command: &str| PanelItem {
        label: label.into(),
        description: description.into(),
        depth,
        command: command.into(),
    };
    let (title, rows) = p.panel().cloned().unwrap();
    assert_eq!(title, "Tasks");
    assert_eq!(
        rows,
        [row("Build", "", 0, "run:build"), row("Unit tests", "", 1, "run:test"), row("Notes line two", "", 0, "")],
        "newlines in labels become spaces"
    );

    // A row's command goes to run-command, and the plugin updates the panel.
    let effects = p.run_command("run:test").unwrap();
    assert!(effects.contains(&Effect::Log("ran test".into())));
    assert_eq!(p.panel().unwrap().1[1], row("Unit tests", "done", 1, "run:test"));

    // An empty title hides it.
    p.run_command("hide").unwrap();
    assert!(p.panel().is_none());

    // Without `ui.panel` nothing is shown.
    let few = ["ui.commands"];
    let mut p = host.load(manifest(&few), panel(), grant(&few), None, Default::default()).unwrap();
    let effects = p.activate().unwrap();
    assert!(p.panel().is_none());
    assert!(logs(&effects).iter().any(|l| l.contains("refused set-panel")), "{effects:?}");
}
