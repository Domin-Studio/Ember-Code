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
    References(Vec<Reference>),
    /// Titles of the available code actions (choose with `choose_code_action`).
    CodeActions(Vec<String>),
    /// Edits to apply across files (rename, code actions, server requests).
    ApplyEdit {
        edits: ember_lsp::FileEdits,
        encoding: Encoding,
    },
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
    editor: WeakEntity<Editor>,
    server: String,
    language_id: String,
    synced_version: Option<u64>,
    /// The text the server last saw, to send only what changed.
    synced_text: Option<ropey::Rope>,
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
    /// The last code actions offered: server, its encoding, the actions.
    code_actions: Option<(String, Encoding, Vec<lsp::CodeActionOrCommand>)>,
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
            code_actions: None,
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
                synced_text: None,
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
        let (text, version, rope) = editor.update(cx, |e, _| {
            e.set_completion_triggers(triggers);
            e.set_signature_triggers(signature_triggers);
            (e.state.buffer.text(), e.state.buffer.version(), e.state.buffer.rope().clone())
        });
        doc.lsp_version = 1;
        doc.synced_version = Some(version);
        doc.synced_text = Some(rope);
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
        let rope = e.state.buffer.rope().clone();
        // Only the changed part when the server accepts that, else the whole text.
        let change = match &doc.synced_text {
            Some(old) if wants_incremental(client) => {
                match ember_lsp::incremental_change(old, &rope, client.encoding) {
                    Some(c) => c,
                    None => return,
                }
            }
            _ => lsp::TextDocumentContentChangeEvent { range: None, range_length: None, text: rope.to_string() },
        };
        doc.synced_text = Some(rope);
        doc.lsp_version += 1;
        client.notify::<notif::DidChangeTextDocument>(lsp::DidChangeTextDocumentParams {
            text_document: lsp::VersionedTextDocumentIdentifier { uri: path_to_uri(path), version: doc.lsp_version },
            content_changes: vec![change],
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
            EditorEvent::References(offset) => self.references(&path, editor, *offset, cx),
            EditorEvent::CodeActions => self.code_actions_at(&path, editor, cx),
            EditorEvent::SignatureHelp(offset) => self.signature_help(&path, editor, *offset, cx),
            EditorEvent::Rename(_) => {} // the workspace asks for the new name, then calls `rename`
            EditorEvent::CursorMoved(_) | EditorEvent::ToggleBreakpoint(_) | EditorEvent::EditBreakpoint(_) => {}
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
            .filter_map(|(p, d)| d.editor.upgrade().map(|e| (p.clone(), e.read(cx).state.buffer.rope().clone())))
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
    fn code_actions_at(&mut self, path: &Path, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let sel = editor.read(cx).state.selections().primary();
        let Some((client, pos)) = self.prepare(path, &editor, sel.start(), cx) else {
            cx.emit(LspEvent::Notice(t("lsp.no_server").into(), false));
            return;
        };
        if client.capabilities.code_action_provider.is_none() {
            cx.emit(LspEvent::Notice(t("lsp.no_code_actions").into(), false));
            return;
        }
        let encoding = client.encoding;
        let server = self.docs.get(path).map(|d| d.server.clone()).unwrap_or_default();
        let end = char_to_position(editor.read(cx).state.buffer.rope(), sel.end(), encoding);
        let range = lsp::Range { start: pos.position, end };
        let diagnostics: Vec<lsp::Diagnostic> = self
            .diagnostics
            .get(path)
            .map(|(_, ds)| {
                ds.iter()
                    .filter(|d| d.range.start.line <= range.end.line && d.range.end.line >= range.start.line)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let request = client.request::<req::CodeActionRequest>(lsp::CodeActionParams {
            text_document: pos.text_document,
            range,
            context: lsp::CodeActionContext {
                diagnostics,
                only: None,
                trigger_kind: Some(lsp::CodeActionTriggerKind::INVOKED),
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        });
        cx.spawn(async move |this, cx| {
            let actions = request.await.ok().flatten().unwrap_or_default();
            this.update(cx, |this, cx| {
                if actions.is_empty() {
                    cx.emit(LspEvent::Notice(t("lsp.no_code_actions").into(), false));
                    return;
                }
                let titles = actions
                    .iter()
                    .map(|a| match a {
                        lsp::CodeActionOrCommand::Command(c) => c.title.clone(),
                        lsp::CodeActionOrCommand::CodeAction(a) => a.title.clone(),
                    })
                    .collect();
                this.code_actions = Some((server, encoding, actions));
                cx.emit(LspEvent::CodeActions(titles));
            })
            .ok();
        })
        .detach();
    }

    /// Runs the code action picked from the last list: its edit, then its command.
    pub fn choose_code_action(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((server, encoding, actions)) = self.code_actions.take() else { return };
        let Some(client) = self.client(&server) else { return };
        match actions.into_iter().nth(ix) {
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
    let insert =
        if item.insert_text_format == Some(lsp::InsertTextFormat::SNIPPET) { strip_snippet(&text) } else { text };
    CompletionEntry { label: item.label, detail: item.detail, insert }
}

#[cfg(test)]
mod tests {
    use super::*;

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
