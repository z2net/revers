use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use revers_environments::{DapLaunch, DebugPaths};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::binding::{Image, hex_address, module_base};
use crate::transport::MAX_FRAME_BYTES;
use crate::{Binding, Launch};

mod dump;
mod guest;
mod live;
use dump::Dump;
pub use dump::{DumpChunk, DumpId, DumpProgress};
use live::LiveMemory;
pub use live::{LiveReadId, LiveStop};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    Stopped,
    Exited(i64),
    Terminated(Option<i64>),
    Disconnecting,
    Disconnected,
    Lost(String),
}

impl Phase {
    pub fn live(&self) -> bool {
        self.active() || matches!(self, Self::Exited(_) | Self::Disconnecting)
    }

    fn active(&self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopped)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Continue,
    Next,
    StepIn,
    StepOut,
    Pause,
}

impl Control {
    fn command(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Next => "next",
            Self::StepIn => "stepIn",
            Self::StepOut => "stepOut",
            Self::Pause => "pause",
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Capabilities {
    pub supports_configuration_done_request: bool,
    pub supports_read_memory_request: bool,
    pub supports_modules_request: bool,
}

#[derive(Clone, Default, Deserialize)]
pub struct Source {
    pub path: Option<PathBuf>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub source: Option<Source>,
    pub line: u32,
    pub instruction_pointer_reference: Option<String>,
    pub module_id: Option<Value>,
}

#[derive(Clone, Deserialize)]
pub struct Thread {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub name: String,
    pub variables_reference: i64,
    #[serde(default)]
    pub expensive: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub variables_reference: i64,
}

#[derive(Clone)]
pub struct Memory {
    pub address: String,
    pub data: Vec<u8>,
    pub unreadable: usize,
    pub unreported: usize,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Breakpoint {
    pub id: Option<i64>,
    pub verified: bool,
    pub line: Option<u32>,
    pub message: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Module {
    id: Value,
    path: Option<PathBuf>,
    address_range: Option<String>,
}

#[derive(Default)]
pub struct FrameData {
    pub scopes: Vec<Scope>,
    pub values: HashMap<i64, Vec<Variable>>,
    pub memory: Option<Memory>,
}

pub struct Stop {
    pub id: u64,
    pub reason: String,
    pub thread_id: Option<i64>,
    pub all_threads: bool,
    pub threads: Vec<Thread>,
    pub selected_thread: Option<i64>,
    pub selected_frame: Option<i64>,
    pub stacks: HashMap<i64, Vec<Frame>>,
    pub data: HashMap<(i64, i64), FrameData>,
    modules: Vec<Module>,
    module_generation: u64,
    generation: u64,
}

impl Stop {
    pub fn frames(&self) -> &[Frame] {
        self.selected_thread.and_then(|thread| self.stacks.get(&thread)).map_or(&[], Vec::as_slice)
    }

    pub fn active_frame(&self) -> Option<&Frame> {
        self.frames().iter().find(|frame| Some(frame.id) == self.selected_frame)
    }

    pub fn active_data(&self) -> Option<&FrameData> {
        self.data.get(&(self.selected_thread?, self.selected_frame?))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ContextId {
    stop: u64,
    generation: u64,
}

enum Request {
    Initialize,
    Launch,
    Configure,
    Breakpoints(PathBuf, u64),
    Threads(u64),
    Stack(ContextId, i64),
    Scopes(ContextId, i64, i64),
    Variables(ContextId, i64, i64, i64),
    Memory(ContextId, i64, i64, usize),
    Dump(DumpId),
    LiveMemory(LiveReadId),
    Modules(u64, u64),
    Control(Control, u64),
    Disconnect,
}

pub struct Session {
    pub phase: Phase,
    pub capabilities: Capabilities,
    pub breakpoints: BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>>,
    pub stops: Vec<Stop>,
    pub notice: String,
    pub process: Option<String>,
    launch: DapLaunch,
    guest_paths: Option<DebugPaths>,
    image: Result<Image>,
    next: u64,
    epoch: u64,
    requests: HashMap<u64, (&'static str, Request)>,
    outgoing: Vec<Value>,
    initialized: bool,
    launch_sent: bool,
    launch_accepted: bool,
    configuration_sent: bool,
    configured: bool,
    exit_code: Option<i64>,
    control: Option<(Control, u64)>,
    breakpoint_generation: HashMap<PathBuf, u64>,
    dump: Option<Dump>,
    live_memory: LiveMemory,
    execution_epoch: u64,
}

impl Session {
    pub fn new(launch: Launch, breakpoints: BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>>) -> Self {
        let image = Image::capture(&launch.program);
        let launch = DapLaunch {
            program: launch.program.to_string_lossy().into_owned(),
            cwd: launch.cwd.to_string_lossy().into_owned(),
            args: launch.args,
        };
        Self::start(launch, image, None, breakpoints)
    }

    fn start(launch: DapLaunch, image: Result<Image>, guest_paths: Option<DebugPaths>,
        breakpoints: BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>>,
    ) -> Self {
        let mut session = Self {
            phase: Phase::Starting, capabilities: Capabilities::default(), breakpoints,
            stops: Vec::new(), notice: String::new(), process: None, launch, guest_paths, image, next: 1, epoch: 0,
            requests: HashMap::new(), outgoing: Vec::new(), initialized: false, launch_sent: false,
            launch_accepted: false, configuration_sent: false, configured: false,
            exit_code: None, control: None, breakpoint_generation: HashMap::new(), dump: None,
            live_memory: LiveMemory::default(), execution_epoch: 0,
        };
        for points in session.breakpoints.values_mut() {
            for point in points.values_mut() {
                *point = Breakpoint::default();
            }
        }
        session.request("initialize", json!({
            "adapterID":"lldb-dap", "clientID":"revers", "pathFormat":"path", "linesStartAt1":true,
            "columnsStartAt1":true, "supportsRunInTerminalRequest":false,
            "supportsVariableType":true, "supportsMemoryReferences":true
        }), Request::Initialize);
        session
    }

    pub fn take_outgoing(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outgoing)
    }

    fn request(&mut self, command: &'static str, arguments: Value, request: Request) {
        let seq = self.next;
        self.next += 1;
        self.requests.insert(seq, (command, request));
        self.outgoing.push(json!({"seq":seq,"type":"request","command":command,"arguments":arguments}));
    }

    pub fn active_stop(&self) -> Option<&Stop> {
        (self.phase == Phase::Stopped).then(|| self.stops.last()).flatten()
    }

    fn active_stop_mut(&mut self) -> Option<&mut Stop> {
        (self.phase == Phase::Stopped).then(|| self.stops.last_mut()).flatten()
    }

    pub fn set_breakpoint(&mut self, path: PathBuf, line: u32, enabled: bool) {
        let points = self.breakpoints.entry(path.clone()).or_default();
        if enabled {
            points.entry(line).or_default();
        } else {
            points.remove(&line);
        }
        if self.initialized && self.launch_sent && self.phase.active() {
            self.send_breakpoints(path);
        }
    }

    fn send_breakpoints(&mut self, path: PathBuf) {
        let source = if let Some(paths) = &self.guest_paths {
            let Some(guest) = paths.host_to_guest(&path) else {
                for point in self.breakpoints.get_mut(&path).unwrap().values_mut() {
                    point.message = Some("Source is outside the approved input snapshot".into());
                }
                return;
            };
            json!(guest)
        } else {
            json!(path)
        };
        let generation = self.breakpoint_generation.entry(path.clone()).or_default();
        *generation += 1;
        let generation = *generation;
        let lines = self.breakpoints.get_mut(&path).unwrap().iter_mut().map(|(line, point)| {
            *point = Breakpoint::default();
            json!({"line":line})
        }).collect::<Vec<_>>();
        self.request("setBreakpoints", json!({"source":{"path":source},"breakpoints":lines}),
            Request::Breakpoints(path, generation));
    }

    fn configure(&mut self) {
        if self.phase.active() && self.initialized && self.launch_sent && !self.configuration_sent
            && !self.requests.values().any(|(_, request)| matches!(request, Request::Breakpoints(..)))
        {
            self.configuration_sent = true;
            if self.capabilities.supports_configuration_done_request {
                self.request("configurationDone", json!({}), Request::Configure);
            } else {
                self.configured = true;
            }
        }
        if self.launch_accepted && self.configured && self.phase == Phase::Starting {
            self.phase = Phase::Running;
        }
    }

    pub fn controlled_thread(&self, control: Control) -> Option<i64> {
        if self.control.is_some() {
            return None;
        }
        match (control, &self.phase) {
            (Control::Pause, Phase::Running) => self.stops.last()
                .and_then(|stop| stop.thread_id.or(stop.selected_thread)),
            (Control::Pause, _) => None,
            (_, Phase::Stopped) => self.active_stop()?.selected_thread,
            _ => None,
        }
    }

    pub fn control(&mut self, control: Control) {
        if let Some(thread) = self.controlled_thread(control) {
            self.invalidate_dump("Execution control was requested");
            self.invalidate_live_memory("Execution control was requested");
            self.control = Some((control, self.epoch));
            self.request(control.command(), json!({"threadId":thread}), Request::Control(control, self.epoch));
        }
    }

    pub fn disconnect(&mut self) {
        if self.phase.live() && self.phase != Phase::Disconnecting {
            self.invalidate_dump("The debugger is disconnecting");
            self.invalidate_live_memory("The debugger is disconnecting");
            self.phase = Phase::Disconnecting;
            self.control = None;
            self.request("disconnect", json!({"terminateDebuggee":true}), Request::Disconnect);
        }
    }

    pub fn lost(&mut self, message: String) {
        if self.phase.live() {
            self.invalidate_dump("The debugger connection was lost");
            self.invalidate_live_memory("The debugger connection was lost");
            let message = if let Some(code) = self.exit_code {
                format!("Debuggee exited with code {code}. {message}")
            } else {
                message
            };
            self.phase = Phase::Lost(message);
            self.control = None;
        }
    }

    pub fn select_thread(&mut self, thread: i64) {
        let Some(stop) = self.active_stop_mut() else { return };
        if !stop.threads.iter().any(|item| item.id == thread) || !stop.all_threads && stop.thread_id != Some(thread) {
            return;
        }
        self.stack(thread);
    }

    fn stack(&mut self, thread: i64) {
        let Some(stop) = self.active_stop_mut() else { return };
        stop.selected_thread = Some(thread);
        stop.selected_frame = None;
        stop.generation += 1;
        let key = ContextId { stop: stop.id, generation: stop.generation };
        self.invalidate_dump("The selected thread changed");
        self.request("stackTrace", json!({"threadId":thread}), Request::Stack(key, thread));
    }

    pub fn select_frame(&mut self, frame: i64) {
        let Some(stop) = self.active_stop_mut() else { return };
        let Some(thread) = stop.selected_thread else { return };
        if !stop.frames().iter().any(|item| item.id == frame) {
            return;
        }
        stop.selected_frame = Some(frame);
        stop.generation += 1;
        let key = ContextId { stop: stop.id, generation: stop.generation };
        self.invalidate_dump("The selected frame changed");
        self.request("scopes", json!({"frameId":frame}), Request::Scopes(key, thread, frame));
    }

    pub fn read_scope(&mut self, reference: i64) {
        let Some(stop) = self.active_stop() else { return };
        let (Some(thread), Some(frame), Some(data)) = (stop.selected_thread, stop.selected_frame, stop.active_data())
        else { return };
        if reference > 0 && (data.scopes.iter().any(|scope| scope.variables_reference == reference)
            || data.values.values().flatten().any(|value| value.variables_reference == reference))
        {
            let key = ContextId { stop: stop.id, generation: stop.generation };
            if !self.requests.values().any(|(_, request)| matches!(request,
                Request::Variables(pending, _, _, handle) if *pending == key && *handle == reference))
            {
                self.request("variables", json!({"variablesReference":reference}),
                    Request::Variables(key, thread, frame, reference));
            }
        }
    }

    pub fn read_memory(&mut self, count: usize) -> Result<()> {
        ensure!(!self.live_memory.busy(), "Live Memory is busy");
        ensure!(self.capabilities.supports_read_memory_request, "This adapter does not support reading memory");
        ensure!(count > 0, "Enter a positive byte count");
        ensure!(count <= MAX_FRAME_BYTES / 2, "The byte count exceeds the adapter message budget");
        let stop = self.active_stop().context("The target is not stopped")?;
        let thread = stop.selected_thread.context("Select a thread")?;
        let frame = stop.active_frame().context("Select a frame")?;
        let reference = frame.instruction_pointer_reference.clone().context("The frame has no memory reference")?;
        let key = ContextId { stop: stop.id, generation: stop.generation };
        ensure!(!self.requests.values().any(|(_, request)| matches!(request, Request::Memory(pending, ..) if *pending == key)),
            "A memory read is already pending");
        self.request("readMemory", json!({"memoryReference":reference,"count":count}),
            Request::Memory(key, thread, frame.id, count));
        Ok(())
    }

    pub fn binding(&self) -> Result<Binding> {
        let stop = self.active_stop().context("Select the active stop")?;
        let frame = stop.active_frame().context("Select a frame")?;
        let id = frame.module_id.as_ref().and_then(Value::as_str).context("Frame has no module build ID")?;
        let mut matches = stop.modules.iter().filter(|module| module.id.as_str() == Some(id));
        let module = matches.next().context("The frame's module was not confirmed at this stop")?;
        ensure!(matches.next().is_none(), "This build ID identifies more than one loaded module");
        let base = module.address_range.as_deref().and_then(module_base).context("No module load address")?;
        let pc = frame.instruction_pointer_reference.as_deref().and_then(hex_address).context("No numeric PC")?;
        let path = module.path.as_deref().context("No module path")?;
        let image = self.image.as_ref().map_err(|error| anyhow::anyhow!("{error:#}"))?;
        if let Some(paths) = &self.guest_paths {
            ensure!(path.to_str().and_then(|path| paths.guest_to_host(path))
                .is_some_and(|source| source.snapshot == paths.binary_snapshot()),
                "The frame belongs to a different guest executable");
            image.bind_loaded(id, base, pc)
        } else {
            image.bind(path, id, base, pc)
        }
    }
}
mod protocol;
#[cfg(test)]
mod tests;

