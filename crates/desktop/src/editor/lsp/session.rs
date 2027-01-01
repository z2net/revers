use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use async_channel::{Receiver, Sender};
use lsp_types::{InitializeResult, Position, PublishDiagnosticsParams, ServerCapabilities, TextDocumentSyncCapability};
use lsp_types::{TextDocumentSyncKind, TextDocumentSyncSaveOptions};
use process_wrap::tokio::{CommandWrap, KillOnDrop};
use serde_json::{Value, json};
use tokio::io::{AsyncWrite, BufReader};
use tokio::process::Command;
use tokio::sync::{oneshot, watch};
use tokio::time::{Instant, timeout, timeout_at};

use super::documents::{self, Documents, Encoding};
use super::transport::{self, MAX_FRAME_BYTES};

const PROCESS_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Config {
    pub(super) server: PathBuf,
    pub(super) root: PathBuf,
    pub(super) language: &'static str,
    root_uri: String,
}

impl Config {
    pub(super) fn validate(server: &Path, root: &Path, language: &'static str) -> Result<Self> {
        let server = server.canonicalize().context("Cannot resolve the selected server")?;
        let root = root.canonicalize().context("Cannot resolve the selected project folder")?;
        ensure!(root.is_dir() && server.is_file(), "Choose a server executable and a project folder");
        ensure!(!server.starts_with(&root), "Choose a server executable outside the project folder");
        let root_uri = documents::uri(&root)?;
        documents::uri(&server)?;
        validate_binary(&server)?;
        Ok(Self { server, root, language, root_uri })
    }

    fn rust_analyzer(&self) -> bool {
        self.language == "rust" && self.server.file_stem().and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case("rust-analyzer"))
    }

    fn workspace_folder(&self) -> Value {
        let name = self.root.file_name().unwrap_or(self.root.as_os_str()).to_string_lossy();
        json!({"uri": self.root_uri, "name": name})
    }

    fn options(&self) -> Value {
        if self.rust_analyzer() {
            json!({
                "cargo": {"buildScripts": {"enable": false}, "autoreload": false, "metadataExtraArgs": ["--offline"]},
                "procMacro": {"enable": false},
                "checkOnSave": false
            })
        } else {
            Value::Null
        }
    }

    fn command(&self) -> Result<CommandWrap> {
        let approved = Self::validate(&self.server, &self.root, self.language)?;
        ensure!(approved.server == self.server && approved.root == self.root, "Approved language server paths changed");
        let mut command = Command::new(&self.server);
        command.current_dir(self.server.parent().context("Missing language server directory")?)
            .env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for key in ["PATH", "HOME", "USERPROFILE", "SystemRoot", "SystemDrive", "TEMP", "TMP", "LANG", "LC_ALL",
            "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "CARGO_HOME", "RUSTUP_HOME"]
        {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        if self.rust_analyzer() {
            command.env("CARGO_NET_OFFLINE", "true");
        }
        let mut command = CommandWrap::from(command);
        command.wrap(KillOnDrop);
        #[cfg(windows)]
        {
            use process_wrap::tokio::{CreationFlags, JobObject};
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            command.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(JobObject);
        }
        #[cfg(unix)]
        command.wrap(process_wrap::tokio::ProcessGroup::leader());
        Ok(command)
    }
}

fn validate_binary(path: &Path) -> Result<()> {
    let mut signature = [0; 4];
    let mut file = File::open(path).context("Cannot read the selected executable")?;
    file.read_exact(&mut signature).context("Cannot read the selected executable header")?;
    #[cfg(windows)]
    ensure!(signature.starts_with(b"MZ") && path.extension().and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe")), "Choose a native .exe language server");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let magic = u32::from_be_bytes(signature);
        ensure!(file.metadata()?.permissions().mode() & 0o111 != 0 && (
            signature == *b"\x7fELF" || matches!(magic, 0xfeed_face | 0xfeed_facf | 0xcefa_edfe
                | 0xcffa_edfe | 0xcafe_babe | 0xcafe_babf | 0xbeba_feca | 0xbfba_feca)
        ), "Choose a native executable language server");
    }
    Ok(())
}

pub(super) struct Session {
    pub(super) documents: watch::Sender<Documents>,
    pub(super) requests: Sender<Request>,
    stop: Option<oneshot::Sender<()>>,
}

impl Session {
    pub(super) fn start(config: Config) -> Result<(Self, Receiver<Event>)> {
        let (documents, incoming_documents) = watch::channel(Documents::new());
        let (requests, incoming_requests) = async_channel::bounded(1);
        let (outgoing, events) = async_channel::bounded(1);
        let (stop, stopping) = oneshot::channel();
        std::thread::Builder::new().name("language-server".into()).spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread().enable_all().build()
                .context("Start language server runtime")
                .and_then(|runtime| runtime.block_on(run(
                    config, incoming_documents, incoming_requests, &outgoing, stopping,
                )));
            let _ = outgoing.send_blocking(Event::Finished(result.map_err(|error| error.to_string())));
        }).context("Start language server worker")?;
        Ok((Self { documents, requests, stop: Some(stop) }, events))
    }

    pub(super) fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

pub(super) struct Request {
    pub(super) method: &'static str,
    pub(super) uri: String,
    pub(super) version: i32,
    pub(super) params: Value,
}

pub(super) enum Event {
    Ready(Box<ServerCapabilities>, Encoding),
    Diagnostics(PublishDiagnosticsParams),
    DocumentRejected(String, i32),
    Reply(Result<Value, String>),
    Finished(Result<(), String>),
}

#[derive(Clone, Copy)]
struct Sync {
    incremental: bool,
    include_save_text: Option<bool>,
}

impl Sync {
    fn supported(capabilities: &ServerCapabilities) -> Result<Self> {
        let (kind, include_save_text) = match &capabilities.text_document_sync {
            Some(TextDocumentSyncCapability::Kind(kind)) => (*kind, None),
            Some(TextDocumentSyncCapability::Options(options)) if options.open_close == Some(true) => {
                let save = match options.save.as_ref() {
                    Some(TextDocumentSyncSaveOptions::Supported(true)) => Some(false),
                    Some(TextDocumentSyncSaveOptions::SaveOptions(options)) => Some(options.include_text.unwrap_or(false)),
                    _ => None,
                };
                (options.change.unwrap_or(TextDocumentSyncKind::NONE), save)
            }
            _ => return Err(anyhow!("Server does not support synchronizing Source buffers")),
        };
        ensure!(kind == TextDocumentSyncKind::FULL || kind == TextDocumentSyncKind::INCREMENTAL,
            "Server does not support synchronizing changed Source buffers");
        Ok(Self { incremental: kind == TextDocumentSyncKind::INCREMENTAL, include_save_text })
    }
}

async fn run(
    config: Config, documents: watch::Receiver<Documents>, requests: Receiver<Request>, events: &Sender<Event>,
    mut stop: oneshot::Receiver<()>,
) -> Result<()> {
    let mut command = config.command()?;
    if !matches!(stop.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
        return Ok(());
    }
    let mut child = command.spawn().context("Cannot launch the selected language server")?;
    let stdin = child.stdin().take().context("Language server stdin is unavailable")?;
    let stdout = child.stdout().take().context("Language server stdout is unavailable")?;
    let mut stderr = child.stderr().take().context("Language server stderr is unavailable")?;
    let (frames, incoming) = async_channel::bounded(1);
    tokio::spawn(async move {
        let mut stdout = BufReader::new(stdout);
        loop {
            let frame = transport::receive(&mut stdout).await;
            let terminal = !matches!(&frame, Ok(Some(_)));
            if frames.send(frame).await.is_err() || terminal {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
    });
    let mut protocol = Protocol { stdin, incoming, config };
    let result = protocol.serve(documents, requests, events, &mut stop).await;
    drop(protocol);
    if result.is_err() {
        let _ = child.start_kill();
    }
    match timeout(PROCESS_TIMEOUT, child.wait()).await {
        Ok(exit) => {
            exit.context("Cannot wait for the language server")?;
            result
        }
        Err(_) => {
            child.start_kill().context("Cannot stop the language server")?;
            timeout(PROCESS_TIMEOUT, child.wait()).await.context("Language server did not stop")??;
            result
        }
    }
}

struct Protocol<W> {
    stdin: W,
    incoming: Receiver<Result<Option<Value>>>,
    config: Config,
}

impl<W: AsyncWrite + Unpin> Protocol<W> {
    async fn serve(
        &mut self, mut documents: watch::Receiver<Documents>, requests: Receiver<Request>, events: &Sender<Event>,
        stop: &mut oneshot::Receiver<()>,
    ) -> Result<()> {
        let initialize = self.initialize();
        let capabilities = tokio::select! {
            biased;
            _ = &mut *stop => return Err(anyhow!("Stopped before language server initialization")),
            result = timeout(PROCESS_TIMEOUT, initialize) => result.context("Language server initialization timed out")??,
        };
        let encoding = Encoding::negotiated(capabilities.position_encoding.clone())?;
        let sync = Sync::supported(&capabilities)?;
        self.notify("initialized", json!({})).await?;
        events.send(Event::Ready(Box::new(capabilities), encoding)).await?;
        let mut published = Documents::new();
        let mut pending = None;
        let mut id = 0_i32;
        loop {
            let deadline = pending.map(|(_, at)| at);
            if deadline.is_some_and(|at| Instant::now() >= at) {
                self.notify("$/cancelRequest", json!({"id": id})).await?;
                pending = None;
                events.send(Event::Reply(Err("The language server did not answer the request.".into()))).await?;
                continue;
            }
            let incoming = self.incoming.clone();
            tokio::select! {
                _ = &mut *stop => break,
                request = requests.recv(), if pending.is_none() => {
                    let request = match request {
                        Ok(request) => request,
                        Err(_) => break,
                    };
                    let current = documents.borrow_and_update().clone();
                    self.sync_documents(&mut published, &current, sync, encoding, events).await?;
                    if published.get(&request.uri).is_none_or(|doc| doc.version != request.version) {
                        events.send(Event::Reply(Err("The source changed before the request was sent.".into()))).await?;
                        continue;
                    }
                    id = id.checked_add(1).context("Language server request IDs exhausted")?;
                    self.write(json!({"jsonrpc": "2.0", "id": id, "method": request.method, "params": request.params}))
                        .await?;
                    pending = Some((id, Instant::now() + PROCESS_TIMEOUT));
                }
                message = incoming.recv() => {
                    let message = message.context("Language server output closed")??
                        .context("Language server exited")?;
                    if let Some(reply) = self.message(message, events).await? {
                        if pending.is_some_and(|(id, _)| reply.get("id").and_then(Value::as_i64) == Some(id.into())) {
                            pending = None;
                            events.send(Event::Reply(response(reply))).await?;
                        }
                    }
                }
                changed = documents.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let current = documents.borrow_and_update().clone();
                    self.sync_documents(&mut published, &current, sync, encoding, events).await?;
                }
                _ = request_deadline(deadline) => {}
            }
        }

        timeout(PROCESS_TIMEOUT, async {
            for uri in published.keys() {
                self.notify("textDocument/didClose", json!({"textDocument": {"uri": uri}})).await?;
            }
            self.write(json!({"jsonrpc": "2.0", "id": -1, "method": "shutdown"})).await?;
            self.await_response(-1).await?;
            self.write(json!({"jsonrpc": "2.0", "method": "exit"})).await
        }).await.context("Language server shutdown timed out")?
    }

    async fn initialize(&mut self) -> Result<ServerCapabilities> {
        self.write(json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "processId": std::process::id(),
                "clientInfo": {"name": "Revers"},
                "rootUri": self.config.root_uri,
                "workspaceFolders": [self.config.workspace_folder()],
                "initializationOptions": self.config.options(),
                "capabilities": {
                    "general": {"positionEncodings": ["utf-16", "utf-8", "utf-32"]},
                    "workspace": {"configuration": true, "workspaceFolders": true, "applyEdit": false,
                        "workspaceEdit": {"documentChanges": true}},
                    "textDocument": {
                        "synchronization": {"didSave": true},
                        "completion": {"completionItem": {"snippetSupport": false, "insertReplaceSupport": true}},
                        "definition": {"linkSupport": true},
                        "hover": {"contentFormat": ["plaintext", "markdown"]},
                        "publishDiagnostics": {"versionSupport": true},
                        "rename": {"prepareSupport": true}
                    }
                }
            }
        })).await?;
        let result: InitializeResult = serde_json::from_value(self.await_response(0).await?)
            .context("Invalid language server capabilities")?;
        Ok(result.capabilities)
    }

    async fn await_response(&mut self, id: i64) -> Result<Value> {
        loop {
            let message = self.incoming.recv().await.context("Language server pipe closed")??
                .context("Language server exited")?;
            if let Some(method) = message.get("method").and_then(Value::as_str) {
                if let Some(id) = message.get("id") {
                    self.server_request(id, method, message.get("params")).await?;
                }
            } else if message.get("id").and_then(Value::as_i64) == Some(id) {
                return response(message).map_err(|error| anyhow!(error));
            }
        }
    }

    async fn message(&mut self, mut message: Value, events: &Sender<Event>) -> Result<Option<Value>> {
        let Some(method) = message.get("method").and_then(Value::as_str) else { return Ok(Some(message)) };
        if let Some(id) = message.get("id") {
            self.server_request(id, method, message.get("params")).await?;
        } else if method == "textDocument/publishDiagnostics" {
            if let Some(params) = message.get_mut("params").map(Value::take) {
                if let Ok(params) = serde_json::from_value(params) {
                    events.send(Event::Diagnostics(params)).await?;
                }
            }
        }
        Ok(None)
    }

    async fn server_request(&mut self, id: &Value, method: &str, params: Option<&Value>) -> Result<()> {
        let result = match method {
            "workspace/workspaceFolders" => json!([self.config.workspace_folder()]),
            "workspace/configuration" => {
                let options = self.config.options();
                let items = params.and_then(|params| params.get("items")).and_then(Value::as_array);
                let values = items.into_iter().flatten().map(|item| {
                    let Some(section) = item.get("section").and_then(Value::as_str) else { return Value::Null };
                    let Some(section) = section.strip_prefix("rust-analyzer") else { return Value::Null };
                    if let Some(section) = section.strip_prefix('.') {
                        section.split('.').try_fold(&options, |value, key| value.get(key)).cloned().unwrap_or_default()
                    } else if section.is_empty() {
                        options.clone()
                    } else {
                        Value::Null
                    }
                }).collect();
                Value::Array(values)
            }
            "workspace/applyEdit" => json!({"applied": false, "failureReason": "Revers requires explicit preview"}),
            "window/showDocument" => json!({"success": false}),
            _ => return self.write(json!({
                "jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Unsupported client request"}
            })).await,
        };
        self.write(json!({"jsonrpc": "2.0", "id": id, "result": result})).await
    }

    async fn sync_documents(
        &mut self, published: &mut Documents, now: &Documents, sync: Sync, encoding: Encoding,
        events: &Sender<Event>,
    ) -> Result<()> {
        let closed: Vec<_> = published.iter().filter(|(uri, before)| {
            now.get(*uri).is_none_or(|after| before.identity != after.identity)
        }).map(|(uri, _)| uri.clone()).collect();
        for uri in closed {
            self.notify("textDocument/didClose", json!({"textDocument": {"uri": uri}})).await?;
            published.remove(&uri);
        }

        for (uri, after) in now {
            let before = published.get(uri);
            if before.is_none_or(|doc| doc.version != after.version) {
                let text = after.text.to_string();
                if !fits_document(&text) {
                    if published.remove(uri).is_some() {
                        self.notify("textDocument/didClose", json!({"textDocument": {"uri": uri}})).await?;
                    }
                    events.send(Event::DocumentRejected(uri.clone(), after.version)).await?;
                    continue;
                }
                if let Some(before) = before {
                    let mut change = json!({"text": text});
                    if sync.incremental {
                        change["range"] = json!({
                            "start": Position::new(0, 0), "end": encoding.position(&before.text, before.text.len())?
                        });
                    }
                    self.notify("textDocument/didChange", json!({
                        "textDocument": {"uri": uri, "version": after.version}, "contentChanges": [change]
                    })).await?;
                } else {
                    self.notify("textDocument/didOpen", json!({
                        "textDocument": {"uri": uri, "version": after.version, "languageId": self.config.language, "text": text}
                    })).await?;
                }
            }
            if let (Some(include_text), Some((saved_at, text))) = (sync.include_save_text, after.save.as_ref()) {
                if before.and_then(|doc| doc.save.as_ref()).is_none_or(|(previous, _)| previous != saved_at) {
                    let mut params = json!({"textDocument": {"uri": uri}});
                    if include_text && fits_document(text) {
                        params["text"] = json!(text.as_ref());
                    }
                    self.notify("textDocument/didSave", params).await?;
                }
            }
            published.insert(uri.clone(), after.clone());
        }
        Ok(())
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.write(json!({"jsonrpc": "2.0", "method": method, "params": params})).await
    }

    async fn write(&mut self, message: Value) -> Result<()> {
        timeout(PROCESS_TIMEOUT, transport::send(&mut self.stdin, &message)).await
            .context("Language server input timed out")?
    }
}

fn fits_document(text: &str) -> bool {
    // Reserve room within the same transport budget for the URI and JSON-RPC envelope.
    if text.len() > MAX_FRAME_BYTES / 2 || text.as_bytes().iter().enumerate().any(|(index, &byte)| {
        byte == b'\r' && text.as_bytes().get(index + 1) != Some(&b'\n')
    }) {
        return false;
    }
    text.bytes().map(|byte| match byte {
        b'\t' | b'\r' | b'\n' | b'"' | b'\\' => 2,
        0..=31 => 6,
        _ => 1,
    }).sum::<usize>() <= MAX_FRAME_BYTES / 2
}

fn response(mut message: Value) -> Result<Value, String> {
    if let Some(error) = message.get("error") {
        return Err(error.get("message").and_then(Value::as_str).unwrap_or("Language server request failed").into());
    }
    message.get_mut("result").map(Value::take).ok_or_else(|| "Language server reply has no result.".into())
}

async fn request_deadline(deadline: Option<Instant>) {
    if let Some(deadline) = deadline {
        let _ = timeout_at(deadline, std::future::pending::<()>()).await;
    } else {
        std::future::pending().await
    }
}
