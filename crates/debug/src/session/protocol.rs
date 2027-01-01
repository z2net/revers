use super::*;
use serde::de::DeserializeOwned;

impl Session {
    pub fn ingest(&mut self, message: Value) -> Result<()> {
        match message["type"].as_str() {
            Some("response") => self.response(message),
            Some("event") if self.phase.live() => self.event(message),
            Some("event") => Ok(()),
            Some("request") => {
                let seq = self.next;
                self.next += 1;
                self.outgoing.push(json!({
                    "seq":seq,"type":"response","request_seq":message["seq"],"success":false,
                    "command":message["command"],"message":"Client-side adapter requests are unavailable"
                }));
                Ok(())
            }
            _ => anyhow::bail!("Unrecognized DAP message type"),
        }
    }

    fn response(&mut self, mut message: Value) -> Result<()> {
        let Some(seq) = message["request_seq"].as_u64() else { anyhow::bail!("Response has no request_seq") };
        let Some((command, request)) = self.requests.remove(&seq) else { return Ok(()) };
        if let Request::Dump(id) = request {
            self.receive_dump_chunk(id, seq, message);
            return Ok(());
        }
        if let Request::LiveMemory(id) = request {
            self.receive_live_memory(id, seq, message);
            return Ok(());
        }
        ensure!(message["command"] == command, "Adapter replied to {command} with a different command");
        if let Request::Control(control, epoch) = request
            && control != Control::Pause && self.phase.active() && message["success"].as_bool() == Some(true)
        {
            self.execution_epoch = self.execution_epoch.max(epoch);
        }
        let live = match &request {
            Request::Threads(stop) => self.active_stop().is_some_and(|s| s.id == *stop),
            Request::Modules(stop, generation) =>
                self.active_stop().is_some_and(|s| s.id == *stop && s.module_generation == *generation),
            Request::Stack(key, _) | Request::Scopes(key, ..) | Request::Variables(key, ..) | Request::Memory(key, ..) =>
                self.active_stop().is_some_and(|s| s.id == key.stop && s.generation == key.generation),
            Request::Control(control, epoch) => self.control == Some((*control, *epoch)) && *epoch == self.epoch
                && matches!((control, &self.phase), (Control::Pause, Phase::Running) | (_, Phase::Stopped)),
            Request::Breakpoints(path, generation) => self.phase.active() && self.breakpoint_generation.get(path) == Some(generation),
            Request::Disconnect => self.phase == Phase::Disconnecting,
            _ => self.phase.active(),
        };
        if !live {
            self.configure();
            return Ok(());
        }
        let mut body = message["body"].take();
        if message["success"].as_bool() != Some(true) {
            self.notice = format!("{command}: {}", message["message"].as_str().unwrap_or("Adapter rejected the request"));
            match request {
                Request::Initialize | Request::Launch | Request::Configure => self.lost(self.notice.clone()),
                Request::Control(..) => self.control = None,
                Request::Disconnect => self.lost(self.notice.clone()),
                Request::Breakpoints(path, _) => {
                    if let Some(points) = self.breakpoints.get_mut(&path) {
                        for point in points.values_mut() {
                            point.message = Some(self.notice.clone());
                        }
                    }
                }
                _ => {}
            }
            self.configure();
            return Ok(());
        }
        match request {
            Request::Initialize => {
                self.capabilities = if body.is_null() { Capabilities::default() } else { serde_json::from_value(body)? };
                self.launch_sent = true;
                let mut launch = json!({
                    "program":self.launch.program,"cwd":self.launch.cwd,"args":self.launch.args,
                    "stopOnEntry":true,"console":"internalConsole"
                });
                if let Some(paths) = &self.guest_paths {
                    launch["sourceMap"] = json!(super::guest::source_map(paths));
                    launch["disableASLR"] = json!(false);
                    launch["shellExpandArguments"] = json!(false);
                }
                self.request("launch", launch, Request::Launch);
                if self.initialized {
                    self.initial_breakpoints();
                }
            }
            Request::Launch => self.launch_accepted = true,
            Request::Configure => self.configured = true,
            Request::Breakpoints(path, _) => {
                let confirmed: Vec<Breakpoint> = list(body, "breakpoints")?;
                for (point, confirmed) in self.breakpoints.get_mut(&path).unwrap().values_mut().zip(confirmed) {
                    *point = confirmed;
                }
            }
            Request::Threads(id) => {
                let threads: Vec<Thread> = list(body, "threads")?;
                if let Some(stop) = self.active_stop_mut().filter(|stop| stop.id == id) {
                    let thread = stop.thread_id.filter(|id| threads.iter().any(|thread| thread.id == *id));
                    stop.threads = threads;
                    if let Some(thread) = thread {
                        self.stack(thread);
                    }
                }
            }
            Request::Stack(_, thread) => {
                if let Some(paths) = &self.guest_paths {
                    super::guest::map_stack_sources(paths, &mut body);
                }
                let frames: Vec<Frame> = list(body, "stackFrames")?;
                let first = frames.first().map(|frame| frame.id);
                self.active_stop_mut().unwrap().stacks.insert(thread, frames);
                if let Some(frame) = first {
                    self.select_frame(frame);
                }
            }
            Request::Scopes(_, thread, frame) => {
                let scopes: Vec<Scope> = list(body, "scopes")?;
                let handles: Vec<_> = scopes.iter().filter(|scope| !scope.expensive)
                    .map(|scope| scope.variables_reference).collect();
                self.active_stop_mut().unwrap().data.entry((thread, frame)).or_default().scopes = scopes;
                for handle in handles {
                    self.read_scope(handle);
                }
            }
            Request::Variables(_, thread, frame, reference) => {
                let values = list(body, "variables")?;
                self.active_stop_mut().unwrap().data.entry((thread, frame)).or_default().values.insert(reference, values);
            }
            Request::Memory(_, thread, frame, count) => {
                let address = body["address"].as_str().context("Memory response has no address")?.into();
                let unreadable = body["unreadableBytes"].as_u64().unwrap_or_default().try_into()?;
                let data = base64::engine::general_purpose::STANDARD.decode(body["data"].as_str().unwrap_or_default())?;
                ensure!(data.len() <= count, "Adapter returned more memory than requested");
                let unreported = count.saturating_sub(data.len()).saturating_sub(unreadable);
                self.active_stop_mut().unwrap().data.entry((thread, frame)).or_default().memory =
                    Some(Memory { address, data, unreadable, unreported });
            }
            Request::Dump(_) => unreachable!("dump responses are handled separately"),
            Request::LiveMemory(_) => unreachable!("live memory responses are handled separately"),
            Request::Modules(..) => self.active_stop_mut().unwrap().modules = list(body, "modules")?,
            Request::Control(control, _) => {
                if control != Control::Pause {
                    self.continued();
                } else {
                    self.notice = "Pause accepted, waiting for a stop".into();
                }
            }
            Request::Disconnect => {
                self.phase = Phase::Disconnected;
                self.notice = if let Some(code) = self.exit_code {
                    format!("Disconnected after exit code {code}")
                } else {
                    "Adapter confirmed disconnect".into()
                };
            }
        }
        self.configure();
        Ok(())
    }

    fn initial_breakpoints(&mut self) {
        let files: Vec<_> = self.breakpoints.keys().cloned().collect();
        for path in files {
            self.send_breakpoints(path);
        }
    }

    fn event(&mut self, mut message: Value) -> Result<()> {
        let body = message["body"].take();
        match message["event"].as_str() {
            Some("initialized") if self.phase.active() && !self.initialized => {
                self.initialized = true;
                if self.launch_sent {
                    self.initial_breakpoints();
                }
                self.configure();
            }
            Some("process") => {
                self.process = Some(format!("{}{}", body["name"].as_str().unwrap_or("Process"),
                    body["systemProcessId"].as_u64().map_or_else(String::new, |pid| format!(" · PID {pid}"))));
            }
            Some("output") => {
                if let Some(output) = body["output"].as_str().map(str::trim).filter(|output| !output.is_empty()) {
                    self.notice = output.into();
                }
            }
            Some("stopped") if self.phase.active() => self.stopped(&body),
            Some("continued") if matches!(self.phase, Phase::Starting | Phase::Stopped) => {
                self.invalidate_dump("The target continued");
                self.invalidate_live_memory("The target continued");
                self.execution_epoch = self.execution_epoch.max(self.epoch);
                let all = body["allThreadsContinued"].as_bool().unwrap_or(true);
                if all || self.active_stop().is_none_or(|stop| stop.thread_id == body["threadId"].as_i64()) {
                    self.continued();
                } else if let Some(stop) = self.active_stop_mut() {
                    stop.all_threads = false;
                }
            }
            Some("exited") if self.phase.active() || self.phase == Phase::Disconnecting => {
                self.invalidate_dump("The target exited");
                self.invalidate_live_memory("The target exited");
                self.exit_code = body["exitCode"].as_i64();
                if self.phase != Phase::Disconnecting && let Some(code) = self.exit_code {
                    self.phase = Phase::Exited(code);
                }
                self.control = None;
            }
            Some("terminated") if self.phase != Phase::Disconnecting => {
                self.invalidate_dump("The debug session ended");
                self.invalidate_live_memory("The debug session ended");
                self.phase = Phase::Terminated(self.exit_code);
                self.control = None;
            }
            Some("module") if self.capabilities.supports_modules_request => {
                if let Some(stop) = self.active_stop_mut() {
                    stop.modules.retain(|module| module.id != body["module"]["id"]);
                    stop.module_generation += 1;
                    let request = Request::Modules(stop.id, stop.module_generation);
                    self.request("modules", json!({}), request);
                }
            }
            Some("breakpoint") if self.phase.active() => {
                let update: Breakpoint = serde_json::from_value(body["breakpoint"].clone())?;
                if update.id.is_some() {
                    for point in self.breakpoints.values_mut().flat_map(|points| points.values_mut()) {
                        if point.id == update.id {
                            *point = if body["reason"] == "removed" { Breakpoint::default() } else { update.clone() };
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn stopped(&mut self, body: &Value) {
        self.invalidate_dump("The target reached a new stop");
        self.invalidate_live_memory("The target reached a new stop");
        self.epoch += 1;
        self.control = None;
        self.phase = Phase::Stopped;
        let id = self.epoch;
        let thread_id = body["threadId"].as_i64();
        let reason = body["description"].as_str().or_else(|| body["reason"].as_str()).unwrap_or("Stopped").into();
        self.stops.push(Stop {
            id, reason, thread_id, all_threads: body["allThreadsStopped"].as_bool().unwrap_or(false),
            threads: Vec::new(), selected_thread: None, selected_frame: None, stacks: HashMap::new(),
            data: HashMap::new(), modules: Vec::new(), module_generation: 0, generation: 0,
        });
        self.request("threads", json!({}), Request::Threads(id));
        if self.capabilities.supports_modules_request {
            self.request("modules", json!({}), Request::Modules(id, 0));
        }
    }

    fn continued(&mut self) {
        self.epoch += 1;
        self.control = None;
        self.phase = Phase::Running;
    }
}

fn list<T: DeserializeOwned>(mut body: Value, field: &str) -> Result<Vec<T>> {
    let value = body[field].take();
    serde_json::from_value(value).with_context(|| format!("Invalid {field} response"))
}
