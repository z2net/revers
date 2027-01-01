use crate::{process, protocol::{self, Message}, terminal::{self, Terminal, TerminalOffer}};
use anyhow::{Context, Result, bail, ensure};
use async_channel::{Receiver, Sender};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::BufReader;
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio::time::Instant;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct Limits {
    pub frame_bytes: usize,
    pub history_bytes: usize,
    pub terminal_bytes: usize,
    pub terminals: usize,
    pub control_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        // The ACP terminal example uses one MiB. JSON can expand each byte to a six-byte escape.
        let terminal_bytes = 1024 * 1024;
        let frame_bytes = 7 * terminal_bytes;
        Self {
            frame_bytes,
            history_bytes: frame_bytes,
            terminal_bytes,
            terminals: std::thread::available_parallelism().map_or(1, usize::from),
            control_timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub terminal: bool,
    pub limits: Limits,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionState {
    Starting,
    AuthenticationRequired,
    Ready,
    Prompting,
    Cancelling,
    Closing,
    Closed,
    Failed(String),
    Unknown(String),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug)]
pub enum Event {
    State(SessionState),
    Authenticate(Vec<Value>),
    Ready { session_id: String, load_supported: bool, settings: Value, replayed: bool },
    Sent(String),
    Update(Value),
    Permission { token: u64, tool_call: Value, options: Vec<PermissionOption> },
    BashPermission { token: u64, offer: TerminalOffer },
    DecisionClosed(u64),
    TerminalOutput { id: String, output: Value },
    Finished(String),
    Error(String),
}

pub struct Connection {
    commands: Sender<Action>,
    events: Receiver<Event>,
}

impl Connection {
    pub fn open(profile: Profile, root: PathBuf, reload: Option<String>) -> Result<Self> {
        ensure!(profile.executable.is_absolute(), "Harness executable must be an absolute path");
        ensure!(root.is_absolute(), "Session working directory must be an absolute path");
        let limits = &profile.limits;
        ensure!(limits.frame_bytes > 0 && limits.history_bytes > 0 && !limits.control_timeout.is_zero(),
            "ACP frame, history and timeout budgets must be positive");
        ensure!(Instant::now().checked_add(limits.control_timeout).is_some(),
            "ACP timeout exceeds this platform's timer range");
        ensure!(!profile.terminal || limits.terminals == 0 || limits.terminal_bytes <= limits.frame_bytes / 7,
            "Bash output budget must leave room for JSON encoding within the ACP frame budget");
        let (commands, actions) = async_channel::bounded(1);
        let (events_tx, events) = async_channel::bounded(1);
        std::thread::Builder::new().name("revers-acp".into()).spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = events_tx.send_blocking(Event::State(SessionState::Failed(error.to_string())));
                    return;
                }
            };
            runtime.block_on(run(profile, root, reload, actions, events_tx));
        }).context("Start ACP session worker")?;
        Ok(Self { commands, events })
    }

    pub fn events(&self) -> Receiver<Event> {
        self.events.clone()
    }

    pub fn prompt(&self, text: String) -> Result<()> {
        self.submit(Action::Prompt(text))
    }

    pub fn authenticate(&self, id: String) -> Result<()> {
        self.submit(Action::Authenticate(id))
    }

    pub fn configure(&self, id: String, value: Value) -> Result<()> {
        self.submit(Action::Configure { id, value })
    }

    pub fn set_mode(&self, id: String) -> Result<()> {
        self.submit(Action::Mode(id))
    }

    pub fn cancel(&self) -> Result<()> {
        self.submit(Action::Cancel)
    }

    pub fn close(&self) -> Result<()> {
        self.submit(Action::Close)
    }

    pub fn decide(&self, token: u64, decision: Option<String>) -> Result<()> {
        self.submit(Action::Decide { token, decision })
    }

    fn submit(&self, action: Action) -> Result<()> {
        match self.commands.try_send(action) {
            Ok(()) => Ok(()),
            Err(async_channel::TrySendError::Full(_)) => bail!("The session is still processing the previous action"),
            Err(async_channel::TrySendError::Closed(_)) => bail!("The session is disconnected"),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.commands.close();
        self.events.close();
    }
}

enum Action {
    Prompt(String),
    Authenticate(String),
    Configure { id: String, value: Value },
    Mode(String),
    Cancel,
    Close,
    Decide { token: u64, decision: Option<String> },
}

enum Operation {
    Initialize,
    Authenticate,
    New,
    Load,
    Prompt,
    Configure,
    Mode(String),
    Close,
}

struct Pending {
    id: u64,
    operation: Operation,
    deadline: Option<Instant>,
}

enum Decision {
    Tool { id: Value, options: Vec<PermissionOption> },
    Bash { id: Value, offer: TerminalOffer },
}

impl Decision {
    fn id(&self) -> &Value {
        match self {
            Self::Tool { id, .. } | Self::Bash { id, .. } => id,
        }
    }
}

struct Entry {
    task: Terminal,
    releasing: bool,
}

type TerminalReply = (Value, String, String, Result<Value>);

struct Session {
    limits: Limits,
    root: PathBuf,
    cwd: PathBuf,
    bash: Option<revers_bash::Bash>,
    reload: Option<String>,
    input: protocol::Reader<BufReader<ChildStdout>>,
    output: ChildStdin,
    events: Sender<Event>,
    next_id: u64,
    pending: Option<Pending>,
    decisions: BTreeMap<u64, Decision>,
    terminals: HashMap<String, Entry>,
    terminal_replies: JoinSet<TerminalReply>,
    terminal_request_ids: Vec<Value>,
    terminal_updates: Arc<Notify>,
    session_id: Option<String>,
    auth: Vec<Value>,
    capabilities: Value,
    settings: Value,
    auth_required: bool,
    cancelling: bool,
    closing: bool,
    done: bool,
}

async fn run(profile: Profile, cwd: PathBuf, reload: Option<String>, actions: Receiver<Action>, events: Sender<Event>) {
    let result = run_child(profile, cwd, reload, actions, events.clone()).await;
    let state = match result {
        Ok(state) => state,
        Err(error) => SessionState::Failed(format!("{error:#}")),
    };
    let _ = events.send(Event::State(state)).await;
}

async fn run_child(
    profile: Profile, cwd: PathBuf, reload: Option<String>, actions: Receiver<Action>, events: Sender<Event>,
) -> Result<SessionState> {
    let root = cwd.canonicalize().context("Resolve ACP working directory")?;
    ensure!(root.is_dir(), "ACP working directory is not a directory");
    let bash = if profile.terminal && profile.limits.terminals > 0 {
        match revers_bash::resolve_with(None) {
            Ok(bash) => Some(bash),
            Err(error) => {
                events.send(Event::Error(format!("Bash access unavailable: {error:#}"))).await?;
                None
            }
        }
    } else {
        None
    };
    let mut command = Command::new(&profile.executable);
    command.args(&profile.args).envs(&profile.env).current_dir(&cwd)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = process::spawn(command).context("Start selected ACP harness")?;
    let stdout = child.stdout().take().context("ACP stdout unavailable")?;
    let stdin = child.stdin().take().context("ACP stdin unavailable")?;
    let mut session = Session {
        input: protocol::Reader::new(BufReader::new(stdout), profile.limits.frame_bytes),
        output: stdin,
        root, cwd, bash, reload, events,
        limits: profile.limits, next_id: 0, pending: None, decisions: BTreeMap::new(),
        terminals: HashMap::new(), terminal_replies: JoinSet::new(), terminal_request_ids: Vec::new(),
        terminal_updates: Arc::new(Notify::new()),
        session_id: None, auth: Vec::new(), capabilities: Value::Null, settings: Value::Null,
        auth_required: false, cancelling: false, closing: false, done: false,
    };
    let result = session.run(actions).await;
    let uncertain = session.prompting();
    let shutdown = session.limits.control_timeout;
    let explicit_close = session.closing;
    session.stop_terminals();
    let _ = child.start_kill();
    let cleanup = tokio::time::timeout(shutdown, async {
        let (_, terminals) = tokio::join!(child.wait(), session.finish_terminals());
        terminals
    }).await;
    if matches!(cleanup, Err(_) | Ok(Err(_))) {
        let _ = session.emit(Event::Error("Process cleanup did not confirm exit".into())).await;
    }
    let state = match result {
        Ok(()) if uncertain => SessionState::Unknown("ACP disconnected before the prompt outcome was confirmed".into()),
        Ok(()) if explicit_close => SessionState::Closed,
        Ok(()) => SessionState::Failed("ACP harness closed its output".into()),
        Err(error) if uncertain => SessionState::Unknown(format!("Prompt outcome unknown: {error:#}")),
        Err(error) => SessionState::Failed(format!("{error:#}")),
    };
    Ok(state)
}

impl Session {
    async fn emit(&self, event: Event) -> Result<()> {
        self.events.send(event).await.context("ACP view closed")
    }

    async fn run(&mut self, actions: Receiver<Action>) -> Result<()> {
        self.request("initialize", json!({
            "protocolVersion": 1,
            "clientInfo": { "name": "revers", "version": env!("CARGO_PKG_VERSION") },
            "clientCapabilities": { "terminal": self.bash.is_some(), "fs": { "readTextFile": false, "writeTextFile": false } }
        }), Operation::Initialize).await?;
        while !self.done {
            let deadline = self.pending.as_ref().and_then(|pending| pending.deadline);
            tokio::select! {
                action = actions.recv() => match action {
                    Ok(action) => self.action(action).await?,
                    Err(_) => {
                        self.closing = true;
                        break;
                    }
                },
                _ = until(deadline) => bail!("ACP harness did not finish the pending control request before the timeout"),
                reply = self.terminal_replies.join_next(), if !self.terminal_replies.is_empty() => {
                    if let Some(reply) = reply {
                        self.terminal_reply(reply?).await?;
                    }
                },
                message = self.input.read() => match message? {
                    Some(message) => self.message(message).await?,
                    None => break,
                },
                _ = self.terminal_updates.notified() => self.publish_terminal_output().await?,
            }
        }
        Ok(())
    }

    fn id(&mut self) -> Result<u64> {
        let next = self.next_id;
        self.next_id = next.checked_add(1).context("ACP request ID space exhausted")?;
        Ok(next)
    }

    fn prompting(&self) -> bool {
        self.pending.as_ref().is_some_and(|request| matches!(request.operation, Operation::Prompt))
    }

    async fn send(&mut self, frame: Value) -> Result<()> {
        let bytes = protocol::encode(&frame, self.limits.frame_bytes)?;
        protocol::write(&mut self.output, &bytes, self.limits.control_timeout).await
    }

    async fn request(&mut self, method: &str, params: Value, operation: Operation) -> Result<()> {
        let id = self.id()?;
        let deadline = (!matches!(operation, Operation::Prompt))
            .then(|| Instant::now() + self.limits.control_timeout);
        let bytes = protocol::encode(&protocol::request(id, method, params), self.limits.frame_bytes)?;
        self.pending = Some(Pending { id, operation, deadline });
        protocol::write(&mut self.output, &bytes, self.limits.control_timeout).await
    }

    async fn start_session(&mut self) -> Result<()> {
        if let Some(id) = self.reload.take() {
            ensure!(self.capabilities["loadSession"] == true, "This harness does not support session/load");
            self.session_id = Some(id.clone());
            return self.request("session/load", json!({
                "sessionId": id, "cwd": self.cwd, "mcpServers": []
            }), Operation::Load).await;
        }
        self.request("session/new", json!({ "cwd": self.cwd, "mcpServers": [] }), Operation::New).await
    }

    async fn message(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Notification { method, params } if method == "session/update" => {
                if self.session_id.as_ref().is_some_and(|id| params["sessionId"] == id.as_str()) &&
                    params["update"].is_object()
                {
                    let mut update = params;
                    let update = update["update"].take();
                    match update["sessionUpdate"].as_str() {
                        Some("config_option_update") => self.settings["configOptions"] = update["configOptions"].clone(),
                        Some("current_mode_update") if self.settings["modes"].is_object() => {
                            self.settings["modes"]["currentModeId"] = update["currentModeId"].clone();
                        }
                        _ => {}
                    }
                    self.emit(Event::Update(update)).await?;
                }
                Ok(())
            }
            Message::Notification { .. } => Ok(()),
            Message::Request { id, method, params } => self.inbound(id, &method, params).await,
            Message::Result { id, result } => self.response(id, result).await,
        }
    }

    async fn response(&mut self, id: u64, result: std::result::Result<Value, Value>) -> Result<()> {
        if !self.pending.as_ref().is_some_and(|pending| pending.id == id) {
            bail!("Unexpected ACP response id {id}");
        }
        let operation = self.pending.take().expect("Matched pending request").operation;
        let payload = match result {
            Ok(payload) => payload,
            Err(error) => return self.response_error(operation, error).await,
        };
        match operation {
            Operation::Initialize => {
                ensure!(payload["protocolVersion"] == 1, "Unsupported ACP protocol version {}", payload["protocolVersion"]);
                self.capabilities = payload["agentCapabilities"].clone();
                self.auth = payload["authMethods"].as_array().cloned().unwrap_or_default();
                self.start_session().await?;
            }
            Operation::Authenticate => {
                self.auth_required = false;
                if self.session_id.is_some() && self.reload.is_none() {
                    self.emit(Event::State(SessionState::Ready)).await?;
                } else {
                    self.start_session().await?;
                }
            }
            Operation::New | Operation::Load => {
                let replayed = matches!(operation, Operation::Load);
                if !replayed {
                    self.session_id = Some(payload["sessionId"].as_str().filter(|id| !id.is_empty())
                        .context("ACP session/new returned no session ID")?.into());
                }
                self.settings = payload;
                self.emit(Event::Ready {
                    session_id: self.session_id.clone().context("ACP session unavailable")?,
                    load_supported: self.capabilities["loadSession"] == true,
                    settings: self.settings.clone(), replayed,
                }).await?;
                self.emit(Event::State(SessionState::Ready)).await?;
            }
            Operation::Prompt => {
                self.cancel_decisions().await?;
                self.cancelling = false;
                match payload["stopReason"].as_str() {
                    Some(reason) => self.emit(Event::Finished(reason.into())).await?,
                    None => self.emit(Event::Finished("Prompt outcome unknown: missing stopReason".into())).await?,
                }
                if self.closing {
                    self.close_session().await?;
                } else {
                    self.emit(Event::State(SessionState::Ready)).await?;
                }
            }
            Operation::Configure => {
                self.settings["configOptions"] = payload["configOptions"].clone();
                self.emit(Event::Update(json!({
                    "sessionUpdate": "config_option_update", "configOptions": self.settings["configOptions"]
                }))).await?;
            }
            Operation::Mode(mode) => {
                self.settings["modes"]["currentModeId"] = json!(mode);
                self.emit(Event::Update(json!({ "sessionUpdate": "current_mode_update", "currentModeId": mode }))).await?;
            }
            Operation::Close => self.done = true,
        }
        Ok(())
    }

    async fn response_error(&mut self, operation: Operation, error: Value) -> Result<()> {
        let message = error["message"].as_str().unwrap_or("Unknown ACP error");
        self.emit(Event::Error(format!("ACP {}: {message}", error["code"]))).await?;
        if matches!(operation, Operation::Prompt) {
            self.cancel_decisions().await?;
            self.cancelling = false;
            if self.closing {
                return self.close_session().await;
            }
        }
        if error["code"] == -32000 {
            self.auth_required = true;
            if matches!(operation, Operation::Load) {
                self.reload = self.session_id.take();
            }
            self.emit(Event::Authenticate(self.auth.clone())).await?;
            return self.emit(Event::State(SessionState::AuthenticationRequired)).await;
        }
        match operation {
            Operation::Prompt => self.emit(Event::State(SessionState::Ready)).await,
            Operation::Configure | Operation::Mode(_) => Ok(()),
            Operation::Close => {
                self.done = true;
                Ok(())
            }
            Operation::Authenticate => self.emit(Event::State(SessionState::AuthenticationRequired)).await,
            _ => bail!("{message}"),
        }
    }

    async fn action(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Prompt(text) if self.pending.is_none() && self.session_id.is_some() && !self.closing &&
                !self.auth_required =>
            {
                if text.trim().is_empty() {
                    return self.emit(Event::Error("Write a message before sending".into())).await;
                }
                let params = json!({ "sessionId": self.session_id, "prompt": [{ "type": "text", "text": text }] });
                if protocol::encode(&protocol::request(self.next_id, "session/prompt", params.clone()),
                    self.limits.frame_bytes).is_err()
                {
                    return self.emit(Event::Error("Prompt exceeds this session's frame budget".into())).await;
                }
                self.request("session/prompt", params, Operation::Prompt).await?;
                self.emit(Event::Sent(text)).await?;
                self.emit(Event::State(SessionState::Prompting)).await
            }
            Action::Authenticate(id) if self.pending.is_none() && self.auth_required && self.auth.iter().any(|method| {
                method["id"] == id.as_str() && matches!(method["type"].as_str(), None | Some("agent"))
            }) => {
                self.emit(Event::State(SessionState::Starting)).await?;
                self.request("authenticate", json!({ "methodId": id }), Operation::Authenticate).await
            }
            Action::Configure { id, value } if self.pending.is_none() && self.session_id.is_some() &&
                !self.auth_required =>
            {
                if !config_value(&self.settings["configOptions"], &id, &value) {
                    return self.emit(Event::Error("Configuration option or value is no longer available".into())).await;
                }
                let mut params = json!({ "sessionId": self.session_id, "configId": id, "value": value });
                if value.is_boolean() {
                    params["type"] = json!("boolean");
                }
                self.request("session/set_config_option", params, Operation::Configure).await
            }
            Action::Mode(id) if self.pending.is_none() && self.session_id.is_some() && !self.auth_required => {
                if !self.settings["modes"]["availableModes"].as_array()
                    .is_some_and(|modes| modes.iter().any(|mode| mode["id"] == id.as_str()))
                {
                    return self.emit(Event::Error("Mode is no longer available".into())).await;
                }
                self.request("session/set_mode", json!({ "sessionId": self.session_id, "modeId": id }),
                    Operation::Mode(id)).await
            }
            Action::Cancel if self.prompting() => self.cancel_prompt().await,
            Action::Close if self.prompting() => {
                self.closing = true;
                self.cancel_prompt().await
            }
            Action::Close => {
                self.closing = true;
                self.close_session().await
            }
            Action::Decide { token, decision } => self.decide(token, decision).await,
            _ => self.emit(Event::Error("Action unavailable in this ACP session state".into())).await,
        }
    }

    async fn cancel_prompt(&mut self) -> Result<()> {
        if self.cancelling {
            return Ok(());
        }
        self.cancelling = true;
        self.stop_terminals();
        if let Some(pending) = self.pending.as_mut() {
            pending.deadline = Some(Instant::now() + self.limits.control_timeout);
        }
        self.send(protocol::notification("session/cancel", json!({ "sessionId": self.session_id }))).await?;
        self.cancel_decisions().await?;
        self.emit(Event::State(SessionState::Cancelling)).await
    }

    async fn close_session(&mut self) -> Result<()> {
        self.emit(Event::State(SessionState::Closing)).await?;
        self.cancel_decisions().await?;
        self.stop_terminals();
        if self.pending.is_none() && self.session_id.is_some() &&
            (self.capabilities["sessionCapabilities"]["close"].is_object() ||
                self.capabilities["sessionCapabilities"]["close"] == true)
        {
            self.request("session/close", json!({ "sessionId": self.session_id }), Operation::Close).await
        } else {
            self.done = true;
            Ok(())
        }
    }

    async fn cancel_decisions(&mut self) -> Result<()> {
        let pending = std::mem::take(&mut self.decisions);
        for (token, decision) in pending {
            let frame = match decision {
                Decision::Tool { id, .. } => cancelled(id),
                Decision::Bash { id, .. } => protocol::error(id, -32001, "Bash command cancelled"),
            };
            self.send(frame).await?;
            self.emit(Event::DecisionClosed(token)).await?;
        }
        Ok(())
    }

    async fn inbound(&mut self, id: Value, method: &str, params: Value) -> Result<()> {
        if self.decisions.values().any(|decision| *decision.id() == id) || self.terminal_request_ids.contains(&id) {
            bail!("ACP harness reused a pending request id");
        }
        if method != "session/request_permission" && !method.starts_with("terminal/") {
            return self.send(protocol::error(id, -32601, "Method unavailable")).await;
        }
        if method.starts_with("terminal/") && self.bash.is_none() {
            return self.send(protocol::error(id, -32601, "Terminal capability unavailable")).await;
        }
        if !self.session_id.as_ref().is_some_and(|session| params["sessionId"] == session.as_str()) {
            return self.send(protocol::error(id, -32602, "Session ID does not belong to this connection")).await;
        }
        match method {
            "session/request_permission" => {
                if !self.prompting() || self.cancelling || self.closing ||
                    self.decisions.len() >= self.limits.terminals.max(1)
                {
                    return self.send(cancelled(id)).await;
                }
                let options: Vec<PermissionOption> = match serde_json::from_value(params["options"].clone()) {
                    Ok(options) => options,
                    Err(_) => return self.send(protocol::error(id, -32602, "Invalid permission options")).await,
                };
                let token = self.id()?;
                self.decisions.insert(token, Decision::Tool { id, options: options.clone() });
                self.emit(Event::Permission { token, tool_call: params["toolCall"].clone(), options }).await
            }
            "terminal/create" => self.offer_terminal(id, params).await,
            "terminal/output" | "terminal/wait_for_exit" | "terminal/kill" | "terminal/release" => {
                self.terminal_action(id, method, &params).await
            }
            _ => self.send(protocol::error(id, -32601, "Terminal method unavailable")).await,
        }
    }

    async fn offer_terminal(&mut self, id: Value, params: Value) -> Result<()> {
        let offers = self.decisions.values().filter(|decision| matches!(decision, Decision::Bash { .. })).count();
        if !self.prompting() || self.cancelling || self.closing || self.terminals.len() + offers >= self.limits.terminals {
            return self.send(protocol::error(id, -32001, "Bash unavailable for this turn or terminal budget exhausted")).await;
        }
        let Some(bash) = self.bash.as_ref() else {
            return self.send(protocol::error(id, -32601, "Terminal capability unavailable")).await;
        };
        let offer = match TerminalOffer::from_request(params, bash, &self.root, self.limits.terminal_bytes) {
            Ok(offer) => offer,
            Err(error) => return self.send(protocol::error(id, -32602, format!("{error:#}"))).await,
        };
        let token = self.id()?;
        self.decisions.insert(token, Decision::Bash { id, offer: offer.clone() });
        self.emit(Event::BashPermission { token, offer }).await
    }

    async fn decide(&mut self, token: u64, choice: Option<String>) -> Result<()> {
        let Some(decision) = self.decisions.remove(&token) else {
            return Ok(());
        };
        let frame = match decision {
            Decision::Tool { id, options } => {
                if let Some(option_id) = choice.filter(|choice| options.iter().any(|option| option.option_id == *choice)) {
                    protocol::success(id, json!({ "outcome": { "outcome": "selected", "optionId": option_id } }))
                } else {
                    cancelled(id)
                }
            }
            Decision::Bash { id, offer } if choice.as_deref() == Some("run") => {
                match Terminal::spawn(offer, &self.root, self.limits.control_timeout, self.terminal_updates.clone()) {
                    Ok(task) => {
                        let terminal_id = Uuid::new_v4().to_string();
                        self.terminals.insert(terminal_id.clone(), Entry { task, releasing: false });
                        protocol::success(id, json!({ "terminalId": terminal_id }))
                    }
                    Err(error) => protocol::error(id, -32603, format!("{error:#}")),
                }
            }
            Decision::Bash { id, .. } => protocol::error(id, -32001, "Bash execution declined"),
        };
        self.send(frame).await?;
        self.emit(Event::DecisionClosed(token)).await
    }

    async fn terminal_action(&mut self, id: Value, method: &str, params: &Value) -> Result<()> {
        let terminal_id = params["terminalId"].as_str().unwrap_or_default();
        let Some(entry) = self.terminals.get_mut(terminal_id).filter(|entry| !entry.releasing) else {
            return self.send(protocol::error(id, -32602, "Unknown or released terminal ID")).await;
        };
        if method == "terminal/output" {
            let frame = match entry.task.snapshot() {
                Ok(output) => {
                    self.emit(Event::TerminalOutput { id: terminal_id.into(), output: output.clone() }).await?;
                    let frame = protocol::success(id.clone(), output);
                    if protocol::encode(&frame, self.limits.frame_bytes).is_ok() {
                        frame
                    } else {
                        protocol::error(id, -32603, "Terminal output exceeds the ACP frame budget")
                    }
                }
                Err(error) => protocol::error(id, -32603, format!("{error:#}")),
            };
            return self.send(frame).await;
        }
        // A terminal can concurrently have a wait, a kill and a release request.
        if self.terminal_request_ids.len() >= self.limits.terminals.saturating_mul(3) {
            return self.send(protocol::error(id, -32001, "Terminal wait budget exhausted")).await;
        }
        if matches!(method, "terminal/kill" | "terminal/release") {
            entry.task.stop();
        }
        entry.releasing = method == "terminal/release";
        let exit = entry.task.exit.clone();
        self.terminal_request_ids.push(id.clone());
        let terminal_id = terminal_id.to_owned();
        let method = method.to_owned();
        self.terminal_replies.spawn(async move { (id, terminal_id, method, terminal::wait(exit).await) });
        Ok(())
    }

    async fn terminal_reply(&mut self, (id, terminal_id, method, result): TerminalReply) -> Result<()> {
        self.terminal_request_ids.retain(|pending| *pending != id);
        let snapshot = self.terminals.get(&terminal_id).and_then(|entry| entry.task.snapshot().ok());
        if method == "terminal/release" {
            self.terminals.remove(&terminal_id);
        }
        if let Some(output) = snapshot {
            self.emit(Event::TerminalOutput { id: terminal_id, output }).await?;
        }
        match result {
            Ok(status) if method == "terminal/wait_for_exit" => self.send(protocol::success(id, status)).await,
            Ok(_) => self.send(protocol::success(id, json!({}))).await,
            Err(error) => self.send(protocol::error(id, -32603, format!("{error:#}"))).await,
        }
    }

    async fn publish_terminal_output(&self) -> Result<()> {
        for (id, entry) in &self.terminals {
            if entry.task.take_update() {
                let event = match entry.task.snapshot() {
                    Ok(output) => Event::TerminalOutput { id: id.clone(), output },
                    Err(error) => Event::Error(format!("Bash: {error:#}")),
                };
                self.emit(event).await?;
            }
        }
        Ok(())
    }

    fn stop_terminals(&self) {
        for entry in self.terminals.values() {
            entry.task.stop();
        }
    }

    async fn finish_terminals(&self) -> Result<()> {
        for entry in self.terminals.values() {
            terminal::wait(entry.task.exit.clone()).await?;
        }
        Ok(())
    }
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn cancelled(id: Value) -> Value {
    protocol::success(id, json!({ "outcome": { "outcome": "cancelled" } }))
}

fn config_value(options: &Value, id: &str, value: &Value) -> bool {
    let Some(option) = options.as_array().and_then(|options| options.iter().find(|option| option["id"] == id)) else {
        return false;
    };
    if option["type"] == "boolean" {
        return value.is_boolean();
    }
    value.is_string() && option["options"].as_array().is_some_and(|items| items.iter().any(|item| {
        item["value"] == *value || item["options"].as_array()
            .is_some_and(|group| group.iter().any(|item| item["value"] == *value))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_command_queue_does_not_replace_the_pending_action() {
        let (commands, actions) = async_channel::bounded(1);
        let (_, events) = async_channel::bounded(1);
        let connection = Connection { commands, events };
        connection.prompt("first".into()).unwrap();
        let error = connection.prompt("second".into()).unwrap_err();
        assert!(error.to_string().contains("previous action"));
        assert!(matches!(actions.try_recv().unwrap(), Action::Prompt(text) if text == "first"));
        connection.cancel().unwrap();
        assert!(matches!(actions.try_recv().unwrap(), Action::Cancel));
    }
}
