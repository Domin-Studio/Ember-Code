//! A JSON-RPC client for one language server.

use crate::position::Encoding;
use crate::transport::{read_message, write_message};
use futures::channel::oneshot;
use lsp_types::notification::Notification;
use lsp_types::request::Request;
use lsp_types::{
    ClientCapabilities, CompletionClientCapabilities, CompletionItemCapability, GeneralClientCapabilities,
    HoverClientCapabilities, InitializeParams, InitializeResult, MarkupKind, PositionEncodingKind,
    PublishDiagnosticsClientCapabilities, ServerCapabilities, TextDocumentClientCapabilities,
    TextDocumentSyncClientCapabilities, WindowClientCapabilities, WorkspaceFolder,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// The server answered with an error.
    Rpc { code: i64, message: String },
    /// The server exited or the connection broke.
    Disconnected(String),
    /// The response didn't match the expected type.
    Decode(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Rpc { message, .. } => write!(f, "{message}"),
            ClientError::Disconnected(why) => write!(f, "the language server stopped: {why}"),
            ClientError::Decode(e) => write!(f, "unexpected response from the language server: {e}"),
        }
    }
}

impl std::error::Error for ClientError {}

/// Notifications (and the end of the connection) from the server.
#[derive(Debug, Clone)]
pub enum ServerNotification {
    Notification {
        method: String,
        params: Value,
    },
    /// The connection closed; `stderr` holds the server's last error output.
    Exited {
        stderr: String,
    },
    /// The server asks the editor to apply a `WorkspaceEdit`; answer with
    /// [`Client::respond`] and this `id`.
    ApplyEdit {
        id: Value,
        params: Value,
    },
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, ClientError>>>>>;
type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

pub struct Client {
    writer: Writer,
    next_id: AtomicI64,
    pending: Pending,
    child: Option<Child>,
    pub capabilities: ServerCapabilities,
    pub encoding: Encoding,
    /// Answers to `workspace/configuration` (set before initializing).
    configuration: Arc<Mutex<Option<Value>>>,
}

/// Replies to requests the server sends to us. We answer everything so a
/// server never waits forever; nothing here changes files.
fn answer_server_request(method: &str, params: &Value, configuration: Option<&Value>) -> Value {
    match method {
        // The configured settings for each item (its `section` of them when
        // asked for one), else `null`: "use your defaults".
        "workspace/configuration" => {
            let items = params.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
            Value::Array(
                items
                    .iter()
                    .map(|item| match (configuration, item.get("section").and_then(Value::as_str)) {
                        (Some(c), Some(section)) if !section.is_empty() => {
                            section.split('.').try_fold(c, |v, k| v.get(k)).cloned().unwrap_or(Value::Null)
                        }
                        (Some(c), _) => c.clone(),
                        (None, _) => Value::Null,
                    })
                    .collect(),
            )
        }
        "workspace/workspaceFolders" => Value::Null,
        // registerCapability, workDoneProgress/create, showMessageRequest, …
        _ => Value::Null,
    }
}

impl Client {
    /// Starts `command` and connects to it over stdio.
    pub fn spawn(
        command: &Path,
        args: &[String],
        cwd: &Path,
        on_notification: impl Fn(ServerNotification) + Send + Sync + 'static,
    ) -> std::io::Result<Client> {
        let mut cmd = Command::new(command);
        cmd.args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        // Keep the tail of stderr to explain a server that fails to start.
        let tail = Arc::new(Mutex::new(String::new()));
        // Signalled when stderr is fully read, so an exit report includes it.
        let (stderr_done, stderr_done_rx) = std::sync::mpsc::channel::<()>();
        {
            let tail = tail.clone();
            std::thread::Builder::new().name("lsp-stderr".into()).spawn(move || {
                let _done = stderr_done; // dropped (= signalled) when this thread ends
                let mut buf = [0u8; 4096];
                let mut stderr = stderr;
                while let Ok(n) = stderr.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
                    t.push_str(&String::from_utf8_lossy(&buf[..n]));
                    let len = t.len();
                    if len > 4000 {
                        let cut = t.char_indices().map(|(i, _)| i).find(|&i| i >= len - 4000).unwrap_or(0);
                        t.drain(..cut);
                    }
                }
            })?;
        }
        let mut client = Self::connect_with(stdout, stdin, tail, Some(stderr_done_rx), on_notification);
        client.child = Some(child);
        Ok(client)
    }

    /// Connects over arbitrary streams (used by tests with an in-process server).
    pub fn connect(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        stderr_tail: Arc<Mutex<String>>,
        on_notification: impl Fn(ServerNotification) + Send + Sync + 'static,
    ) -> Client {
        Self::connect_with(reader, writer, stderr_tail, None, on_notification)
    }

    fn connect_with(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        stderr_tail: Arc<Mutex<String>>,
        stderr_done: Option<std::sync::mpsc::Receiver<()>>,
        on_notification: impl Fn(ServerNotification) + Send + Sync + 'static,
    ) -> Client {
        let writer: Writer = Arc::new(Mutex::new(Box::new(writer)));
        let pending: Pending = Arc::default();
        let configuration: Arc<Mutex<Option<Value>>> = Arc::default();
        {
            let (writer, pending, configuration) = (writer.clone(), pending.clone(), configuration.clone());
            std::thread::Builder::new()
                .name("lsp-reader".into())
                .spawn(move || {
                    let mut reader = BufReader::new(reader);
                    while let Ok(Some(msg)) = read_message(&mut reader) {
                        let id = msg.get("id").cloned();
                        let method = msg.get("method").and_then(Value::as_str).map(str::to_string);
                        match (id, method) {
                            // Response to one of our requests.
                            (Some(id), None) => {
                                let Some(id) = id.as_i64() else { continue };
                                let tx = pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                                if let Some(tx) = tx {
                                    let result = match msg.get("error") {
                                        Some(e) => Err(ClientError::Rpc {
                                            code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                                            message: e
                                                .get("message")
                                                .and_then(Value::as_str)
                                                .unwrap_or("error")
                                                .to_string(),
                                        }),
                                        None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                                    };
                                    let _ = tx.send(result);
                                }
                            }
                            // The server wants edits applied: the editor answers.
                            (Some(id), Some(method)) if method == "workspace/applyEdit" => {
                                on_notification(ServerNotification::ApplyEdit {
                                    id,
                                    params: msg.get("params").cloned().unwrap_or(Value::Null),
                                })
                            }
                            // Other requests from the server.
                            (Some(id), Some(method)) => {
                                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                                let config = configuration.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                let result = answer_server_request(&method, &params, config.as_ref());
                                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                                {
                                    let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
                                    let _ = write_message(&mut *w, &reply);
                                }
                                // The editor acts on some requests after we've answered.
                                if method == "workspace/diagnostic/refresh"
                                    || method == "workspace/semanticTokens/refresh"
                                    || method == "workspace/inlayHint/refresh"
                                {
                                    on_notification(ServerNotification::Notification { method, params });
                                }
                            }
                            (None, Some(method)) => on_notification(ServerNotification::Notification {
                                method,
                                params: msg.get("params").cloned().unwrap_or(Value::Null),
                            }),
                            (None, None) => {}
                        }
                    }
                    // Let the stderr reader catch up (bounded), so the report says why.
                    if let Some(done) = stderr_done {
                        let _ = done.recv_timeout(std::time::Duration::from_secs(2));
                    }
                    // Fail every waiting request, then report the exit.
                    let stderr = stderr_tail.lock().map(|s| s.clone()).unwrap_or_default();
                    for (_, tx) in pending.lock().unwrap_or_else(|e| e.into_inner()).drain() {
                        let _ = tx.send(Err(ClientError::Disconnected(last_line(&stderr))));
                    }
                    on_notification(ServerNotification::Exited { stderr });
                })
                .expect("spawn lsp reader thread");
        }
        Client {
            writer,
            next_id: AtomicI64::new(1),
            pending,
            child: None,
            capabilities: ServerCapabilities::default(),
            encoding: Encoding::Utf16,
            configuration,
        }
    }

    fn send(&self, msg: &Value) -> Result<(), ClientError> {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        write_message(&mut *w, msg).map_err(|e| ClientError::Disconnected(e.to_string()))
    }

    /// Sends a request; the returned future resolves with the typed result.
    pub fn request<R: Request>(
        &self,
        params: R::Params,
    ) -> impl std::future::Future<Output = Result<R::Result, ClientError>> + use<R> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        let sent = serde_json::to_value(params)
            .map_err(|e| ClientError::Decode(e.to_string()))
            .and_then(|p| self.send(&json!({"jsonrpc": "2.0", "id": id, "method": R::METHOD, "params": p})));
        if sent.is_err() {
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        }
        async move {
            sent?;
            let value = rx.await.map_err(|_| ClientError::Disconnected("connection closed".into()))??;
            serde_json::from_value(value).map_err(|e| ClientError::Decode(e.to_string()))
        }
    }

    /// Answers a request the server sent (see [`ServerNotification::ApplyEdit`]).
    pub fn respond(&self, id: Value, result: Value) {
        let _ = self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn notify<N: Notification>(&self, params: N::Params) {
        if let Ok(p) = serde_json::to_value(params) {
            let _ = self.send(&json!({"jsonrpc": "2.0", "method": N::METHOD, "params": p}));
        }
    }

    /// The `initialize` handshake. Offers UTF-8 positions (falls back to UTF-16).
    /// What to answer when the server asks for its settings (`workspace/configuration`).
    pub fn set_configuration(&self, configuration: Option<Value>) {
        *self.configuration.lock().unwrap_or_else(|e| e.into_inner()) = configuration;
    }

    pub fn initialize_params(root: &Path, name: &str) -> InitializeParams {
        let uri = crate::uri::path_to_uri(root);
        #[allow(deprecated)] // root_uri is deprecated but many servers still read it
        InitializeParams {
            process_id: Some(std::process::id()),
            root_uri: Some(uri.clone()),
            workspace_folders: Some(vec![WorkspaceFolder { uri, name: name.to_string() }]),
            client_info: Some(lsp_types::ClientInfo {
                name: "Ember Code".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            capabilities: ClientCapabilities {
                general: Some(GeneralClientCapabilities {
                    position_encodings: Some(vec![PositionEncodingKind::UTF8, PositionEncodingKind::UTF16]),
                    ..Default::default()
                }),
                text_document: Some(TextDocumentClientCapabilities {
                    synchronization: Some(TextDocumentSyncClientCapabilities {
                        did_save: Some(true),
                        ..Default::default()
                    }),
                    hover: Some(HoverClientCapabilities {
                        content_format: Some(vec![MarkupKind::PlainText, MarkupKind::Markdown]),
                        ..Default::default()
                    }),
                    completion: Some(CompletionClientCapabilities {
                        completion_item: Some(CompletionItemCapability {
                            snippet_support: Some(false),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    publish_diagnostics: Some(PublishDiagnosticsClientCapabilities::default()),
                    // Pull diagnostics (LSP 3.17), which some servers use instead of pushing.
                    diagnostic: Some(lsp_types::DiagnosticClientCapabilities::default()),
                    references: Some(lsp_types::DynamicRegistrationClientCapabilities::default()),
                    // Nested symbols (classes with their methods) for Go to Symbol.
                    document_symbol: Some(lsp_types::DocumentSymbolClientCapabilities {
                        hierarchical_document_symbol_support: Some(true),
                        ..Default::default()
                    }),
                    rename: Some(lsp_types::RenameClientCapabilities::default()),
                    semantic_tokens: Some(lsp_types::SemanticTokensClientCapabilities {
                        dynamic_registration: None,
                        requests: lsp_types::SemanticTokensClientCapabilitiesRequests {
                            range: None,
                            full: Some(lsp_types::SemanticTokensFullOptions::Bool(true)),
                        },
                        token_types: {
                            use lsp_types::SemanticTokenType as T;
                            vec![
                                T::NAMESPACE,
                                T::TYPE,
                                T::CLASS,
                                T::ENUM,
                                T::INTERFACE,
                                T::STRUCT,
                                T::TYPE_PARAMETER,
                                T::PARAMETER,
                                T::VARIABLE,
                                T::PROPERTY,
                                T::ENUM_MEMBER,
                                T::EVENT,
                                T::FUNCTION,
                                T::METHOD,
                                T::MACRO,
                                T::KEYWORD,
                                T::MODIFIER,
                                T::COMMENT,
                                T::STRING,
                                T::NUMBER,
                                T::REGEXP,
                                T::OPERATOR,
                                T::DECORATOR,
                            ]
                        },
                        token_modifiers: {
                            use lsp_types::SemanticTokenModifier as M;
                            vec![
                                M::DECLARATION,
                                M::DEFINITION,
                                M::READONLY,
                                M::STATIC,
                                M::DEPRECATED,
                                M::ABSTRACT,
                                M::ASYNC,
                                M::MODIFICATION,
                                M::DOCUMENTATION,
                                M::DEFAULT_LIBRARY,
                            ]
                        },
                        formats: vec![lsp_types::TokenFormat::RELATIVE],
                        overlapping_token_support: Some(false),
                        multiline_token_support: Some(false),
                        server_cancel_support: Some(true),
                        // The grammar's highlighting stays; the server's is drawn over it.
                        augments_syntax_tokens: Some(true),
                    }),
                    inlay_hint: Some(lsp_types::InlayHintClientCapabilities::default()),
                    signature_help: Some(lsp_types::SignatureHelpClientCapabilities {
                        signature_information: Some(lsp_types::SignatureInformationSettings {
                            documentation_format: Some(vec![MarkupKind::PlainText, MarkupKind::Markdown]),
                            parameter_information: Some(lsp_types::ParameterInformationSettings {
                                label_offset_support: Some(true),
                            }),
                            active_parameter_support: Some(true),
                        }),
                        ..Default::default()
                    }),
                    code_action: Some(lsp_types::CodeActionClientCapabilities {
                        code_action_literal_support: Some(lsp_types::CodeActionLiteralSupport {
                            code_action_kind: lsp_types::CodeActionKindLiteralSupport {
                                value_set: [
                                    "",
                                    "quickfix",
                                    "refactor",
                                    "refactor.extract",
                                    "refactor.inline",
                                    "refactor.rewrite",
                                    "source",
                                    "source.organizeImports",
                                ]
                                .iter()
                                .map(|k| k.to_string())
                                .collect(),
                            },
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                workspace: Some(lsp_types::WorkspaceClientCapabilities {
                    apply_edit: Some(true),
                    // Go to Symbol in Workspace.
                    symbol: Some(lsp_types::WorkspaceSymbolClientCapabilities::default()),
                    // We answer workspace/configuration (with the server's settings, if any).
                    configuration: Some(true),
                    diagnostic: Some(lsp_types::DiagnosticWorkspaceClientCapabilities { refresh_support: Some(true) }),
                    semantic_tokens: Some(lsp_types::SemanticTokensWorkspaceClientCapabilities {
                        refresh_support: Some(true),
                    }),
                    inlay_hint: Some(lsp_types::InlayHintWorkspaceClientCapabilities { refresh_support: Some(true) }),
                    workspace_edit: Some(lsp_types::WorkspaceEditClientCapabilities {
                        document_changes: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                window: Some(WindowClientCapabilities { work_done_progress: Some(true), ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// Records what the server said it can do.
    pub fn set_initialized(&mut self, result: InitializeResult) {
        self.encoding = match &result.capabilities.position_encoding {
            Some(e) if *e == PositionEncodingKind::UTF8 => Encoding::Utf8,
            _ => Encoding::Utf16,
        };
        self.capabilities = result.capabilities;
        self.notify::<lsp_types::notification::Initialized>(lsp_types::InitializedParams {});
    }

    /// Polite shutdown; the process is killed when the client is dropped anyway.
    pub fn shutdown(&self) {
        // `request` sends immediately; we don't wait for the reply.
        drop(self.request::<lsp_types::request::Shutdown>(()));
        self.notify::<lsp_types::notification::Exit>(());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn last_line(s: &str) -> String {
    s.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("it exited").to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::mpsc;

    /// One end of an in-memory byte pipe.
    pub struct PipeReader {
        rx: mpsc::Receiver<Vec<u8>>,
        buf: Vec<u8>,
    }
    pub struct PipeWriter(mpsc::Sender<Vec<u8>>);

    pub fn pipe() -> (PipeWriter, PipeReader) {
        let (tx, rx) = mpsc::channel();
        (PipeWriter(tx), PipeReader { rx, buf: Vec::new() })
    }

    impl Read for PipeReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.buf.is_empty() {
                match self.rx.recv() {
                    Ok(b) => self.buf = b,
                    Err(_) => return Ok(0),
                }
            }
            let n = out.len().min(self.buf.len());
            out[..n].copy_from_slice(&self.buf[..n]);
            self.buf.drain(..n);
            Ok(n)
        }
    }

    impl Write for PipeWriter {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.send(b.to_vec()).map_err(|_| std::io::Error::other("closed"))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A tiny fake server: answers `initialize`, echoes hover, errors on
    /// unknown methods, and asks the client for configuration once.
    pub fn fake_server(on_notification: impl Fn(ServerNotification) + Send + Sync + 'static) -> Client {
        let (to_server, server_in) = pipe();
        let (server_out, from_server) = pipe();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server_in);
            let mut out = server_out;
            let mut asked = false;
            while let Ok(Some(msg)) = read_message(&mut reader) {
                let method = msg["method"].as_str().unwrap_or("").to_string();
                let id = msg.get("id").cloned();
                let reply = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
                match method.as_str() {
                    "initialize" => {
                        write_message(
                            &mut out,
                            &reply(json!({"capabilities": {"positionEncoding": "utf-8", "hoverProvider": true}})),
                        )
                        .unwrap();
                    }
                    "initialized" if !asked => {
                        asked = true;
                        let req = json!({"jsonrpc": "2.0", "id": 900, "method": "workspace/configuration", "params": {"items": [{}, {}]}});
                        write_message(&mut out, &req).unwrap();
                        let diag = json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                            "params": {"uri": "file:///x.rs", "diagnostics": []}});
                        write_message(&mut out, &diag).unwrap();
                    }
                    "textDocument/hover" => {
                        write_message(
                            &mut out,
                            &reply(json!({"contents": {"kind": "plaintext", "value": "fn main()"}})),
                        )
                        .unwrap();
                    }
                    "shutdown" => write_message(&mut out, &reply(Value::Null)).unwrap(),
                    "exit" => break,
                    _ if id.is_some() && msg.get("method").is_some() => {
                        let err = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}});
                        write_message(&mut out, &err).unwrap();
                    }
                    _ => {
                        // A response from the client (to our configuration request) or a notification.
                        if msg.get("id") == Some(&json!(900)) {
                            assert_eq!(msg["result"], json!([null, null]), "client answers configuration requests");
                        }
                    }
                }
            }
        });
        Client::connect(from_server, to_server, Arc::default(), on_notification)
    }

    #[test]
    fn handshake_requests_errors_and_notifications() {
        let (tx, rx) = mpsc::channel();
        let mut client = fake_server(move |n| {
            let _ = tx.send(n);
        });
        let init = futures::executor::block_on(
            client.request::<lsp_types::request::Initialize>(Client::initialize_params(Path::new("/proj"), "proj")),
        )
        .unwrap();
        client.set_initialized(init);
        assert_eq!(client.encoding, Encoding::Utf8, "server chose UTF-8");

        let hover =
            futures::executor::block_on(client.request::<lsp_types::request::HoverRequest>(lsp_types::HoverParams {
                text_document_position_params: lsp_types::TextDocumentPositionParams {
                    text_document: lsp_types::TextDocumentIdentifier {
                        uri: crate::path_to_uri(Path::new("/proj/a.rs")),
                    },
                    position: lsp_types::Position { line: 0, character: 0 },
                },
                work_done_progress_params: Default::default(),
            }))
            .unwrap()
            .unwrap();
        assert!(matches!(hover.contents, lsp_types::HoverContents::Markup(m) if m.value == "fn main()"));

        let err = futures::executor::block_on(client.request::<lsp_types::request::Formatting>(
            lsp_types::DocumentFormattingParams {
                text_document: lsp_types::TextDocumentIdentifier { uri: crate::path_to_uri(Path::new("/proj/a.rs")) },
                options: Default::default(),
                work_done_progress_params: Default::default(),
            },
        ))
        .unwrap_err();
        assert_eq!(err.to_string(), "method not found");

        match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
            ServerNotification::Notification { method, .. } => assert_eq!(method, "textDocument/publishDiagnostics"),
            other => panic!("{other:?}"),
        }
        client.shutdown();
        match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
            ServerNotification::Exited { .. } => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_server_that_fails_to_start_reports_why() {
        // A "server" that prints an error and exits immediately.
        #[cfg(windows)]
        let (cmd, args) = ("cmd.exe", vec!["/c".to_string(), "echo rust-analyzer is not installed 1>&2".to_string()]);
        #[cfg(not(windows))]
        let (cmd, args) = ("/bin/sh", vec!["-c".to_string(), "echo rust-analyzer is not installed >&2".to_string()]);
        let (tx, rx) = mpsc::channel();
        let path = crate::find_executable(cmd).unwrap();
        let client = Client::spawn(&path, &args, &std::env::temp_dir(), move |n| {
            let _ = tx.send(n);
        })
        .unwrap();
        let err = futures::executor::block_on(
            client.request::<lsp_types::request::Initialize>(Client::initialize_params(&std::env::temp_dir(), "t")),
        )
        .unwrap_err();
        assert!(matches!(err, ClientError::Disconnected(_)), "{err}");
        let exited = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(
            matches!(exited, ServerNotification::Exited { ref stderr } if stderr.contains("not installed")),
            "{exited:?}"
        );
    }

    #[test]
    fn configuration_answers_whole_settings_or_a_section() {
        let config = json!({"validate": "on", "eslint": {"run": "onType"}});
        let ask =
            |items: Value| answer_server_request("workspace/configuration", &json!({"items": items}), Some(&config));
        assert_eq!(ask(json!([{"scopeUri": "file:///a"}])), json!([config]));
        assert_eq!(ask(json!([{"section": "eslint.run"}, {"section": "missing"}])), json!(["onType", null]));
        let none = answer_server_request("workspace/configuration", &json!({"items": [{}, {}]}), None);
        assert_eq!(none, json!([null, null]));
    }
}
