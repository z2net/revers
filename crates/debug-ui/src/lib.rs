mod dump;
mod environment;
mod live;
mod render;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context as _, ensure};
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use revers_debug::{Breakpoint, Connection, Control, Incoming, Launch, Phase, Session};
use revers_environments::{SessionControl, SessionStatus};

pub use environment::DebugDestination;

pub enum DebugAction {
    OpenSource(PathBuf, u32),
    ShowAddress(PathBuf, u64, String),
}

pub struct DebugPanel {
    root: PathBuf,
    adapter: Entity<InputState>,
    runtime: Entity<InputState>,
    program: Entity<InputState>,
    args: Entity<InputState>,
    source: Entity<InputState>,
    line: Entity<InputState>,
    byte_count: Entity<InputState>,
    points: BTreeMap<PathBuf, BTreeSet<u32>>,
    session: Option<Session>,
    connection: Option<Connection>,
    historical: Option<usize>,
    opening: bool,
    status: String,
    task: Option<Task<()>>,
    environment: environment::GuestDebug,
    dump: dump::MemoryDump,
    live: live::LiveMemory,
}

impl EventEmitter<DebugAction> for DebugPanel {}

#[derive(Clone, Copy)]
pub enum DebugKeyCommand {
    Start, Continue, Pause, StepOver, StepInto, StepOut, Stop,
}

impl DebugKeyCommand {
    fn control(self) -> Option<Control> {
        match self {
            Self::Continue => Some(Control::Continue),
            Self::Pause => Some(Control::Pause),
            Self::StepOver => Some(Control::Next),
            Self::StepInto => Some(Control::StepIn),
            Self::StepOut => Some(Control::StepOut),
            Self::Start | Self::Stop => None,
        }
    }
}

impl Drop for DebugPanel {
    fn drop(&mut self) {
        if self.environment.attempt.is_some() && let Some(session) = self.session.take() {
            std::thread::spawn(move || drop(session));
        }
    }
}

impl DebugPanel {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let default = std::env::var_os("REVERS_DAP").map(PathBuf::from).or_else(known_adapter);
        Self {
            root,
            adapter: cx.new(|cx| InputState::new(window, cx).placeholder("Absolute LLDB DAP path")
                .default_value(default.map_or_else(String::new, |path| path.display().to_string()))),
            runtime: cx.new(|cx| InputState::new(window, cx).placeholder("Optional adapter runtime directory")
                .default_value(std::env::var_os("REVERS_DAP_RUNTIME").map_or_else(
                    String::new, |path| path.to_string_lossy().into_owned(),
                ))),
            program: cx.new(|cx| InputState::new(window, cx).placeholder("Absolute program path")),
            args: cx.new(|cx| InputState::new(window, cx).placeholder("Arguments as a JSON array").default_value("[]")),
            source: cx.new(|cx| InputState::new(window, cx).placeholder("Absolute source file path")),
            line: cx.new(|cx| InputState::new(window, cx).placeholder("Line")),
            byte_count: cx.new(|cx| InputState::new(window, cx).placeholder("Byte count")),
            points: BTreeMap::new(), session: None, connection: None, historical: None,
            opening: false, status: String::new(), task: None,
            environment: environment::GuestDebug::new(window, cx),
            dump: dump::MemoryDump::new(window, cx),
            live: live::LiveMemory::new(window, cx),
        }
    }

    pub fn set_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.root != root {
            self.cancel_environment_review(cx);
            self.invalidate_environment_source();
        }
        self.root = root;
        cx.notify();
    }

    pub fn set_program(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.running() {
            self.program.update(cx, |input, cx| input.set_value(path.display().to_string(), window, cx));
        }
    }

    pub fn running(&self) -> bool {
        self.opening || self.connection.is_some() || self.environment.busy()
    }

    pub fn keyboard_phase(&self) -> (bool, bool, bool) {
        let phase = self.session.as_ref().map(|session| &session.phase);
        (self.running(), phase == Some(&Phase::Running), phase == Some(&Phase::Stopped) && self.historical.is_none())
    }

    pub fn key_command_enabled(&self, command: DebugKeyCommand) -> bool {
        match command {
            DebugKeyCommand::Start => !self.running() && self.historical.is_none()
                && !matches!(&self.environment.destination, DebugDestination::Unavailable { .. }),
            DebugKeyCommand::Stop => self.connection.is_some() || self.environment_starting()
                || matches!(self.environment_session().as_ref().map(SessionControl::status),
                    Some(SessionStatus::Starting | SessionStatus::Running | SessionStatus::Unconfirmed(_))),
            _ => self.historical.is_none() && command.control().is_some_and(|control| {
                self.session.as_ref().is_some_and(|session| session.controlled_thread(control).is_some())
            }),
        }
    }

    pub fn key_command(&mut self, command: DebugKeyCommand, window: &mut Window, cx: &mut Context<Self>) {
        if !self.key_command_enabled(command) {
            return;
        }
        match command {
            DebugKeyCommand::Start => self.launch(window, cx),
            DebugKeyCommand::Stop if self.connection.is_none() => self.stop_environment(cx),
            DebugKeyCommand::Stop => self.disconnect(window, cx),
            _ => {
                if let Some(control) = command.control() {
                    self.control(control, cx);
                }
            }
        }
    }

    pub fn review_launch_from_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.key_command_enabled(DebugKeyCommand::Start)
            && matches!(&self.environment.destination, DebugDestination::Isolated(_))
        {
            self.prepare_environment(window, cx);
        }
    }

    fn choose(&self, input: Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        let directory = input == self.runtime || input == self.environment.cwd;
        let review = self.environment.revision;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: !directory, directories: directory, multiple: false, prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) if review == this.environment.revision
                    && (input == this.source || !this.running()) => {
                    if let Some(path) = paths.first() {
                        input.update(cx, |input, cx| input.set_value(path.display().to_string(), window, cx));
                    }
                }
                Ok(Err(error)) => this.fail(error.to_string(), cx),
                _ => {}
            });
        }).detach();
    }

    fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        match &self.environment.destination {
            DebugDestination::Local => {}
            DebugDestination::Isolated(_) => return self.prepare_environment(window, cx),
            DebugDestination::Unavailable { reason, .. } => return self.fail(reason.clone(), cx),
        }
        let args = match serde_json::from_str::<Vec<String>>(&self.args.read(cx).value()) {
            Ok(args) => args,
            Err(error) => return self.fail(format!("Expected arguments as a JSON array of strings: {error}"), cx),
        };
        let launch = Launch {
            adapter: PathBuf::from(self.adapter.read(cx).value().as_str()),
            runtime: {
                let value = self.runtime.read(cx).value();
                (!value.is_empty()).then(|| PathBuf::from(value.as_str()))
            },
            program: PathBuf::from(self.program.read(cx).value().as_str()),
            cwd: self.root.clone(), args,
        };
        let points = self.session_points();
        let start = cx.background_spawn(async move {
            let launch = launch.validate()?;
            let connection = Connection::spawn(&launch)?;
            Ok::<_, anyhow::Error>((connection, Session::new(launch, points)))
        });
        self.status.clear();
        self.reset_dump(window, cx);
        self.clear_live(window, cx);
        self.historical = None;
        self.clear_session(cx);
        self.environment.attempt = None;
        self.opening = true;
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = start.await;
            let receiver = this.update_in(cx, |this, _, cx| {
                this.opening = false;
                let result = match result {
                    Ok((connection, session)) => {
                        let events = connection.events();
                        this.connection = Some(connection);
                        this.session = Some(session);
                        this.flush();
                        Some(events)
                    }
                    Err(error) => { this.status = format!("{error:#}"); None }
                };
                cx.notify();
                result
            }).ok().flatten();
            if let Some(receiver) = receiver {
                while let Ok(message) = receiver.recv().await {
                    let active = this.update_in(cx, |this, _, cx| this.ingest(message, cx)).unwrap_or(false);
                    if !active { break; }
                }
            }
        }));
        cx.notify();
    }

    fn session_points(&self) -> BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>> {
        self.points.iter().map(|(path, lines)| {
            (path.clone(), lines.iter().map(|line| (*line, Breakpoint::default())).collect())
        }).collect()
    }

    fn clear_session(&mut self, cx: &Context<Self>) {
        if let Some(session) = self.session.take() && self.environment.attempt.is_some() {
            cx.background_spawn(async move { drop(session) }).detach();
        }
    }

    fn ingest(&mut self, incoming: Incoming, cx: &mut Context<Self>) -> bool {
        let (Some(session), Some(connection)) = (&mut self.session, &mut self.connection) else { return false };
        let error = match incoming {
            Incoming::Message(message) => session.ingest(message).err().map(|error| error.to_string()),
            Incoming::Broken(error) => Some(error),
        };
        if let Some(mut error) = error {
            if let Some(status) = connection.exit_status() {
                error.push_str(&format!(" · {status}"));
            }
            let stderr = connection.stderr();
            if !stderr.is_empty() {
                error.push_str(&format!(" · {stderr}"));
            }
            session.lost(error);
        }
        self.flush();
        self.stop_environment_if_disconnected(cx);
        self.refresh_dump(cx);
        self.refresh_live(cx);
        cx.notify();
        self.connection.is_some()
    }

    fn flush(&mut self) {
        let (Some(session), Some(connection)) = (&mut self.session, &self.connection) else { return };
        if session.phase.live() {
            for message in session.take_outgoing() {
                if let Err(error) = connection.send(message) {
                    session.lost(format!("{error:#}"));
                    break;
                }
            }
        }
        if !session.phase.live() {
            self.connection = None;
        }
    }

    fn control(&mut self, control: Control, cx: &mut Context<Self>) {
        if self.historical.is_none() {
            self.apply(cx, |session| session.control(control));
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>, update: impl FnOnce(&mut Session)) {
        if let Some(session) = self.session.as_mut() {
            update(session);
            self.flush();
            self.stop_environment_if_disconnected(cx);
            self.refresh_dump(cx);
            self.refresh_live(cx);
            cx.notify();
        }
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.environment.attempt.is_some() {
            self.stop_environment(cx);
            return;
        }
        if self.session.as_ref().is_some_and(|session| session.phase == Phase::Disconnecting) {
            if let Some(session) = &mut self.session {
                session.lost("Adapter stopped before confirming disconnect".into());
            }
            self.connection = None;
            self.refresh_dump(cx);
            self.refresh_live(cx);
            cx.notify();
            return;
        }
        self.apply(cx, Session::disconnect);
        window.refresh();
    }

    fn add_breakpoint(&mut self, cx: &mut Context<Self>) {
        let result = (|| {
            let path = PathBuf::from(self.source.read(cx).value().as_str());
            ensure!(path.is_absolute(), "The source path must be absolute");
            let path = dunce::canonicalize(path).context("Cannot open source file")?;
            ensure!(path.is_file() && path.to_str().is_some(), "Choose a UTF-8 source file path");
            let line: u32 = self.line.read(cx).value().parse().context("Enter a line number")?;
            ensure!(line > 0, "Line numbers start at one");
            Ok::<_, anyhow::Error>((path, line))
        })();
        match result {
            Ok((path, line)) => self.change_point(path, line, true, cx),
            Err(error) => self.fail(format!("{error:#}"), cx),
        }
    }

    pub fn toggle_source_breakpoint(&mut self, path: PathBuf, line: u32, cx: &mut Context<Self>) {
        let path = dunce::simplified(&path).to_path_buf();
        let enabled = !self.points.get(&path).is_some_and(|lines| lines.contains(&line));
        self.change_point(path, line, enabled, cx);
    }

    fn change_point(&mut self, path: PathBuf, line: u32, enabled: bool, cx: &mut Context<Self>) {
        if self.opening || self.running() && self.connection.is_none() {
            return;
        }
        let lines = self.points.entry(path.clone()).or_default();
        if enabled {
            lines.insert(line);
        } else {
            lines.remove(&line);
        }
        self.status.clear();
        self.apply(cx, |session| session.set_breakpoint(path, line, enabled));
        cx.notify();
    }

    fn read_memory(&mut self, cx: &mut Context<Self>) {
        let result = (|| {
            ensure!(self.historical.is_none(), "Select the live stop to read memory");
            let count = self.byte_count.read(cx).value().parse().context("Enter a byte count")?;
            self.session.as_mut().context("Start the debugger first")?.read_memory(count)
        })();
        match result {
            Ok(()) => { self.status.clear(); self.flush(); cx.notify(); }
            Err(error) => self.fail(format!("{error:#}"), cx),
        }
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.status = error;
        cx.notify();
    }
}

fn known_adapter() -> Option<PathBuf> {
    #[cfg(windows)]
    let paths = std::env::var_os("ProgramFiles").into_iter()
        .map(|path| PathBuf::from(path).join(r"LLVM\bin\lldb-dap.exe"));
    #[cfg(not(windows))]
    let paths = ["/usr/bin/lldb-dap", "/usr/local/bin/lldb-dap"].into_iter().map(PathBuf::from);
    paths.into_iter().find(|path| path.is_file())
}
