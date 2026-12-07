//! Language servers for the open folder: starts them on demand (only if the
//! executable is installed), keeps documents in sync, routes diagnostics to
//! editors and answers the editor's hover / definition / completion / format
//! requests.

use crate::editor::{
    CompletionEntry, DiagnosticMark, Editor, EditorEvent, InlayHint, SemanticSpan, Severity, strip_snippet,
};
use crate::theme::ActiveTheme;
use ember_i18n::{t, tf};
use ember_lsp::lsp_types::{self as lsp, notification as notif, request as req};
use ember_lsp::{Client, Encoding, ServerConfig, ServerNotification, char_to_position, path_to_uri, position_to_char};
use gpui::{App, Context, Entity, EventEmitter, Subscription, Task, WeakEntity};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Edits are sent to the server after this pause (and always before a request).
const SYNC_DELAY: Duration = Duration::from_millis(150);

pub enum LspEvent {
    Notice(String, bool),
    /// Open `path` and select `range` (positions in `encoding`).
    Open {
        path: PathBuf,
        range: lsp::Range,
        encoding: Encoding,
    },
    References(Vec<Reference>),
    /// The symbols of a file, in document order (Go to Symbol in File).
    Symbols {
        path: PathBuf,
        symbols: Vec<Symbol>,
        encoding: Encoding,
    },
    /// Symbols across the workspace that match `query` (Go to Symbol in Workspace).
    WorkspaceSymbols {
        query: String,
        symbols: Vec<WorkspaceSymbol>,
    },
    /// Titles of the available code actions (choose with `choose_code_action`).
    CodeActions(Vec<String>),
    /// Edits to apply across files (rename, code actions, server requests).
    ApplyEdit {
        edits: ember_lsp::FileEdits,
        encoding: Encoding,
    },
}

/// A symbol in a file: name, kind, nesting depth and where its name is.
#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub depth: usize,
    /// Where the name is (what Go to Symbol selects).
    pub range: lsp::Range,
    /// The whole symbol, body included (which symbol the cursor is in).
    pub full: lsp::Range,
}

/// Flattens a `documentSymbol` answer into document order.
pub fn flatten_symbols(response: lsp::DocumentSymbolResponse) -> Vec<Symbol> {
    fn walk(out: &mut Vec<Symbol>, symbols: Vec<lsp::DocumentSymbol>, depth: usize) {
        for s in symbols {
            out.push(Symbol {
                name: s.name,
                kind: symbol_kind(s.kind),
                depth,
                range: s.selection_range,
                full: s.range,
            });
            walk(out, s.children.unwrap_or_default(), depth + 1);
        }
    }
    let mut out = Vec::new();
    match response {
        lsp::DocumentSymbolResponse::Nested(symbols) => walk(&mut out, symbols, 0),
        lsp::DocumentSymbolResponse::Flat(symbols) => {
            let mut flat: Vec<_> = symbols.into_iter().collect();
            flat.sort_by_key(|s| (s.location.range.start.line, s.location.range.start.character));
            for s in flat {
                let depth = usize::from(s.container_name.as_deref().is_some_and(|c| !c.is_empty()));
                let range = s.location.range;
                out.push(Symbol { name: s.name, kind: symbol_kind(s.kind), depth, range, full: range });
            }
        }
    }
    out
}

/// The LSP error for a request whose answer went stale while it was worked on.
const CONTENT_MODIFIED: i64 = -32801;
/// How often, and how long apart, semantic tokens are asked for again after that.
const TOKEN_RETRIES: u32 = 5;
const TOKEN_RETRY_DELAY: Duration = Duration::from_millis(500);
/// The most semantic tokens used for one document.
const MAX_SEMANTIC_TOKENS: usize = 200_000;

/// The theme highlight name for a semantic token type and its modifiers;
/// None leaves the grammar's colour (punctuation, brackets, unknown types).
pub fn semantic_highlight_name(token_type: &str, modifiers: &[&str]) -> Option<&'static str> {
    let constant = modifiers.iter().any(|m| matches!(*m, "readonly" | "constant"));
    Some(match token_type {
        "namespace" | "toolModule" | "crateRoot" => "namespace",
        "type" | "class" | "enum" | "interface" | "struct" | "typeParameter" | "typeAlias" | "union"
        | "builtinType" | "selfTypeKeyword" => "type",
        "parameter" if constant => "constant",
        "parameter" => "variable.parameter",
        "variable" if constant => "constant",
        "variable" => "variable",
        "property" | "event" => "property",
        // rust-analyzer: `const` items and statics.
        "enumMember" | "boolean" | "constParameter" | "const" => "constant",
        "static" => "variable",
        "function" => "function",
        "method" => "function.method",
        "macro" | "procMacro" => "function.macro",
        "keyword" | "modifier" | "selfKeyword" => "keyword",
        "comment" => "comment",
        "string" | "character" => "string",
        "number" => "number",
        "regexp" => "string.regexp",
        "operator" => "operator",
        "decorator" | "attribute" | "builtinAttribute" | "derive" | "deriveHelper" => "attribute",
        "lifetime" | "label" => "label",
        "escapeSequence" | "formatSpecifier" => "escape",
        _ => return None,
    })
}

/// Turns the server's relative token list into highlighted char ranges of `rope`.
pub fn decode_semantic_tokens(
    data: &[lsp::SemanticToken],
    legend: &lsp::SemanticTokensLegend,
    rope: &ropey::Rope,
    encoding: Encoding,
) -> Vec<SemanticSpan> {
    let mut out = Vec::new();
    let (mut line, mut start) = (0u32, 0u32);
    for t in data.iter().take(MAX_SEMANTIC_TOKENS) {
        if t.delta_line > 0 {
            line += t.delta_line;
            start = t.delta_start;
        } else {
            start += t.delta_start;
        }
        let Some(ty) = legend.token_types.get(t.token_type as usize) else { continue };
        let modifiers: Vec<&str> = legend
            .token_modifiers
            .iter()
            .enumerate()
            .filter(|(i, _)| *i < 32 && t.token_modifiers_bitset & (1 << i) != 0)
            .map(|(_, m)| m.as_str())
            .collect();
        let Some(name) = semantic_highlight_name(ty.as_str(), &modifiers) else { continue };
        if line as usize >= rope.len_lines() {
            break;
        }
        let a = position_to_char(rope, lsp::Position::new(line, start), encoding);
        let b = position_to_char(rope, lsp::Position::new(line, start + t.length), encoding);
        if a < b {
            out.push(SemanticSpan { range: a..b, name });
        }
    }
    out
}

/// A server's config with the user's `[lsp.<name>]` settings applied:
/// program, arguments and languages replace; `settings` are merged over the
/// server's own `workspace/configuration` answers.
fn with_user_settings(mut c: ServerConfig, u: &ember_settings::LspServerSettings) -> ServerConfig {
    if let Some(command) = &u.command {
        c.command = command.clone();
        c.install = tf("lsp.check_settings", &[("name", &c.name)]);
    }
    if let Some(args) = &u.args {
        c.args = args.clone();
    }
    if let Some(languages) = &u.languages {
        c.languages = languages.clone();
    }
    if let Some(settings) = &u.settings {
        let overlay = ember_lsp::serde_json::to_value(settings).unwrap_or_default();
        let mut merged = c.configuration.take().unwrap_or_else(|| ember_lsp::serde_json::json!({}));
        merge_json(&mut merged, overlay);
        c.configuration = Some(merged);
    }
    if let Some(options) = &u.initialization_options {
        c.initialization_options = ember_lsp::serde_json::to_value(options).ok();
    }
    c
}

/// Deep-merges `overlay` into `base`: objects key by key, anything else replaces.
fn merge_json(base: &mut ember_lsp::serde_json::Value, overlay: ember_lsp::serde_json::Value) {
    use ember_lsp::serde_json::Value;
    match (base, overlay) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(existing) => merge_json(existing, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, o) => *b = o,
    }
}

/// How often, and how long apart, inlay hints are asked for again after that.
const HINT_RETRIES: u32 = 5;
const HINT_RETRY_DELAY: Duration = Duration::from_millis(500);

/// The most inlay hints shown in one document.
const MAX_INLAY_HINTS: usize = 5000;

/// Turns the server's inlay hints into labels at char offsets of `rope`.
/// Label parts are joined; padding becomes a space on that side.
pub fn inlay_hints_from(hints: Vec<lsp::InlayHint>, rope: &ropey::Rope, encoding: Encoding) -> Vec<InlayHint> {
    hints
        .into_iter()
        .take(MAX_INLAY_HINTS)
        .filter_map(|h| {
            let text = match h.label {
                lsp::InlayHintLabel::String(s) => s,
                lsp::InlayHintLabel::LabelParts(parts) => parts.into_iter().map(|p| p.value).collect(),
            };
            // One line of text: newlines and tabs would break the row.
            let text = text.replace(['\n', '\r', '\t'], " ");
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            let pos = position_to_char(rope, h.position, encoding);
            let left = if h.padding_left == Some(true) { " " } else { "" };
            let right = if h.padding_right == Some(true) { " " } else { "" };
            Some(InlayHint { pos, label: format!("{left}{text}{right}") })
        })
        .collect()
}

/// A symbol found by a workspace search, with the file it is in.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceSymbol {
    pub name: String,
    pub kind: &'static str,
    pub container: Option<String>,
    pub path: PathBuf,
    pub range: lsp::Range,
    pub encoding: Encoding,
}

/// The most symbols one workspace search lists.
pub const MAX_WORKSPACE_SYMBOLS: usize = 500;

/// Turns a `workspace/symbol` answer into symbols with file paths. Symbols in
/// places that are not files are skipped; a symbol given only by its file
/// points at the file's start.
pub fn workspace_symbols_from(response: lsp::WorkspaceSymbolResponse, encoding: Encoding) -> Vec<WorkspaceSymbol> {
    let container = |c: Option<String>| c.filter(|c| !c.is_empty());
    match response {
        lsp::WorkspaceSymbolResponse::Flat(symbols) => symbols
            .into_iter()
            .filter_map(|s| {
                Some(WorkspaceSymbol {
                    path: ember_lsp::uri_to_path(&s.location.uri)?,
                    range: s.location.range,
                    name: s.name,
                    kind: symbol_kind(s.kind),
                    container: container(s.container_name),
                    encoding,
                })
            })
            .collect(),
        lsp::WorkspaceSymbolResponse::Nested(symbols) => symbols
            .into_iter()
            .filter_map(|s| {
                let (uri, range) = match s.location {
                    lsp::OneOf::Left(l) => (l.uri, l.range),
                    lsp::OneOf::Right(w) => (w.uri, lsp::Range::default()),
                };
                Some(WorkspaceSymbol {
                    path: ember_lsp::uri_to_path(&uri)?,
                    range,
                    name: s.name,
                    kind: symbol_kind(s.kind),
                    container: container(s.container_name),
                    encoding,
                })
            })
            .collect(),
    }
}

/// A short word for a symbol kind.
fn symbol_kind(kind: lsp::SymbolKind) -> &'static str {
    use lsp::SymbolKind as K;
    match kind {
        K::FILE => "file",
        K::MODULE | K::NAMESPACE | K::PACKAGE => "module",
        K::CLASS => "class",
        K::METHOD => "method",
        K::PROPERTY | K::FIELD => "field",
        K::CONSTRUCTOR => "constructor",
        K::ENUM => "enum",
        K::INTERFACE => "interface",
        K::FUNCTION => "function",
        K::VARIABLE => "variable",
        K::CONSTANT => "constant",
        K::STRUCT => "struct",
        K::ENUM_MEMBER => "variant",
        K::EVENT => "event",
        K::OPERATOR => "operator",
        K::TYPE_PARAMETER => "type parameter",
        _ => "symbol",
    }
}

/// One place a symbol is used, with its line's text.
#[derive(Clone, Debug)]
pub struct Reference {
    pub path: PathBuf,
    pub range: lsp::Range,
    pub encoding: Encoding,
    pub preview: String,
}

/// Starts a client; replaceable in tests with an in-process fake server.
pub type Launcher = Arc<
    dyn Fn(&ServerConfig, &Path, Box<dyn Fn(ServerNotification) + Send + Sync>) -> std::io::Result<Client>
        + Send
        + Sync,
>;

enum Server {
    Starting,
    Ready(Arc<Client>),
    Failed,
}

struct Doc {
    /// The editors showing the document (several when split), oldest first.
    views: Vec<WeakEntity<Editor>>,
    /// The servers this document is open in: the language's main server
    /// first, then additional ones (linters).
    links: Vec<Link>,
    language_id: String,
    _subs: Vec<Subscription>,
}

impl Doc {
    /// The view whose text is sent to servers (all views hold the same text).
    fn editor(&self) -> Option<Entity<Editor>> {
        self.views.iter().find_map(|v| v.upgrade())
    }

    fn views(&self) -> Vec<Entity<Editor>> {
        self.views.iter().filter_map(|v| v.upgrade()).collect()
    }
}

/// One server's view of a document.
struct Link {
    server: String,
    synced_version: Option<u64>,
    /// The text the server last saw, to send only what changed.
    synced_text: Option<ropey::Rope>,
    lsp_version: i32,
}

impl Link {
    fn new(server: String) -> Self {
        Self { server, synced_version: None, synced_text: None, lsp_version: 0 }
    }
}

/// A plugin-contributed formatter: the text goes in on stdin, comes out on stdout.
#[derive(Clone, Debug, PartialEq)]
pub struct FormatterConfig {
    pub name: String,
    pub command: String,
    /// `${file}` is replaced with the document's path.
    pub args: Vec<String>,
    pub languages: Vec<String>,
    /// How to install the program, shown when it's missing.
    pub install: String,
}

pub struct LspStore {
    root: Option<PathBuf>,
    servers: HashMap<String, Server>,
    docs: HashMap<PathBuf, Doc>,
    /// Latest diagnostics per file and server (positions in that server's encoding).
    diagnostics: HashMap<PathBuf, std::collections::BTreeMap<String, Vec<lsp::Diagnostic>>>,
    /// Running progress per server ("Indexing", …).
    progress: HashMap<String, String>,
    configs: Vec<ServerConfig>,
    /// Servers contributed by plugins (tried before the built-in ones).
    plugin_configs: Vec<ServerConfig>,
    /// The user's `[lsp.<name>]` settings.
    user: std::collections::BTreeMap<String, ember_settings::LspServerSettings>,
    formatters: Vec<FormatterConfig>,
    launcher: Launcher,
    sync_task: Option<Task<()>>,
    /// The last code actions offered: each with its server and that server's encoding.
    code_actions: Option<Vec<(String, Encoding, lsp::CodeActionOrCommand)>>,
    /// Documents (and servers) that changed since their diagnostics were last pulled.
    needs_pull: std::collections::HashSet<(PathBuf, String)>,
    /// Documents whose semantic highlighting is out of date (asked for after syncing).
    needs_tokens: std::collections::HashSet<PathBuf>,
    /// Documents whose inlay hints are out of date (asked for after syncing).
    needs_hints: std::collections::HashSet<PathBuf>,
    /// Plugins that answer hover and go-to-definition too.
    plugins: Option<gpui::WeakEntity<crate::plugins::PluginStore>>,
}

impl EventEmitter<LspEvent> for LspStore {}

#[cfg(test)]
thread_local! {
    /// Tests inject an in-process fake server here; without one, tests behave
    /// as if no language server is installed (they never launch real ones).
    pub(crate) static TEST_LAUNCHER: std::cell::RefCell<Option<Launcher>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn default_launcher() -> Launcher {
    real_launcher()
}

/// Starts real server programs (tests use it only when asked to).
pub(crate) fn real_launcher() -> Launcher {
    Arc::new(|config, root, on_event| {
        let exe = ember_lsp::find_executable_in(root, &config.command).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, format!("{} isn't installed", config.command))
        })?;
        Client::spawn(&exe, &config.args, root, on_event)
    })
}

#[cfg(test)]
fn default_launcher() -> Launcher {
    TEST_LAUNCHER.with(|t| t.borrow().clone()).unwrap_or_else(|| {
        Arc::new(|_, _, _| Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no servers in tests")))
    })
}

impl LspStore {
    pub fn new() -> Self {
        Self::with_launcher(ember_lsp::default_servers(), default_launcher())
    }

    pub fn with_launcher(configs: Vec<ServerConfig>, launcher: Launcher) -> Self {
        Self {
            root: None,
            servers: HashMap::new(),
            docs: HashMap::new(),
            diagnostics: HashMap::new(),
            progress: HashMap::new(),
            configs,
            plugin_configs: Vec::new(),
            user: Default::default(),
            formatters: Vec::new(),
            launcher,
            sync_task: None,
            code_actions: None,
            needs_pull: Default::default(),
            needs_tokens: Default::default(),
            needs_hints: Default::default(),
            plugins: None,
        }
    }

    pub fn set_plugins(&mut self, plugins: &Entity<crate::plugins::PluginStore>) {
        self.plugins = Some(plugins.downgrade());
    }

    /// The document as plugins see it: (path relative to the folder, text, line, column).
    fn plugin_position(
        &self,
        path: &Path,
        editor: &Entity<Editor>,
        offset: usize,
        cx: &App,
    ) -> Option<(String, String, u32, u32)> {
        let rel = path.strip_prefix(self.root.as_ref()?).ok()?.to_string_lossy().replace('\\', "/");
        let e = editor.read(cx);
        let pos = char_to_position(e.state.buffer.rope(), offset, Encoding::Utf32);
        Some((rel, e.state.buffer.text(), pos.line, pos.character))
    }

    fn plugin_hover(
        &mut self,
        path: &Path,
        editor: &Entity<Editor>,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> Option<Task<Vec<Option<String>>>> {
        let (rel, text, line, col) = self.plugin_position(path, editor, offset, cx)?;
        let language = editor.read(cx).language().id;
        let plugins = self.plugins.as_ref()?.upgrade()?;
        plugins.update(cx, |p, cx| p.language_request(language, move |pl| pl.hover(&rel, &text, line, col), cx))
    }

    fn plugin_definition(
        &mut self,
        path: &Path,
        editor: &Entity<Editor>,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> Option<Task<Vec<Vec<ember_plugin_host::Location>>>> {
        let (rel, text, line, col) = self.plugin_position(path, editor, offset, cx)?;
        let language = editor.read(cx).language().id;
        let plugins = self.plugins.as_ref()?.upgrade()?;
        plugins.update(cx, |p, cx| p.language_request(language, move |pl| pl.definition(&rel, &text, line, col), cx))
    }

    /// Language servers and formatters from enabled plugins. Servers that are
    /// no longer contributed are stopped; documents pick up new ones when reopened.
    pub fn set_plugin_contributions(
        &mut self,
        servers: Vec<ServerConfig>,
        formatters: Vec<FormatterConfig>,
        cx: &mut Context<Self>,
    ) {
        let gone: Vec<String> = self
            .plugin_configs
            .iter()
            .filter(|old| !servers.iter().any(|s| s.name == old.name))
            .map(|s| s.name.clone())
            .collect();
        for name in gone {
            if let Some(Server::Ready(c)) = self.servers.remove(&name) {
                c.shutdown();
            }
            for doc in self.docs.values_mut() {
                doc.links.retain(|l| l.server != name);
            }
            for diags in self.diagnostics.values_mut() {
                diags.remove(&name);
            }
        }
        let added = servers.iter().any(|s| !self.plugin_configs.iter().any(|o| o.name == s.name));
        self.plugin_configs = servers;
        self.formatters = formatters;
        if added {
            // Open documents join the new servers.
            let editors: Vec<Entity<Editor>> = self.docs.values().filter_map(|d| d.editor()).collect();
            for e in editors {
                self.open_editor(&e, cx);
            }
        }
        let paths: Vec<PathBuf> = self.docs.keys().cloned().collect();
        for p in paths {
            self.push_diagnostics(&p, cx);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn code_action_titles_for_test(&self) -> Vec<String> {
        self.code_actions
            .iter()
            .flatten()
            .map(|(_, _, a)| match a {
                lsp::CodeActionOrCommand::Command(c) => c.title.clone(),
                lsp::CodeActionOrCommand::CodeAction(a) => a.title.clone(),
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn request_code_actions_for_test(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(path) = editor.read(cx).path().map(Path::to_path_buf) {
            self.code_actions_at(&path, editor, cx);
        }
    }

    /// The plugin formatter for a language, if one is contributed.
    pub fn formatter_for(&self, language: &str) -> Option<FormatterConfig> {
        self.formatters.iter().find(|f| f.languages.iter().any(|l| l == language)).cloned()
    }

    /// A new folder: stop all servers (they're started again on demand).
    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        for server in self.servers.values() {
            if let Server::Ready(c) = server {
                c.shutdown();
            }
        }
        self.servers.clear();
        self.docs.clear();
        self.diagnostics.clear();
        self.progress.clear();
        self.root = root;
        cx.notify();
    }

    /// Applies the user's `[lsp.<name>]` settings. Servers whose settings
    /// changed are stopped, and open documents start them again.
    pub fn set_user_settings(
        &mut self,
        user: std::collections::BTreeMap<String, ember_settings::LspServerSettings>,
        cx: &mut Context<Self>,
    ) {
        if user == self.user {
            return;
        }
        let changed: Vec<String> = user
            .keys()
            .chain(self.user.keys())
            .filter(|name| user.get(*name) != self.user.get(*name))
            .cloned()
            .collect();
        self.user = user;
        for name in &changed {
            if let Some(Server::Ready(c)) = self.servers.remove(name) {
                c.shutdown();
            }
            for doc in self.docs.values_mut() {
                doc.links.retain(|l| &l.server != name);
            }
            for diags in self.diagnostics.values_mut() {
                diags.remove(name);
            }
            self.progress.remove(name);
        }
        let editors: Vec<Entity<Editor>> = self.docs.values().filter_map(|d| d.editor()).collect();
        for e in editors {
            self.open_editor(&e, cx);
        }
        let paths: Vec<PathBuf> = self.docs.keys().cloned().collect();
        for p in paths {
            self.push_diagnostics(&p, cx);
        }
        cx.notify();
    }

    /// Every server: ones the user added first, then plugins' and the
    /// built-in ones, with the user's changes applied and disabled ones left out.
    fn all_configs(&self) -> Vec<ServerConfig> {
        let added = self.user.iter().filter(|(name, u)| {
            u.enabled
                && !self.plugin_configs.iter().chain(self.configs.iter()).any(|c| &c.name == *name)
                && u.command.is_some()
                && u.languages.as_ref().is_some_and(|l| !l.is_empty())
        });
        let added = added.map(|(name, u)| {
            let mut c = ServerConfig::new(name, u.command.as_deref().unwrap_or_default(), &[], &[]);
            c.install = tf("lsp.check_settings", &[("name", name)]);
            with_user_settings(c, u)
        });
        let known =
            self.plugin_configs.iter().chain(self.configs.iter()).filter_map(|c| match self.user.get(&c.name) {
                Some(u) if !u.enabled => None,
                Some(u) => Some(with_user_settings(c.clone(), u)),
                None => Some(c.clone()),
            });
        added.chain(known).collect()
    }

    /// The servers for a language: its main server (the user's, plugins', then
    /// the built-in ones, preferring an installed one) and every additional one.
    fn configs_for(&self, language: &str) -> Vec<ServerConfig> {
        let configs = self.all_configs();
        let all: Vec<&ServerConfig> = configs.iter().filter(|s| s.languages.iter().any(|l| l == language)).collect();
        let main: Vec<&&ServerConfig> = all.iter().filter(|s| !s.additional).collect();
        let installed = |s: &ServerConfig| match &self.root {
            Some(root) => ember_lsp::find_executable_in(root, &s.command).is_some(),
            None => ember_lsp::find_executable(&s.command).is_some(),
        };
        // Prefer an installed server; tests' fake configs have no executable.
        let primary = main.iter().find(|s| installed(s)).or(main.first()).map(|s| (**s).clone());
        primary.into_iter().chain(all.iter().filter(|s| s.additional).map(|s| (*s).clone())).collect()
    }

    fn client(&self, server: &str) -> Option<Arc<Client>> {
        match self.servers.get(server) {
            Some(Server::Ready(c)) => Some(c.clone()),
            _ => None,
        }
    }

    /// Starts tracking an editor: launches its server if needed and opens the document.
    pub fn open_editor(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (path, language) = {
            let e = editor.read(cx);
            (e.path().map(Path::to_path_buf), e.language().id)
        };
        let Some(path) = path else { return };
        let Some(root) = self.root.clone() else { return };
        if !path.starts_with(&root) {
            return;
        }
        let configs = self.configs_for(language);
        // Documents are tracked even without a server: plugins may answer for them.
        let doc = self.docs.entry(path.clone()).or_insert_with(|| Doc {
            views: Vec::new(),
            links: Vec::new(),
            language_id: language.to_string(),
            _subs: Vec::new(),
        });
        if !doc.views.iter().any(|v| v == &editor.downgrade()) {
            // Every view's requests (hover, completion…) are answered in that view.
            doc.views.push(editor.downgrade());
            doc._subs
                .push(cx.subscribe(editor, |this, editor, ev: &EditorEvent, cx| this.on_editor_event(editor, ev, cx)));
        }
        for config in configs {
            let Some(doc) = self.docs.get_mut(&path) else { return };
            if doc.links.iter().any(|l| l.server == config.name) {
                continue;
            }
            doc.links.push(Link::new(config.name.clone()));
            match self.servers.get(&config.name) {
                Some(Server::Ready(_)) => self.did_open(&path, &config.name, cx),
                Some(Server::Starting) | Some(Server::Failed) => {}
                None => self.start(config, root.clone(), cx),
            }
        }
        self.push_diagnostics(&path, cx);
    }

    pub fn close_editor(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(doc) = self.docs.remove(path) {
            for link in &doc.links {
                if let Some(client) = self.client(&link.server) {
                    client.notify::<notif::DidCloseTextDocument>(lsp::DidCloseTextDocumentParams {
                        text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
                    });
                }
            }
        }
        cx.notify();
    }

    pub fn did_save(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.sync(path, cx);
        let Some(doc) = self.docs.get(path) else { return };
        for link in &doc.links {
            if let Some(client) = self.client(&link.server) {
                client.notify::<notif::DidSaveTextDocument>(lsp::DidSaveTextDocumentParams {
                    text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
                    text: None,
                });
            }
        }
    }

    fn start(&mut self, config: ServerConfig, root: PathBuf, cx: &mut Context<Self>) {
        self.servers.insert(config.name.clone(), Server::Starting);
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<ServerNotification>();
        let launched = (self.launcher)(
            &config,
            &root,
            Box::new(move |n| {
                let _ = tx.unbounded_send(n);
            }),
        );
        let mut client = match launched {
            Ok(c) => {
                c.set_configuration(config.configuration_for(&root));
                c
            }
            Err(e) => {
                self.servers.insert(config.name.clone(), Server::Failed);
                // Missing built-in servers are normal (the language just has no smart
                // features); a plugin's server says how to install it.
                if e.kind() == std::io::ErrorKind::NotFound && !config.install.is_empty() {
                    let msg = tf(
                        "lsp.program_missing",
                        &[("name", &config.name), ("command", &config.command), ("install", &config.install)],
                    );
                    cx.emit(LspEvent::Notice(msg, true));
                } else if e.kind() != std::io::ErrorKind::NotFound {
                    cx.emit(LspEvent::Notice(tf("lsp.couldnt_start", &[("name", &config.name), ("error", &e)]), true));
                }
                return;
            }
        };
        let name = config.name.clone();
        // Notifications from the server.
        {
            let name = name.clone();
            cx.spawn(async move |this, cx| {
                use futures::StreamExt as _;
                while let Some(n) = rx.next().await {
                    if this.update(cx, |this, cx| this.on_notification(&name, n, cx)).is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
        let folder_name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut params = Client::initialize_params(&root, &folder_name);
        params.initialization_options = config.initialization_options.clone();
        let init = client.request::<req::Initialize>(params);
        cx.spawn(async move |this, cx| {
            let result = init.await;
            this.update(cx, |this, cx| match result {
                Ok(init) => {
                    client.set_initialized(init);
                    this.servers.insert(name.clone(), Server::Ready(Arc::new(client)));
                    let paths: Vec<PathBuf> = this
                        .docs
                        .iter()
                        .filter(|(_, d)| d.links.iter().any(|l| l.server == name))
                        .map(|(p, _)| p.clone())
                        .collect();
                    for p in paths {
                        this.did_open(&p, &name, cx);
                    }
                    cx.notify();
                }
                Err(e) => {
                    this.servers.insert(name.clone(), Server::Failed);
                    cx.emit(LspEvent::Notice(tf("lsp.couldnt_start", &[("name", &name), ("error", &e)]), true));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn did_open(&mut self, path: &Path, server: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.get_mut(path) else { return };
        let Some(Server::Ready(client)) = self.servers.get(server) else { return };
        let Some(editor) = doc.editor() else { return };
        let views = doc.views();
        let is_main = doc.links.first().is_some_and(|l| l.server == server);
        let language_id = doc.language_id.clone();
        let Some(link) = doc.links.iter_mut().find(|l| l.server == server) else { return };
        let triggers = client
            .capabilities
            .completion_provider
            .as_ref()
            .and_then(|c| c.trigger_characters.clone())
            .unwrap_or_default();
        let signature_triggers = client
            .capabilities
            .signature_help_provider
            .as_ref()
            .map(|s| {
                let mut t = s.trigger_characters.clone().unwrap_or_default();
                t.extend(s.retrigger_characters.clone().unwrap_or_default());
                t
            })
            .unwrap_or_default();
        // Completion and signature triggers come from the main server.
        if is_main {
            for view in &views {
                view.update(cx, |e, _| {
                    e.set_completion_triggers(triggers.clone());
                    e.set_signature_triggers(signature_triggers.clone());
                });
            }
        }
        let (text, version, rope) = editor
            .read_with(cx, |e, _| (e.state.buffer.text(), e.state.buffer.version(), e.state.buffer.rope().clone()));
        link.lsp_version = 1;
        link.synced_version = Some(version);
        link.synced_text = Some(rope);
        client.notify::<notif::DidOpenTextDocument>(lsp::DidOpenTextDocumentParams {
            text_document: lsp::TextDocumentItem { uri: path_to_uri(path), language_id, version: 1, text },
        });
        self.pull_diagnostics(path, server, cx);
        self.semantic_tokens(path, 0, cx);
        self.inlay_hints(path, cx);
    }

    /// Asks the document's first server that offers inlay hints for those of
    /// the whole document, and shows them if the text hasn't changed since.
    fn inlay_hints(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.inlay_hints_attempt(path, 0, cx);
    }

    fn inlay_hints_attempt(&mut self, path: &Path, attempt: u32, cx: &mut Context<Self>) {
        if !cx.settings().editor.inlay_hints {
            return;
        }
        let Some(doc) = self.docs.get(path) else { return };
        let Some(editor) = doc.editor() else { return };
        let client = doc.links.iter().filter_map(|l| self.client(&l.server)).find(|c| {
            matches!(c.capabilities.inlay_hint_provider, Some(lsp::OneOf::Left(true) | lsp::OneOf::Right(_)))
        });
        let Some(client) = client else { return };
        let views = doc.views();
        let (version, rope) = editor.read_with(cx, |e, _| (e.state.buffer.version(), e.state.buffer.rope().clone()));
        let encoding = client.encoding;
        let end = char_to_position(&rope, rope.len_chars(), encoding);
        let request = client.request::<req::InlayHintRequest>(lsp::InlayHintParams {
            work_done_progress_params: Default::default(),
            text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
            range: lsp::Range { start: lsp::Position::new(0, 0), end },
        });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let hints = match request.await {
                Ok(hints) => hints,
                // Still loading the project (rust-analyzer): ask again shortly.
                Err(ember_lsp::ClientError::Rpc { code: CONTENT_MODIFIED, .. }) if attempt < HINT_RETRIES => {
                    cx.background_executor().timer(HINT_RETRY_DELAY).await;
                    this.update(cx, |this, cx| this.inlay_hints_attempt(&path, attempt + 1, cx)).ok();
                    return;
                }
                Err(_) => return,
            };
            let hints = inlay_hints_from(hints.unwrap_or_default(), &rope, encoding);
            for view in views {
                view.update(cx, |e, cx| {
                    // Positions are for the text the request was made for.
                    if e.state.buffer.version() == version {
                        e.set_inlay_hints(hints.clone(), cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Asks the document's first server that classifies tokens for the whole
    /// document's, and shows them if the text hasn't changed since. A server
    /// still loading the project ("content modified") is asked again shortly.
    fn semantic_tokens(&mut self, path: &Path, attempt: u32, cx: &mut Context<Self>) {
        if !cx.settings().editor.semantic_highlighting {
            return;
        }
        let Some(doc) = self.docs.get(path) else { return };
        let Some(editor) = doc.editor() else { return };
        let found = doc.links.iter().filter_map(|l| self.client(&l.server)).find_map(|c| {
            let options = match c.capabilities.semantic_tokens_provider.as_ref()? {
                lsp::SemanticTokensServerCapabilities::SemanticTokensOptions(o) => o,
                lsp::SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(r) => {
                    &r.semantic_tokens_options
                }
            };
            let full = matches!(
                options.full,
                Some(lsp::SemanticTokensFullOptions::Bool(true) | lsp::SemanticTokensFullOptions::Delta { .. })
            );
            full.then(|| (c.clone(), options.legend.clone()))
        });
        let Some((client, legend)) = found else { return };
        let views = doc.views();
        let (version, rope) = editor.read_with(cx, |e, _| (e.state.buffer.version(), e.state.buffer.rope().clone()));
        let encoding = client.encoding;
        let request = client.request::<req::SemanticTokensFullRequest>(lsp::SemanticTokensParams {
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
        });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let data = match request.await {
                Ok(Some(lsp::SemanticTokensResult::Tokens(t))) => t.data,
                Ok(Some(lsp::SemanticTokensResult::Partial(p))) => p.data,
                Ok(None) => return,
                Err(ember_lsp::ClientError::Rpc { code: CONTENT_MODIFIED, .. }) if attempt < TOKEN_RETRIES => {
                    cx.background_executor().timer(TOKEN_RETRY_DELAY).await;
                    this.update(cx, |this, cx| this.semantic_tokens(&path, attempt + 1, cx)).ok();
                    return;
                }
                Err(_) => return,
            };
            let spans = cx
                .background_executor()
                .spawn(async move { decode_semantic_tokens(&data, &legend, &rope, encoding) })
                .await;
            for view in views {
                view.update(cx, |e, cx| {
                    // Positions are for the text the request was made for.
                    if e.state.buffer.version() == version {
                        e.set_semantic_spans(spans.clone(), cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Asks a server that uses pull diagnostics (LSP 3.17) for a document's problems.
    fn pull_diagnostics(&mut self, path: &Path, server: &str, cx: &mut Context<Self>) {
        let Some(client) = self.client(server) else { return };
        if client.capabilities.diagnostic_provider.is_none() {
            return;
        }
        let request = client.request::<req::DocumentDiagnosticRequest>(lsp::DocumentDiagnosticParams {
            text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
            identifier: None,
            previous_result_id: None,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        });
        let (path, server) = (path.to_path_buf(), server.to_string());
        cx.spawn(async move |this, cx| {
            let items = match request.await {
                Ok(lsp::DocumentDiagnosticReportResult::Report(lsp::DocumentDiagnosticReport::Full(r))) => {
                    r.full_document_diagnostic_report.items
                }
                _ => return, // unchanged, or the server couldn't say
            };
            this.update(cx, |this, cx| {
                if !this.docs.contains_key(&path) {
                    return;
                }
                this.diagnostics.entry(path.clone()).or_default().insert(server, items);
                this.push_diagnostics(&path, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Sends each server what changed since it last saw the buffer.
    fn sync(&mut self, path: &Path, cx: &mut App) {
        let Some(doc) = self.docs.get_mut(path) else { return };
        let Some(editor) = doc.editor() else { return };
        let e = editor.read(cx);
        let version = e.state.buffer.version();
        let rope = e.state.buffer.rope().clone();
        for link in &mut doc.links {
            let Some(Server::Ready(client)) = self.servers.get(&link.server) else { continue };
            if link.synced_version == Some(version) {
                continue;
            }
            link.synced_version = Some(version);
            // Only the changed part when the server accepts that, else the whole text.
            let change = match &link.synced_text {
                Some(old) if wants_incremental(client) => {
                    match ember_lsp::incremental_change(old, &rope, client.encoding) {
                        Some(c) => c,
                        None => continue,
                    }
                }
                _ => lsp::TextDocumentContentChangeEvent { range: None, range_length: None, text: rope.to_string() },
            };
            link.synced_text = Some(rope.clone());
            link.lsp_version += 1;
            self.needs_tokens.insert(path.to_path_buf());
            self.needs_hints.insert(path.to_path_buf());
            if client.capabilities.diagnostic_provider.is_some() {
                self.needs_pull.insert((path.to_path_buf(), link.server.clone()));
            }
            client.notify::<notif::DidChangeTextDocument>(lsp::DidChangeTextDocumentParams {
                text_document: lsp::VersionedTextDocumentIdentifier {
                    uri: path_to_uri(path),
                    version: link.lsp_version,
                },
                content_changes: vec![change],
            });
        }
    }

    /// The first running server of a document (the main one when it runs).
    fn main_client(&self, path: &Path) -> Option<Arc<Client>> {
        self.docs.get(path)?.links.iter().find_map(|l| self.client(&l.server))
    }

    /// Every running server of a document, with its name.
    fn clients(&self, path: &Path) -> Vec<(String, Arc<Client>)> {
        self.docs
            .get(path)
            .map(|d| d.links.iter().filter_map(|l| self.client(&l.server).map(|c| (l.server.clone(), c))).collect())
            .unwrap_or_default()
    }

    fn schedule_sync(&mut self, cx: &mut Context<Self>) {
        self.sync_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SYNC_DELAY).await;
            this.update(cx, |this, cx| {
                let paths: Vec<PathBuf> = this.docs.keys().cloned().collect();
                for p in paths {
                    this.sync(&p, cx);
                }
                for (path, server) in std::mem::take(&mut this.needs_pull) {
                    this.pull_diagnostics(&path, &server, cx);
                }
                for path in std::mem::take(&mut this.needs_tokens) {
                    this.semantic_tokens(&path, 0, cx);
                }
                for path in std::mem::take(&mut this.needs_hints) {
                    this.inlay_hints(&path, cx);
                }
            })
            .ok();
        }));
    }

    fn on_editor_event(&mut self, editor: Entity<Editor>, ev: &EditorEvent, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).path().map(Path::to_path_buf) else { return };
        match ev {
            EditorEvent::Edited => self.schedule_sync(cx),
            EditorEvent::Hover(offset) => self.hover(&path, editor, *offset, cx),
            EditorEvent::GoToDefinition(offset) => self.definition(&path, editor, *offset, cx),
            EditorEvent::Complete(offset) => self.complete(&path, editor, *offset, cx),
            EditorEvent::Format => self.format(&path, editor, false, cx),
            EditorEvent::FormatAndSave => {} // the workspace calls `format_and_save`
            EditorEvent::References(offset) => self.references(&path, editor, *offset, cx),
            EditorEvent::CodeActions => self.code_actions_at(&path, editor, cx),
            EditorEvent::SignatureHelp(offset) => self.signature_help(&path, editor, *offset, cx),
            EditorEvent::Rename(_) => {} // the workspace asks for the new name, then calls `rename`
            EditorEvent::CursorMoved(_)
            | EditorEvent::ToggleBreakpoint(_)
            | EditorEvent::EditBreakpoint(_)
            | EditorEvent::BreakpointsMoved(_) => {}
            EditorEvent::Saved(p) => self.did_save(p, cx),
            EditorEvent::Error(_) => {}
        }
    }

    /// The client for `path`, after flushing pending edits, and the position of `offset`.
    fn prepare(
        &mut self,
        path: &Path,
        editor: &Entity<Editor>,
        offset: usize,
        cx: &mut App,
    ) -> Option<(Arc<Client>, lsp::TextDocumentPositionParams)> {
        self.sync(path, cx);
        let client = self.main_client(path)?;
        let position = char_to_position(editor.read(cx).state.buffer.rope(), offset, client.encoding);
        Some((
            client,
            lsp::TextDocumentPositionParams {
                text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
                position,
            },
        ))
    }

    /// Hover text from the language server and from plugins, together.
    fn hover(&mut self, path: &Path, editor: Entity<Editor>, offset: usize, cx: &mut Context<Self>) {
        let request = self
            .prepare(path, &editor, offset, cx)
            .filter(|(client, _)| client.capabilities.hover_provider.is_some())
            .map(|(client, pos)| {
                client.request::<req::HoverRequest>(lsp::HoverParams {
                    text_document_position_params: pos,
                    work_done_progress_params: Default::default(),
                })
            });
        let from_plugins = self.plugin_hover(path, &editor, offset, cx);
        if request.is_none() && from_plugins.is_none() {
            return;
        }
        cx.spawn(async move |_, cx| {
            let mut parts = Vec::new();
            if let Some(request) = request
                && let Ok(Some(hover)) = request.await
            {
                parts.push(hover_text(&hover.contents));
            }
            if let Some(task) = from_plugins {
                parts.extend(task.await.into_iter().flatten());
            }
            parts.retain(|p| !p.trim().is_empty());
            if !parts.is_empty() {
                editor.update(cx, |e, cx| e.show_hover(parts.join("\n\n"), offset, cx)).ok();
            }
        })
        .detach();
    }

    /// Goes to the definition the language server reports, else the first one a plugin finds.
    fn definition(&mut self, path: &Path, editor: Entity<Editor>, offset: usize, cx: &mut Context<Self>) {
        let request = self.prepare(path, &editor, offset, cx).map(|(client, pos)| {
            let request = client.request::<req::GotoDefinition>(lsp::GotoDefinitionParams {
                text_document_position_params: pos,
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            });
            (client.encoding, request)
        });
        let from_plugins = self.plugin_definition(path, &editor, offset, cx);
        if request.is_none() && from_plugins.is_none() {
            cx.emit(LspEvent::Notice(t("lsp.no_server").into(), false));
            return;
        }
        let root = self.root.clone().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let mut target = None;
            if let Some((encoding, request)) = request {
                let found = match request.await {
                    Ok(Some(lsp::GotoDefinitionResponse::Scalar(l))) => Some((l.uri, l.range)),
                    Ok(Some(lsp::GotoDefinitionResponse::Array(v))) => v.into_iter().next().map(|l| (l.uri, l.range)),
                    Ok(Some(lsp::GotoDefinitionResponse::Link(v))) => {
                        v.into_iter().next().map(|l| (l.target_uri, l.target_selection_range))
                    }
                    _ => None,
                };
                target = found.and_then(|(u, r)| ember_lsp::uri_to_path(&u).map(|p| (p, r, encoding)));
            }
            if target.is_none()
                && let Some(task) = from_plugins
            {
                target = task.await.into_iter().flatten().next().map(|l| {
                    let range = lsp::Range {
                        start: lsp::Position { line: l.line, character: l.column },
                        end: lsp::Position { line: l.end_line, character: l.end_column },
                    };
                    // Plugins use `/`; join the parts so the path matches open tabs and the explorer.
                    let path = l.path.split('/').filter(|p| !p.is_empty()).fold(root.clone(), |p, part| p.join(part));
                    (path, range, Encoding::Utf32)
                });
            }
            this.update(cx, |_, cx| match target {
                Some((path, range, encoding)) => cx.emit(LspEvent::Open { path, range, encoding }),
                None => cx.emit(LspEvent::Notice(t("lsp.no_definition").into(), false)),
            })
            .ok();
        })
        .detach();
    }

    fn complete(&mut self, path: &Path, editor: Entity<Editor>, offset: usize, cx: &mut Context<Self>) {
        let Some((client, pos)) = self.prepare(path, &editor, offset, cx) else { return };
        if client.capabilities.completion_provider.is_none() {
            return;
        }
        let request = client.request::<req::Completion>(lsp::CompletionParams {
            text_document_position: pos,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: None,
        });
        cx.spawn(async move |_, cx| {
            let items = match request.await {
                Ok(Some(lsp::CompletionResponse::Array(v))) => v,
                Ok(Some(lsp::CompletionResponse::List(l))) => l.items,
                _ => return,
            };
            let entries: Vec<CompletionEntry> = items.into_iter().take(500).map(completion_entry).collect();
            if !entries.is_empty() {
                editor.update(cx, |e, cx| e.show_completions(entries, cx)).ok();
            }
        })
        .detach();
    }

    /// Formats, then saves, whatever happens (a failing formatter mustn't stop a save).
    pub fn format_and_save(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).path().map(Path::to_path_buf) else { return };
        self.format(&path, editor, true, cx);
    }

    /// Formats with the language's plugin formatter, else its language server.
    /// With `then_save` the file is written afterwards.
    fn format(&mut self, path: &Path, editor: Entity<Editor>, then_save: bool, cx: &mut Context<Self>) {
        let save = move |editor: &Entity<Editor>, cx: &mut App| {
            if then_save {
                editor.update(cx, |e, cx| e.write_now(cx));
            }
        };
        if let Some(formatter) = self.formatter_for(editor.read(cx).language().id) {
            self.run_formatter(formatter, path, editor, then_save, cx);
            return;
        }
        self.sync(path, cx);
        let client = self
            .clients(path)
            .into_iter()
            .map(|(_, c)| c)
            .find(|c| c.capabilities.document_formatting_provider.is_some());
        let Some(client) = client else {
            if then_save {
                save(&editor, cx);
            } else {
                cx.emit(LspEvent::Notice(t("lsp.no_formatter").into(), false));
            }
            return;
        };
        let tab_size = editor.read(cx).state.tab_size as u32;
        let insert_spaces = editor.read(cx).state.insert_spaces;
        let encoding = client.encoding;
        let version = editor.read(cx).state.buffer.version();
        let request = client.request::<req::Formatting>(lsp::DocumentFormattingParams {
            text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
            options: lsp::FormattingOptions { tab_size, insert_spaces, ..Default::default() },
            work_done_progress_params: Default::default(),
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |_, cx| {
                match result {
                    Ok(Some(edits)) if !edits.is_empty() => {
                        editor.update(cx, |e, cx| {
                            if e.state.buffer.version() != version {
                                return; // the user kept typing; the edits no longer apply
                            }
                            let rope = e.state.buffer.rope().clone();
                            let edits = edits
                                .into_iter()
                                .map(|te| {
                                    let s = position_to_char(&rope, te.range.start, encoding);
                                    let en = position_to_char(&rope, te.range.end, encoding);
                                    (s..en, te.new_text.replace("\r\n", "\n"))
                                })
                                .collect();
                            e.apply_edits(edits, cx);
                        });
                    }
                    Ok(_) => {}
                    Err(e) => cx.emit(LspEvent::Notice(tf("lsp.format_failed", &[("error", &e)]), true)),
                }
                save(&editor, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Formats with a plugin's formatter program: the buffer on stdin, the
    /// result on stdout, applied as one edit around what changed.
    fn run_formatter(
        &mut self,
        f: FormatterConfig,
        path: &Path,
        editor: Entity<Editor>,
        then_save: bool,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone().unwrap_or_else(|| path.parent().map(Path::to_path_buf).unwrap_or_default());
        let Some(exe) = ember_lsp::find_executable_in(&root, &f.command) else {
            let msg = tf("lsp.program_missing", &[("name", &f.name), ("command", &f.command), ("install", &f.install)]);
            cx.emit(LspEvent::Notice(msg.trim().to_string(), true));
            if then_save {
                editor.update(cx, |e, cx| e.write_now(cx));
            }
            return;
        };
        let (text, version) = {
            let e = editor.read(cx);
            (e.state.buffer.text(), e.state.buffer.version())
        };
        let file = path.to_string_lossy().into_owned();
        let args: Vec<String> = f.args.iter().map(|a| a.replace("${file}", &file)).collect();
        let name = f.name.clone();
        let job = cx.background_executor().spawn(async move { run_formatter_program(&exe, &args, &root, &text) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |_, cx| {
                match result {
                    Ok(formatted) => {
                        editor.update(cx, |e, cx| {
                            if e.state.buffer.version() != version {
                                return; // the user kept typing; the result is stale
                            }
                            let old = e.state.buffer.text();
                            if let Some(edit) = minimal_edit(&old, &formatted) {
                                e.apply_edits(vec![edit], cx);
                            }
                        });
                    }
                    Err(e) => {
                        let error = format!("{name}: {e}");
                        cx.emit(LspEvent::Notice(tf("lsp.format_failed", &[("error", &error)]), true))
                    }
                }
                if then_save {
                    editor.update(cx, |e, cx| e.write_now(cx));
                }
            })
            .ok();
        })
        .detach();
    }

    fn references(&mut self, path: &Path, editor: Entity<Editor>, offset: usize, cx: &mut Context<Self>) {
        let Some((client, pos)) = self.prepare(path, &editor, offset, cx) else {
            cx.emit(LspEvent::Notice(t("lsp.no_server").into(), false));
            return;
        };
        let encoding = client.encoding;
        let request = client.request::<req::References>(lsp::ReferenceParams {
            text_document_position: pos,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: lsp::ReferenceContext { include_declaration: true },
        });
        // Open documents may differ from disk: previews come from them.
        let open: HashMap<PathBuf, ropey::Rope> = self
            .docs
            .iter()
            .filter_map(|(p, d)| d.editor().map(|e| (p.clone(), e.read(cx).state.buffer.rope().clone())))
            .collect();
        cx.spawn(async move |this, cx| {
            let locations = match request.await {
                Ok(v) => v.unwrap_or_default(),
                Err(e) => {
                    this.update(cx, |_, cx| cx.emit(LspEvent::Notice(e.to_string(), true))).ok();
                    return;
                }
            };
            let refs =
                cx.background_executor().spawn(async move { reference_previews(locations, &open, encoding) }).await;
            this.update(cx, |_, cx| cx.emit(LspEvent::References(refs))).ok();
        })
        .detach();
    }

    /// Asks the server for the symbols of `editor`'s file (Go to Symbol in File).
    pub fn document_symbols(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).path().map(Path::to_path_buf) else { return };
        let Some((request, encoding)) = self.symbols_request(&path, cx) else {
            cx.emit(LspEvent::Notice(t("lsp.no_symbols").into(), false));
            return;
        };
        cx.spawn(async move |this, cx| {
            let symbols = match request.await {
                Ok(symbols) => symbols,
                Err(e) => {
                    this.update(cx, |_, cx| cx.emit(LspEvent::Notice(e.to_string(), true))).ok();
                    return;
                }
            };
            this.update(cx, |_, cx| cx.emit(LspEvent::Symbols { path, symbols, encoding })).ok();
        })
        .detach();
    }

    /// Asks every running server that can search symbols for those matching
    /// `query`, and reports them together (Go to Symbol in Workspace).
    pub fn workspace_symbols(&mut self, query: String, cx: &mut Context<Self>) {
        let mut names: Vec<&String> = self.servers.keys().collect();
        names.sort();
        let clients: Vec<Arc<Client>> = names
            .into_iter()
            .filter_map(|n| self.client(n))
            .filter(|c| {
                matches!(c.capabilities.workspace_symbol_provider, Some(lsp::OneOf::Left(true) | lsp::OneOf::Right(_)))
            })
            .collect();
        if clients.is_empty() {
            cx.emit(LspEvent::Notice(t("lsp.no_workspace_symbols").into(), false));
            return;
        }
        let requests: Vec<_> = clients
            .iter()
            .map(|c| {
                let request = c.request::<req::WorkspaceSymbolRequest>(lsp::WorkspaceSymbolParams {
                    query: query.clone(),
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                });
                (request, c.encoding)
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let mut symbols = Vec::new();
            for (request, encoding) in requests {
                match request.await {
                    Ok(Some(response)) => symbols.extend(workspace_symbols_from(response, encoding)),
                    Ok(None) => {}
                    Err(e) => {
                        this.update(cx, |_, cx| cx.emit(LspEvent::Notice(e.to_string(), true))).ok();
                    }
                }
            }
            symbols.truncate(MAX_WORKSPACE_SYMBOLS);
            this.update(cx, |_, cx| cx.emit(LspEvent::WorkspaceSymbols { query, symbols })).ok();
        })
        .detach();
    }

    /// Requests the symbols of the file at `path` from the first of its
    /// servers that lists them (after sending pending edits). None: no
    /// running server does.
    pub fn symbols_request(
        &mut self,
        path: &Path,
        cx: &mut App,
    ) -> Option<(impl std::future::Future<Output = Result<Vec<Symbol>, ember_lsp::ClientError>> + use<>, Encoding)>
    {
        self.sync(path, cx);
        let client = self
            .clients(path)
            .into_iter()
            .map(|(_, c)| c)
            .find(|c| c.capabilities.document_symbol_provider.is_some())?;
        let request = client.request::<req::DocumentSymbolRequest>(lsp::DocumentSymbolParams {
            text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        });
        let future = async move { request.await.map(|r| r.map(flatten_symbols).unwrap_or_default()) };
        Some((future, client.encoding))
    }

    /// Renames the symbol at `offset` in every file the server reports.
    pub fn rename(&mut self, editor: Entity<Editor>, offset: usize, new_name: String, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).path().map(Path::to_path_buf) else { return };
        let Some((client, pos)) = self.prepare(&path, &editor, offset, cx) else {
            cx.emit(LspEvent::Notice(t("lsp.no_server").into(), false));
            return;
        };
        if client.capabilities.rename_provider.is_none() {
            cx.emit(LspEvent::Notice(t("lsp.cannot_rename").into(), false));
            return;
        }
        let encoding = client.encoding;
        let request = client.request::<req::Rename>(lsp::RenameParams {
            text_document_position: pos,
            new_name,
            work_done_progress_params: Default::default(),
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |_, cx| match result {
                Ok(Some(edit)) => cx.emit(LspEvent::ApplyEdit { edits: ember_lsp::file_edits(edit), encoding }),
                Ok(None) => cx.emit(LspEvent::Notice(t("lsp.cannot_rename").into(), false)),
                Err(e) => cx.emit(LspEvent::Notice(tf("lsp.rename_failed", &[("error", &e)]), true)),
            })
            .ok();
        })
        .detach();
    }

    /// Code actions for the selection (or the cursor), with the problems there.
    /// Code actions for the selection (or the cursor) from every server of the
    /// document, each given the problems it reported there.
    fn code_actions_at(&mut self, path: &Path, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let sel = editor.read(cx).state.selections().primary();
        self.sync(path, cx);
        let clients: Vec<(String, Arc<Client>)> =
            self.clients(path).into_iter().filter(|(_, c)| c.capabilities.code_action_provider.is_some()).collect();
        if clients.is_empty() {
            let key = if self.main_client(path).is_some() { "lsp.no_code_actions" } else { "lsp.no_server" };
            cx.emit(LspEvent::Notice(t(key).into(), false));
            return;
        }
        let rope = editor.read(cx).state.buffer.rope().clone();
        let requests: Vec<_> = clients
            .into_iter()
            .map(|(server, client)| {
                let encoding = client.encoding;
                let range = lsp::Range {
                    start: char_to_position(&rope, sel.start(), encoding),
                    end: char_to_position(&rope, sel.end(), encoding),
                };
                let diagnostics: Vec<lsp::Diagnostic> = self
                    .diagnostics
                    .get(path)
                    .and_then(|by_server| by_server.get(&server))
                    .map(|ds| {
                        ds.iter()
                            .filter(|d| d.range.start.line <= range.end.line && d.range.end.line >= range.start.line)
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let request = client.request::<req::CodeActionRequest>(lsp::CodeActionParams {
                    text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
                    range,
                    context: lsp::CodeActionContext {
                        diagnostics,
                        only: None,
                        trigger_kind: Some(lsp::CodeActionTriggerKind::INVOKED),
                    },
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                });
                (server, encoding, request)
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let mut actions = Vec::new();
            for (server, encoding, request) in requests {
                for a in request.await.ok().flatten().unwrap_or_default() {
                    actions.push((server.clone(), encoding, a));
                }
            }
            this.update(cx, |this, cx| {
                if actions.is_empty() {
                    cx.emit(LspEvent::Notice(t("lsp.no_code_actions").into(), false));
                    return;
                }
                let titles = actions
                    .iter()
                    .map(|(_, _, a)| match a {
                        lsp::CodeActionOrCommand::Command(c) => c.title.clone(),
                        lsp::CodeActionOrCommand::CodeAction(a) => a.title.clone(),
                    })
                    .collect();
                this.code_actions = Some(actions);
                cx.emit(LspEvent::CodeActions(titles));
            })
            .ok();
        })
        .detach();
    }

    /// Runs the code action picked from the last list: its edit, then its command.
    pub fn choose_code_action(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(actions) = self.code_actions.take() else { return };
        let Some((server, encoding, action)) = actions.into_iter().nth(ix) else { return };
        let Some(client) = self.client(&server) else { return };
        match Some(action) {
            Some(lsp::CodeActionOrCommand::Command(c)) => self.execute_command(&client, c, cx),
            Some(lsp::CodeActionOrCommand::CodeAction(a)) => {
                if let Some(edit) = a.edit {
                    cx.emit(LspEvent::ApplyEdit { edits: ember_lsp::file_edits(edit), encoding });
                }
                if let Some(c) = a.command {
                    self.execute_command(&client, c, cx);
                }
            }
            None => {}
        }
    }

    fn execute_command(&self, client: &Client, c: lsp::Command, cx: &mut Context<Self>) {
        let request = client.request::<req::ExecuteCommand>(lsp::ExecuteCommandParams {
            command: c.command,
            arguments: c.arguments.unwrap_or_default(),
            work_done_progress_params: Default::default(),
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = request.await {
                this.update(cx, |_, cx| cx.emit(LspEvent::Notice(tf("lsp.command_failed", &[("error", &e)]), true)))
                    .ok();
            }
        })
        .detach();
    }

    fn signature_help(&mut self, path: &Path, editor: Entity<Editor>, offset: usize, cx: &mut Context<Self>) {
        let Some((client, pos)) = self.prepare(path, &editor, offset, cx) else { return };
        if client.capabilities.signature_help_provider.is_none() {
            return;
        }
        let request = client.request::<req::SignatureHelpRequest>(lsp::SignatureHelpParams {
            context: None,
            text_document_position_params: pos,
            work_done_progress_params: Default::default(),
        });
        cx.spawn(async move |_, cx| {
            let help = request.await.ok().flatten();
            editor
                .update(cx, |e, cx| match help.and_then(signature_view) {
                    Some((label, active)) => e.show_signature(label, active, offset, cx),
                    None => e.hide_signature(cx),
                })
                .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------ notifications

    fn on_notification(&mut self, server: &str, n: ServerNotification, cx: &mut Context<Self>) {
        match n {
            ServerNotification::Notification { method, params } => match method.as_str() {
                "textDocument/publishDiagnostics" => {
                    let Ok(p) = ember_lsp::serde_json::from_value::<lsp::PublishDiagnosticsParams>(params) else {
                        return;
                    };
                    let Some(path) = ember_lsp::uri_to_path(&p.uri) else { return };
                    let path = self.docs.keys().find(|k| same_path(k, &path)).cloned().unwrap_or(path);
                    self.diagnostics.entry(path.clone()).or_default().insert(server.to_string(), p.diagnostics);
                    self.push_diagnostics(&path, cx);
                    cx.notify();
                }
                "$/progress" => {
                    let Ok(p) = ember_lsp::serde_json::from_value::<lsp::ProgressParams>(params) else { return };
                    let lsp::ProgressParamsValue::WorkDone(work) = p.value;
                    match work {
                        lsp::WorkDoneProgress::Begin(b) => {
                            self.progress.insert(server.to_string(), b.title);
                        }
                        lsp::WorkDoneProgress::Report(_) => {}
                        lsp::WorkDoneProgress::End(_) => {
                            self.progress.remove(server);
                        }
                    }
                    cx.notify();
                }
                // The server's classification changed (the project loaded): ask again.
                "workspace/semanticTokens/refresh" => {
                    let paths: Vec<PathBuf> = self
                        .docs
                        .iter()
                        .filter(|(_, d)| d.links.iter().any(|l| l.server == server))
                        .map(|(p, _)| p.clone())
                        .collect();
                    for p in paths {
                        self.semantic_tokens(&p, 0, cx);
                    }
                }
                // The server's hints changed (settings, other files): ask again.
                "workspace/inlayHint/refresh" => {
                    let paths: Vec<PathBuf> = self
                        .docs
                        .iter()
                        .filter(|(_, d)| d.links.iter().any(|l| l.server == server))
                        .map(|(p, _)| p.clone())
                        .collect();
                    for p in paths {
                        self.inlay_hints(&p, cx);
                    }
                }
                // The server's problems changed (settings, other files): ask again.
                "workspace/diagnostic/refresh" => {
                    let paths: Vec<PathBuf> = self
                        .docs
                        .iter()
                        .filter(|(_, d)| d.links.iter().any(|l| l.server == server))
                        .map(|(p, _)| p.clone())
                        .collect();
                    for p in paths {
                        self.pull_diagnostics(&p, server, cx);
                    }
                }
                "window/showMessage" => {
                    if let Ok(p) = ember_lsp::serde_json::from_value::<lsp::ShowMessageParams>(params)
                        && p.typ == lsp::MessageType::ERROR
                    {
                        cx.emit(LspEvent::Notice(format!("{server}: {}", p.message), true));
                    }
                }
                _ => {}
            },
            ServerNotification::ApplyEdit { id, params } => {
                let Some(client) = self.client(server) else { return };
                let applied = match ember_lsp::serde_json::from_value::<lsp::ApplyWorkspaceEditParams>(params) {
                    Ok(p) => {
                        cx.emit(LspEvent::ApplyEdit {
                            edits: ember_lsp::file_edits(p.edit),
                            encoding: client.encoding,
                        });
                        true
                    }
                    Err(_) => false,
                };
                client.respond(id, ember_lsp::serde_json::json!({ "applied": applied }));
            }
            ServerNotification::Exited { stderr } => {
                let was_ready = matches!(self.servers.get(server), Some(Server::Ready(_)));
                self.servers.insert(server.to_string(), Server::Failed);
                self.progress.remove(server);
                let why = stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("it exited").to_string();
                let key = if was_ready { "lsp.stopped" } else { "lsp.couldnt_start" };
                cx.emit(LspEvent::Notice(tf(key, &[("name", &server), ("error", &why)]), true));
                cx.notify();
            }
        }
    }

    fn push_diagnostics(&self, path: &Path, cx: &mut App) {
        let Some(doc) = self.docs.get(path) else { return };
        let views = doc.views();
        // Every server's problems, each converted with its own position encoding.
        let diags: Vec<(Encoding, lsp::Diagnostic)> = self
            .diagnostics
            .get(path)
            .map(|by_server| {
                by_server
                    .iter()
                    .flat_map(|(server, ds)| {
                        let encoding = self.encoding_of(server);
                        ds.iter().map(move |d| (encoding, d.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        for editor in views {
            let diags = diags.clone();
            editor.update(cx, |e, cx| {
                let rope = e.state.buffer.rope().clone();
                let marks = diags
                    .into_iter()
                    .map(|(encoding, d)| DiagnosticMark {
                        range: {
                            let start = position_to_char(&rope, d.range.start, encoding);
                            let end = position_to_char(&rope, d.range.end, encoding);
                            // A problem at a point (task output) underlines the word there.
                            start..if end > start { end } else { word_end(&rope, start) }
                        },
                        severity: match d.severity {
                            Some(lsp::DiagnosticSeverity::ERROR) => Severity::Error,
                            Some(lsp::DiagnosticSeverity::WARNING) => Severity::Warning,
                            _ => Severity::Info,
                        },
                        message: diagnostic_message(&d),
                    })
                    .collect();
                e.set_diagnostics(marks, cx);
            });
        }
    }

    /// How a source's positions count columns: its server's encoding; tasks'
    /// output counts chars.
    fn encoding_of(&self, source: &str) -> Encoding {
        if source.starts_with(TASK_SOURCE) {
            return Encoding::Utf32;
        }
        self.client(source).map_or(Encoding::Utf16, |c| c.encoding)
    }

    /// Replaces the problems found in a task's output (`owner`: the tool that
    /// printed them) and shows them in the editors of their files.
    pub fn set_task_problems(
        &mut self,
        task: &str,
        owner: &str,
        problems: Vec<crate::problem_matchers::TaskProblem>,
        cx: &mut Context<Self>,
    ) {
        let key = format!("{TASK_SOURCE}{task}");
        let mut touched: Vec<PathBuf> =
            self.diagnostics.iter().filter(|(_, by)| by.contains_key(&key)).map(|(p, _)| p.clone()).collect();
        for by in self.diagnostics.values_mut() {
            by.remove(&key);
        }
        self.diagnostics.retain(|_, by| !by.is_empty());
        for p in problems {
            let path = self.docs.keys().find(|k| same_path(k, &p.path)).cloned().unwrap_or(p.path);
            let at = lsp::Position::new(p.line, p.column);
            let diagnostic = lsp::Diagnostic {
                range: lsp::Range::new(at, at),
                severity: Some(match p.severity {
                    Severity::Error => lsp::DiagnosticSeverity::ERROR,
                    Severity::Warning => lsp::DiagnosticSeverity::WARNING,
                    Severity::Info => lsp::DiagnosticSeverity::INFORMATION,
                }),
                code: p.code.map(lsp::NumberOrString::String),
                source: (!owner.is_empty()).then(|| owner.to_string()),
                message: p.message,
                ..Default::default()
            };
            self.diagnostics.entry(path.clone()).or_default().entry(key.clone()).or_default().push(diagnostic);
            if !touched.contains(&path) {
                touched.push(path);
            }
        }
        for path in touched {
            self.push_diagnostics(&path, cx);
        }
        cx.notify();
    }

    /// Every file's problems (hints left out), files by path and each
    /// file's problems by severity, then position.
    pub fn problems(&self) -> Vec<FileProblems> {
        let mut files: Vec<FileProblems> = self
            .diagnostics
            .iter()
            .map(|(path, by_server)| {
                let mut items: Vec<Problem> = by_server
                    .iter()
                    .flat_map(|(server, ds)| {
                        let encoding = self.encoding_of(server);
                        ds.iter().filter_map(move |d| {
                            let severity = match d.severity {
                                Some(lsp::DiagnosticSeverity::ERROR) => Severity::Error,
                                Some(lsp::DiagnosticSeverity::WARNING) => Severity::Warning,
                                Some(lsp::DiagnosticSeverity::HINT) => return None,
                                _ => Severity::Info,
                            };
                            Some(Problem { severity, message: diagnostic_message(d), range: d.range, encoding })
                        })
                    })
                    .collect();
                items.sort_by_key(|p| (p.severity, p.range.start.line, p.range.start.character));
                FileProblems { path: path.clone(), items }
            })
            .filter(|f| !f.items.is_empty())
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
    }

    /// (errors, warnings) across all files.
    pub fn diagnostic_counts(&self) -> (usize, usize) {
        let mut counts = (0, 0);
        for diags in self.diagnostics.values().flat_map(|by_server| by_server.values()) {
            for d in diags {
                match d.severity {
                    Some(lsp::DiagnosticSeverity::ERROR) => counts.0 += 1,
                    Some(lsp::DiagnosticSeverity::WARNING) => counts.1 += 1,
                    _ => {}
                }
            }
        }
        counts
    }

    /// e.g. "rust-analyzer: Indexing" while a server reports progress.
    pub fn status(&self) -> Option<String> {
        self.progress.iter().next().map(|(server, title)| format!("{server}: {title}"))
    }
}

/// Problems from a task's output are kept as if from a server of this name
/// plus the task's.
const TASK_SOURCE: &str = "task: ";

/// The end of the word at `at` (one char when there is no word there).
fn word_end(rope: &ropey::Rope, at: usize) -> usize {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut end = at;
    while end < rope.len_chars() && word(rope.char(end)) {
        end += 1;
    }
    if end == at && at < rope.len_chars() && rope.char(at) != '\n' {
        end += 1;
    }
    end
}

/// A file's entry in the Problems list.
#[derive(Clone, Debug, PartialEq)]
pub struct FileProblems {
    pub path: PathBuf,
    pub items: Vec<Problem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub severity: Severity,
    pub message: String,
    /// In the reporting server's `encoding`.
    pub range: lsp::Range,
    pub encoding: Encoding,
}

/// The problem's text with where it came from: "message (eslint: no-var)".
fn diagnostic_message(d: &lsp::Diagnostic) -> String {
    let code = match &d.code {
        Some(lsp::NumberOrString::String(s)) => Some(s.clone()),
        Some(lsp::NumberOrString::Number(n)) => Some(n.to_string()),
        None => None,
    };
    match (&d.source, code) {
        (Some(src), Some(code)) => format!("{} ({src}: {code})", d.message),
        (Some(src), None) => format!("{} ({src})", d.message),
        (None, Some(code)) => format!("{} ({code})", d.message),
        (None, None) => d.message.clone(),
    }
}

/// Runs a formatter program with `text` on stdin; its stdout is the result.
fn run_formatter_program(exe: &Path, args: &[String], cwd: &Path, text: &str) -> Result<String, String> {
    use std::io::Write as _;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let input = text.to_string();
    std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes()); // dropping stdin closes it
    });
    let read = |mut r: Box<dyn std::io::Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    };
    let stdout = read(Box::new(child.stdout.take().ok_or("no stdout")?));
    let stderr = read(Box::new(child.stderr.take().ok_or("no stderr")?));
    // A formatter that hangs mustn't hold up saving.
    let deadline = std::time::Instant::now() + FORMAT_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("no answer within {} seconds", FORMAT_TIMEOUT.as_secs()));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let (out, err) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    if !status.success() {
        let err = String::from_utf8_lossy(&err);
        let line = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it failed");
        return Err(line.to_string());
    }
    String::from_utf8(out).map(|s| s.replace("\r\n", "\n")).map_err(|_| "output isn't UTF-8".to_string())
}

const FORMAT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// One edit (char range, replacement) turning `old` into `new`, keeping the
/// unchanged start and end so the cursor and scroll stay put.
fn minimal_edit(old: &str, new: &str) -> Option<(std::ops::Range<usize>, String)> {
    if old == new {
        return None;
    }
    let (o, n): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let prefix = o.iter().zip(&n).take_while(|(a, b)| a == b).count();
    let max_suffix = o.len().min(n.len()) - prefix;
    let suffix = o.iter().rev().zip(n.iter().rev()).take(max_suffix).take_while(|(a, b)| a == b).count();
    Some((prefix..o.len() - suffix, n[prefix..n.len() - suffix].iter().collect()))
}

/// Whether the server takes changed ranges rather than whole documents.
fn wants_incremental(client: &Client) -> bool {
    match &client.capabilities.text_document_sync {
        Some(lsp::TextDocumentSyncCapability::Kind(k)) => *k == lsp::TextDocumentSyncKind::INCREMENTAL,
        Some(lsp::TextDocumentSyncCapability::Options(o)) => o.change == Some(lsp::TextDocumentSyncKind::INCREMENTAL),
        None => false,
    }
}

/// References with the text of their line, sorted by file and position.
fn reference_previews(
    locations: Vec<lsp::Location>,
    open: &HashMap<PathBuf, ropey::Rope>,
    encoding: Encoding,
) -> Vec<Reference> {
    let mut files: HashMap<PathBuf, Option<ropey::Rope>> = HashMap::new();
    let mut out: Vec<Reference> = locations
        .into_iter()
        .filter_map(|l| {
            let path = ember_lsp::uri_to_path(&l.uri)?;
            let rope = files
                .entry(path.clone())
                .or_insert_with(|| {
                    open.get(&path)
                        .cloned()
                        .or_else(|| std::fs::read_to_string(&path).ok().map(|t| ropey::Rope::from(t.as_str())))
                })
                .as_ref();
            let preview = rope
                .and_then(|r| {
                    let line = l.range.start.line as usize;
                    (line < r.len_lines()).then(|| r.line(line).to_string())
                })
                .map(|s| s.trim().chars().take(200).collect())
                .unwrap_or_default();
            Some(Reference { path, range: l.range, encoding, preview })
        })
        .collect();
    out.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.range.start.line.cmp(&b.range.start.line))
            .then(a.range.start.character.cmp(&b.range.start.character))
    });
    out
}

/// The active signature's label and the byte range of its current parameter.
fn signature_view(help: lsp::SignatureHelp) -> Option<(String, Option<std::ops::Range<usize>>)> {
    let ix = help.active_signature.unwrap_or(0) as usize;
    let sig = help.signatures.get(ix).or(help.signatures.first())?;
    let label = sig.label.clone();
    let active = sig.active_parameter.or(help.active_parameter).map(|a| a as usize);
    let range = active.and_then(|a| sig.parameters.as_ref()?.get(a)).and_then(|p| match &p.label {
        lsp::ParameterLabel::Simple(s) => label.find(s.as_str()).map(|start| start..start + s.len()),
        // Offsets count UTF-16 code units in the label.
        lsp::ParameterLabel::LabelOffsets([a, b]) => {
            let to_byte = |units: u32| {
                let mut seen = 0;
                for (i, ch) in label.char_indices() {
                    if seen >= units {
                        return i;
                    }
                    seen += ch.len_utf16() as u32;
                }
                label.len()
            };
            Some(to_byte(*a)..to_byte(*b))
        }
    });
    Some((label, range))
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

/// Hover contents as plain text (code fences dropped, markdown otherwise kept).
fn hover_text(contents: &lsp::HoverContents) -> String {
    fn marked(m: &lsp::MarkedString) -> String {
        match m {
            lsp::MarkedString::String(s) => s.clone(),
            lsp::MarkedString::LanguageString(ls) => ls.value.clone(),
        }
    }
    let raw = match contents {
        lsp::HoverContents::Scalar(m) => marked(m),
        lsp::HoverContents::Array(v) => v.iter().map(marked).collect::<Vec<_>>().join("\n\n"),
        lsp::HoverContents::Markup(m) => m.value.clone(),
    };
    raw.lines().filter(|l| !l.trim_start().starts_with("```")).collect::<Vec<_>>().join("\n").trim().to_string()
}

fn completion_entry(item: lsp::CompletionItem) -> CompletionEntry {
    let text = match &item.text_edit {
        Some(lsp::CompletionTextEdit::Edit(e)) => e.new_text.clone(),
        Some(lsp::CompletionTextEdit::InsertAndReplace(e)) => e.new_text.clone(),
        None => item.insert_text.clone().unwrap_or_else(|| item.label.clone()),
    };
    let is_snippet = item.insert_text_format == Some(lsp::InsertTextFormat::SNIPPET);
    let insert = if is_snippet { strip_snippet(&text) } else { text.clone() };
    CompletionEntry { label: item.label, detail: item.detail, insert, snippet: is_snippet.then_some(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_token_types_map_to_theme_names() {
        assert_eq!(semantic_highlight_name("variable", &["readonly"]), Some("constant"));
        assert_eq!(semantic_highlight_name("parameter", &[]), Some("variable.parameter"));
        assert_eq!(semantic_highlight_name("const", &["declaration"]), Some("constant"));
        assert_eq!(semantic_highlight_name("builtinType", &[]), Some("type"));
        assert_eq!(semantic_highlight_name("macro", &[]), Some("function.macro"));
        // Punctuation and anything unknown keep the grammar's colour.
        assert_eq!(semantic_highlight_name("punctuation", &[]), None);
        assert_eq!(semantic_highlight_name("unresolvedReference", &[]), None);
    }

    #[test]
    fn semantic_tokens_decode_relative_utf16_positions() {
        let legend = lsp::SemanticTokensLegend {
            token_types: ["variable", "punctuation", "string", "method"].map(lsp::SemanticTokenType::new).to_vec(),
            token_modifiers: ["declaration", "readonly"].map(lsp::SemanticTokenModifier::new).to_vec(),
        };
        let tok = |delta_line, delta_start, length, token_type, token_modifiers_bitset| lsp::SemanticToken {
            delta_line,
            delta_start,
            length,
            token_type,
            token_modifiers_bitset,
        };
        // "😀" is two UTF-16 units but one char.
        let rope = ropey::Rope::from_str(
            "let 😀 = a;
  \"x\".len()
",
        );
        let data = [
            tok(0, 7, 1, 0, 0b10), // `a`, readonly
            tok(0, 1, 1, 1, 0),    // `;` punctuation: left to the grammar
            tok(1, 2, 3, 2, 0),    // `"x"`
            tok(0, 4, 3, 3, 0),    // `len`
            tok(0, 0, 1, 9, 0),    // a type outside the legend
            tok(5, 0, 1, 0, 0),    // past the end of the text
        ];
        let spans: Vec<_> = decode_semantic_tokens(&data, &legend, &rope, Encoding::Utf16)
            .into_iter()
            .map(|s| (s.range, s.name))
            .collect();
        assert_eq!(spans, [(6..7, "constant"), (13..16, "string"), (17..20, "function.method")]);
    }

    #[test]
    fn workspace_symbols_keep_files_and_skip_other_places() {
        let file = std::env::temp_dir().join("a.rs");
        let range = lsp::Range { start: lsp::Position::new(2, 4), end: lsp::Position::new(2, 9) };
        let nested = lsp::WorkspaceSymbolResponse::Nested(vec![
            lsp::WorkspaceSymbol {
                name: "Parser".into(),
                kind: lsp::SymbolKind::STRUCT,
                tags: None,
                container_name: Some(String::new()),
                location: lsp::OneOf::Left(lsp::Location { uri: path_to_uri(&file), range }),
                data: None,
            },
            // Only the file is known (the server resolves the range later).
            lsp::WorkspaceSymbol {
                name: "parse".into(),
                kind: lsp::SymbolKind::METHOD,
                tags: None,
                container_name: Some("Parser".into()),
                location: lsp::OneOf::Right(lsp::WorkspaceLocation { uri: path_to_uri(&file) }),
                data: None,
            },
            // Not a file: nothing to open.
            lsp::WorkspaceSymbol {
                name: "remote".into(),
                kind: lsp::SymbolKind::FUNCTION,
                tags: None,
                container_name: None,
                location: lsp::OneOf::Right(lsp::WorkspaceLocation { uri: "untitled:Untitled-1".parse().unwrap() }),
                data: None,
            },
        ]);
        let found = workspace_symbols_from(nested, Encoding::Utf8);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].name.as_str(), found[0].kind, found[0].container.as_deref()), ("Parser", "struct", None));
        assert_eq!((found[0].range, found[0].encoding), (range, Encoding::Utf8));
        assert_eq!((found[1].name.as_str(), found[1].container.as_deref()), ("parse", Some("Parser")));
        assert_eq!(found[1].range, lsp::Range::default());
        assert_eq!(found[1].path, ember_lsp::uri_to_path(&path_to_uri(&file)).unwrap());
    }

    #[test]
    #[allow(deprecated)] // SymbolInformation::deprecated is required by the type
    fn flat_symbols_sort_and_nest_by_container() {
        let at = |line| lsp::Location {
            uri: "file:///a.py".parse().unwrap(),
            range: lsp::Range {
                start: lsp::Position { line, character: 4 },
                end: lsp::Position { line, character: 8 },
            },
        };
        let info = |name: &str, kind, line, container: Option<&str>| lsp::SymbolInformation {
            name: name.into(),
            kind,
            tags: None,
            deprecated: None,
            location: at(line),
            container_name: container.map(str::to_string),
        };
        let symbols = flatten_symbols(lsp::DocumentSymbolResponse::Flat(vec![
            info("run", lsp::SymbolKind::METHOD, 5, Some("Job")),
            info("Job", lsp::SymbolKind::CLASS, 2, None),
        ]));
        let got: Vec<(&str, &str, usize, u32)> =
            symbols.iter().map(|s| (s.name.as_str(), s.kind, s.depth, s.range.start.line)).collect();
        assert_eq!(got, [("Job", "class", 0, 2), ("run", "method", 1, 5)]);
    }

    #[test]
    fn signature_highlights_the_active_parameter() {
        let sig = |params: lsp::ParameterLabel| lsp::SignatureHelp {
            signatures: vec![lsp::SignatureInformation {
                label: "fn add(a: i32, bé: i32) -> i32".into(),
                documentation: None,
                parameters: Some(vec![
                    lsp::ParameterInformation {
                        label: lsp::ParameterLabel::Simple("a: i32".into()),
                        documentation: None,
                    },
                    lsp::ParameterInformation { label: params, documentation: None },
                ]),
                active_parameter: None,
            }],
            active_signature: Some(0),
            active_parameter: Some(1),
        };
        let (label, range) = signature_view(sig(lsp::ParameterLabel::Simple("bé: i32".into()))).unwrap();
        assert_eq!(&label[range.unwrap()], "bé: i32");
        // UTF-16 offsets 15..22 cover "bé: i32".
        let (label, range) = signature_view(sig(lsp::ParameterLabel::LabelOffsets([15, 22]))).unwrap();
        assert_eq!(&label[range.unwrap()], "bé: i32");
    }

    #[test]
    fn diagnostics_name_their_source_and_rule() {
        let mut d = lsp::Diagnostic { message: "Unexpected var".into(), ..Default::default() };
        assert_eq!(diagnostic_message(&d), "Unexpected var");
        d.source = Some("eslint".into());
        assert_eq!(diagnostic_message(&d), "Unexpected var (eslint)");
        d.code = Some(lsp::NumberOrString::String("no-var".into()));
        assert_eq!(diagnostic_message(&d), "Unexpected var (eslint: no-var)");
        d.source = None;
        d.code = Some(lsp::NumberOrString::Number(2304));
        assert_eq!(diagnostic_message(&d), "Unexpected var (2304)");
    }

    #[test]
    fn minimal_edit_keeps_the_unchanged_ends() {
        assert_eq!(minimal_edit("a", "a"), None);
        assert_eq!(minimal_edit("let x=1;\n", "let x = 1;\n"), Some((5..6, " = ".into())));
        assert_eq!(minimal_edit("aaa", "aa"), Some((2..3, String::new())));
        assert_eq!(minimal_edit("é1", "é12"), Some((2..2, "2".into())), "char offsets, not bytes");
    }

    #[test]
    fn hover_text_drops_code_fences() {
        let h = lsp::HoverContents::Markup(lsp::MarkupContent {
            kind: lsp::MarkupKind::Markdown,
            value: "```rust\nfn main()\n```\n\nThe entry point.".into(),
        });
        assert_eq!(hover_text(&h), "fn main()\n\nThe entry point.");
    }

    #[test]
    fn completion_uses_text_edit_and_strips_snippets() {
        let item = lsp::CompletionItem {
            label: "println!".into(),
            insert_text: Some("println!(\"$1\")$0".into()),
            insert_text_format: Some(lsp::InsertTextFormat::SNIPPET),
            ..Default::default()
        };
        assert_eq!(completion_entry(item).insert, "println!(\"\")");
    }
}
