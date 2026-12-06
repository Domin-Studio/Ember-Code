//! Language servers for the open folder: starts them on demand (only if the
//! executable is installed), keeps documents in sync, routes diagnostics to
//! editors and answers the editor's hover / definition / completion / format
//! requests.

use crate::editor::{CompletionEntry, DiagnosticMark, Editor, EditorEvent, Severity, strip_snippet};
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
    editor: WeakEntity<Editor>,
    server: String,
    language_id: String,
    synced_version: Option<u64>,
    lsp_version: i32,
    _sub: Subscription,
}

pub struct LspStore {
    root: Option<PathBuf>,
    servers: HashMap<String, Server>,
    docs: HashMap<PathBuf, Doc>,
    /// Latest diagnostics per file, as sent (positions in the server's encoding).
    diagnostics: HashMap<PathBuf, (String, Vec<lsp::Diagnostic>)>,
    /// Running progress per server ("Indexing", …).
    progress: HashMap<String, String>,
    configs: Vec<ServerConfig>,
    launcher: Launcher,
    sync_task: Option<Task<()>>,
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
    Arc::new(|config, root, on_event| {
        let exe = ember_lsp::find_executable(&config.command).ok_or_else(|| {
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
            launcher,
            sync_task: None,
        }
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

    fn config_for(&self, language: &str) -> Option<ServerConfig> {
        let candidates: Vec<&ServerConfig> =
            self.configs.iter().filter(|s| s.languages.iter().any(|l| l == language)).collect();
        // Prefer an installed server; tests' fake configs have no executable.
        candidates
            .iter()
            .find(|s| ember_lsp::find_executable(&s.command).is_some())
            .or(candidates.first())
            .map(|s| (*s).clone())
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
        let Some(config) = self.config_for(language) else { return };
        let sub = cx.subscribe(editor, |this, editor, ev: &EditorEvent, cx| this.on_editor_event(editor, ev, cx));
        self.docs.insert(
            path.clone(),
            Doc {
                editor: editor.downgrade(),
                server: config.name.clone(),
                language_id: language.to_string(),
                synced_version: None,
                lsp_version: 0,
                _sub: sub,
            },
        );
        match self.servers.get(&config.name) {
            Some(Server::Ready(_)) => self.did_open(&path, cx),
            Some(Server::Starting) | Some(Server::Failed) => {}
            None => self.start(config, root, cx),
        }
        self.push_diagnostics(&path, cx);
    }

    pub fn close_editor(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(doc) = self.docs.remove(path)
            && let Some(client) = self.client(&doc.server)
        {
            client.notify::<notif::DidCloseTextDocument>(lsp::DidCloseTextDocumentParams {
                text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
            });
        }
        cx.notify();
    }

    pub fn did_save(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.sync(path, cx);
        if let Some(doc) = self.docs.get(path)
            && let Some(client) = self.client(&doc.server)
        {
            client.notify::<notif::DidSaveTextDocument>(lsp::DidSaveTextDocumentParams {
                text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
                text: None,
            });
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
            Ok(c) => c,
            Err(e) => {
                self.servers.insert(config.name.clone(), Server::Failed);
                // Missing servers are normal (the language just has no smart features);
                // only say something if one was found but couldn't start.
                if e.kind() != std::io::ErrorKind::NotFound {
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
        let init = client.request::<req::Initialize>(Client::initialize_params(&root, &folder_name));
        cx.spawn(async move |this, cx| {
            let result = init.await;
            this.update(cx, |this, cx| match result {
                Ok(init) => {
                    client.set_initialized(init);
                    this.servers.insert(name.clone(), Server::Ready(Arc::new(client)));
                    let paths: Vec<PathBuf> =
                        this.docs.iter().filter(|(_, d)| d.server == name).map(|(p, _)| p.clone()).collect();
                    for p in paths {
                        this.did_open(&p, cx);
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

    fn did_open(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.get_mut(path) else { return };
        let Some(Server::Ready(client)) = self.servers.get(&doc.server) else { return };
        let Some(editor) = doc.editor.upgrade() else { return };
        let triggers = client
            .capabilities
            .completion_provider
            .as_ref()
            .and_then(|c| c.trigger_characters.clone())
            .unwrap_or_default();
        let (text, version) = editor.update(cx, |e, _| {
            e.set_completion_triggers(triggers);
            (e.state.buffer.text(), e.state.buffer.version())
        });
        doc.lsp_version = 1;
        doc.synced_version = Some(version);
        client.notify::<notif::DidOpenTextDocument>(lsp::DidOpenTextDocumentParams {
            text_document: lsp::TextDocumentItem {
                uri: path_to_uri(path),
                language_id: doc.language_id.clone(),
                version: 1,
                text,
            },
        });
    }

    /// Sends the full text if the buffer changed since the last sync.
    fn sync(&mut self, path: &Path, cx: &mut App) {
        let Some(doc) = self.docs.get_mut(path) else { return };
        let Some(Server::Ready(client)) = self.servers.get(&doc.server) else { return };
        let Some(editor) = doc.editor.upgrade() else { return };
        let e = editor.read(cx);
        let version = e.state.buffer.version();
        if doc.synced_version == Some(version) {
            return;
        }
        doc.synced_version = Some(version);
        doc.lsp_version += 1;
        client.notify::<notif::DidChangeTextDocument>(lsp::DidChangeTextDocumentParams {
            text_document: lsp::VersionedTextDocumentIdentifier { uri: path_to_uri(path), version: doc.lsp_version },
            content_changes: vec![lsp::TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: e.state.buffer.text(),
            }],
        });
    }

    fn schedule_sync(&mut self, cx: &mut Context<Self>) {
        self.sync_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SYNC_DELAY).await;
            this.update(cx, |this, cx| {
                let paths: Vec<PathBuf> = this.docs.keys().cloned().collect();
                for p in paths {
                    this.sync(&p, cx);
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
            EditorEvent::Format => self.format(&path, editor, cx),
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
        let client = self.client(&self.docs.get(path)?.server)?;
        let position = char_to_position(editor.read(cx).state.buffer.rope(), offset, client.encoding);
        Some((
            client,
            lsp::TextDocumentPositionParams {
                text_document: lsp::TextDocumentIdentifier { uri: path_to_uri(path) },
                position,
            },
        ))
    }

    fn hover(&mut self, path: &Path, editor: Entity<Editor>, offset: usize, cx: &mut Context<Self>) {
        let Some((client, pos)) = self.prepare(path, &editor, offset, cx) else { return };
        if client.capabilities.hover_provider.is_none() {
            return;
        }
        let request = client.request::<req::HoverRequest>(lsp::HoverParams {
            text_document_position_params: pos,
            work_done_progress_params: Default::default(),
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Some(hover)) = request.await {
                let text = hover_text(&hover.contents);
                editor.update(cx, |e, cx| e.show_hover(text, offset, cx)).ok();
            }
        })
        .detach();
    }

    fn definition(&mut self, path: &Path, editor: Entity<Editor>, offset: usize, cx: &mut Context<Self>) {
        let Some((client, pos)) = self.prepare(path, &editor, offset, cx) else {
            cx.emit(LspEvent::Notice(t("lsp.no_server").into(), false));
            return;
        };
        let encoding = client.encoding;
        let request = client.request::<req::GotoDefinition>(lsp::GotoDefinitionParams {
            text_document_position_params: pos,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        });
        cx.spawn(async move |this, cx| {
            let target = match request.await {
                Ok(Some(lsp::GotoDefinitionResponse::Scalar(l))) => Some((l.uri, l.range)),
                Ok(Some(lsp::GotoDefinitionResponse::Array(v))) => v.into_iter().next().map(|l| (l.uri, l.range)),
                Ok(Some(lsp::GotoDefinitionResponse::Link(v))) => {
                    v.into_iter().next().map(|l| (l.target_uri, l.target_selection_range))
                }
                _ => None,
            };
            this.update(cx, |_, cx| match target.and_then(|(u, r)| ember_lsp::uri_to_path(&u).map(|p| (p, r))) {
                Some((path, range)) => cx.emit(LspEvent::Open { path, range, encoding }),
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

    fn format(&mut self, path: &Path, editor: Entity<Editor>, cx: &mut Context<Self>) {
        self.sync(path, cx);
        let Some(client) = self.docs.get(path).and_then(|d| self.client(&d.server)) else {
            cx.emit(LspEvent::Notice(t("lsp.no_formatter").into(), false));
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
            this.update(cx, |_, cx| match result {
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
                    self.diagnostics.insert(path.clone(), (server.to_string(), p.diagnostics));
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
                "window/showMessage" => {
                    if let Ok(p) = ember_lsp::serde_json::from_value::<lsp::ShowMessageParams>(params)
                        && p.typ == lsp::MessageType::ERROR
                    {
                        cx.emit(LspEvent::Notice(format!("{server}: {}", p.message), true));
                    }
                }
                _ => {}
            },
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
        let Some(editor) = doc.editor.upgrade() else { return };
        let encoding = self.client(&doc.server).map_or(Encoding::Utf16, |c| c.encoding);
        let diags = self.diagnostics.get(path).map(|(_, d)| d.clone()).unwrap_or_default();
        editor.update(cx, |e, cx| {
            let rope = e.state.buffer.rope().clone();
            let marks = diags
                .into_iter()
                .map(|d| DiagnosticMark {
                    range: position_to_char(&rope, d.range.start, encoding)
                        ..position_to_char(&rope, d.range.end, encoding),
                    severity: match d.severity {
                        Some(lsp::DiagnosticSeverity::ERROR) => Severity::Error,
                        Some(lsp::DiagnosticSeverity::WARNING) => Severity::Warning,
                        _ => Severity::Info,
                    },
                    message: match &d.source {
                        Some(src) => format!("{} ({src})", d.message),
                        None => d.message,
                    },
                })
                .collect();
            e.set_diagnostics(marks, cx);
        });
    }

    /// (errors, warnings) across all files.
    pub fn diagnostic_counts(&self) -> (usize, usize) {
        let mut counts = (0, 0);
        for (_, diags) in self.diagnostics.values() {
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
    let insert =
        if item.insert_text_format == Some(lsp::InsertTextFormat::SNIPPET) { strip_snippet(&text) } else { text };
    CompletionEntry { label: item.label, detail: item.detail, insert }
}

#[cfg(test)]
mod tests {
    use super::*;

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
