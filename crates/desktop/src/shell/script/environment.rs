use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use async_channel::Sender;
use gpui_kit::component::input::EditorState;
use gpui_kit::*;
use revers_environments::{ApprovedLaunch, Cleanup, ErrorKind, ExitCause, ExitReport, Ready, RunStreams, SessionControl,
    SessionStatus};

use super::ScriptOutput;
use super::super::script_process::{OUTPUT_LIMIT, Output};

#[derive(Default)]
pub(super) struct EnvironmentRun {
    profile: Option<String>,
    control: Option<SessionControl>,
    terminal: bool,
    unconfirmed: bool,
    stop_requested: bool,
    output_note: Option<String>,
    results: Option<PathBuf>,
    results_partial: bool,
}

impl EnvironmentRun {
    pub(super) fn active(&self) -> bool {
        self.control.is_some() && (!self.terminal || self.unconfirmed)
    }

    pub(super) fn can_stop(&self) -> bool {
        self.active() && !self.stop_requested
    }

    pub(super) fn retry_stop(&self) -> bool {
        self.unconfirmed
    }

    pub(super) fn detail(&self) -> Option<String> {
        let profile = self.profile.as_ref()?;
        let mut detail = format!("Isolated run · {profile}");
        if let Some(control) = &self.control {
            detail.push_str(&format!(" · Session {}", control.id()));
        }
        if let Some(note) = &self.output_note {
            detail.push_str(&format!(" · {note}"));
        }
        if let Some(path) = &self.results {
            let label = if self.results_partial { "Partial results" } else { "Results" };
            detail.push_str(&format!(" · {label}: {}", revers_views::display_path(path)));
        }
        Some(detail)
    }

    fn matches(&self, id: &str) -> bool {
        self.control.as_ref().is_some_and(|control| control.id() == id)
    }
}

impl ScriptOutput {
    pub(crate) fn environment_session(&self) -> Option<SessionControl> {
        self.environment.control.clone()
    }

    pub(crate) fn environment_starting(&self) -> bool {
        self.environment.control.as_ref().is_some_and(|control| matches!(control.status(), SessionStatus::Starting))
    }

    pub(crate) fn environment_uncertain(&self) -> Option<String> {
        (self.environment.terminal && self.environment.unconfirmed).then(|| self.status.clone())
    }

    pub(crate) fn environment_retrying(&self) -> bool {
        self.environment.unconfirmed && !self.environment.terminal && self.environment.stop_requested
    }

    pub(super) fn start_environment(
        &mut self, profile: String, approved: ApprovedLaunch, path: Option<PathBuf>, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.environment = EnvironmentRun { profile: Some(profile), ..EnvironmentRun::default() };
        self.status = "Starting environment…".into();
        self.path = path;
        self.error = false;
        self.truncated = false;
        let editor = cx.new(|cx| EditorState::new(window, cx).language("text").line_number(false));
        self.editor = Some(editor.clone());
        let session = match approved.start_controlled() {
            Ok(session) => session,
            Err(error) => {
                self.project_task_did_not_start();
                self.environment.terminal = true;
                self.status = format!("Cannot start environment: {error}");
                self.error = true;
                cx.notify();
                return;
            }
        };
        let id = session.control.id().to_owned();
        let statuses = session.control.subscribe();
        self.environment.control = Some(session.control);
        self.watch_environment_ready(id.clone(), editor, session.ready, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(status) = statuses.recv().await {
                let terminal = this.update_in(cx, |this, _, cx| this.environment_status(&id, status, cx));
                if terminal.unwrap_or(true) {
                    return;
                }
            }
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(status) = this.environment.control.as_ref().map(SessionControl::status) {
                    this.environment_status(&id, status, cx);
                }
                if this.environment.matches(&id) && !this.environment.terminal {
                    this.environment.terminal = true;
                    this.environment.unconfirmed = true;
                    this.error = true;
                    this.status = "Session ended without a final status. Environment cleanup is unconfirmed.".into();
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn stop_environment(&mut self, cx: &mut Context<Self>) {
        if !self.environment.can_stop() {
            return;
        }
        if let Some(control) = &self.environment.control {
            if !control.request_stop() {
                return;
            }
        }
        self.environment.stop_requested = true;
        self.environment.terminal = false;
        self.error = false;
        self.status = if self.environment.unconfirmed { "Retrying environment stop…" } else { "Stop requested…" }.into();
        cx.notify();
    }

    fn environment_status(&mut self, id: &str, status: SessionStatus, cx: &mut Context<Self>) -> bool {
        if !self.environment.matches(id) {
            return true;
        }
        match status {
            SessionStatus::Starting => {}
            SessionStatus::Running => {
                self.project_task_started();
                if !self.environment.stop_requested {
                    self.status = "Running…".into();
                }
            }
            SessionStatus::Stopping => {
                self.environment.stop_requested = true;
                self.environment.terminal = false;
                self.status = "Stopping…".into();
            }
            SessionStatus::Finished(report) => self.finish_environment(report, false),
            SessionStatus::Unconfirmed(report) => self.finish_environment(report, true),
        }
        cx.notify();
        self.environment.terminal && !self.environment.unconfirmed
    }

    fn finish_environment(&mut self, report: ExitReport, unconfirmed: bool) {
        if matches!(report.cause, ExitCause::Exited) {
            self.project_task_started();
        } else {
            self.project_task_did_not_start();
        }
        self.environment.terminal = true;
        self.environment.results = report.results_dir;
        self.environment.unconfirmed = unconfirmed || matches!(report.cleanup, Cleanup::Unconfirmed);
        self.environment.results_partial = self.environment.unconfirmed || !matches!(report.cause, ExitCause::Exited)
            || matches!(report.cleanup, Cleanup::Failed(_));
        self.environment.stop_requested = false;
        let error = report.error.filter(|error| {
            !(matches!(report.cause, ExitCause::Stopped) && error.kind == ErrorKind::Cancelled && !self.environment.unconfirmed)
        });
        self.error = self.environment.unconfirmed || matches!(report.cleanup, Cleanup::Failed(_)) || error.is_some()
            || matches!(report.cause, ExitCause::Failed | ExitCause::Unknown | ExitCause::TimedOut);
        let cause = match report.cause {
            ExitCause::Exited => "Exited", ExitCause::Stopped => "Stopped", ExitCause::TimedOut => "Timed out",
            ExitCause::Failed => "Failed", ExitCause::Unknown => "Outcome unknown",
        };
        self.status = match report.exit_code { Some(code) => format!("{cause} (code {code})"), None => cause.to_owned() };
        if let Some(error) = error {
            self.status.push_str(&format!(" · {error}"));
        }
        match report.cleanup {
            Cleanup::Confirmed if !unconfirmed => {}
            Cleanup::Failed(error) => self.status.push_str(&format!(" · Environment cleanup failed: {error}")),
            _ => self.status.push_str(" · Environment cleanup unconfirmed"),
        }
    }

    fn watch_environment_ready(
        &mut self, id: String, editor: Entity<EditorState>,
        ready: std::sync::mpsc::Receiver<Result<Ready, revers_environments::EnvironmentError>>, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (send, receive) = async_channel::bounded(1);
        let worker = thread::Builder::new().name("revers-run-ready".into()).spawn(move || {
            let _ = send.send_blocking(ready.recv());
        });
        if let Err(error) = worker {
            self.environment.output_note = Some(format!("Cannot observe run readiness: {error}"));
            if let Some(control) = &self.environment.control {
                control.request_stop();
            }
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let readiness = receive.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.environment.matches(&id) {
                    return;
                }
                match readiness {
                    Ok(Ok(Ok(Ready::Run(run)))) => match run.output {
                        Some(streams) => this.watch_environment_output(id, editor, streams, window, cx),
                        None => this.environment.output_note = Some("Live output is unavailable".into()),
                    },
                    Ok(Ok(Err(error))) if error.kind != ErrorKind::Cancelled => {
                        this.environment.output_note = Some(format!("Run readiness failed: {error}"));
                    }
                    Ok(Ok(Err(_))) => {}
                    Ok(Ok(Ok(Ready::Debug(_)))) => {
                        this.environment.output_note = Some("Provider returned an unexpected Debug session".into());
                        this.stop_environment(cx);
                    }
                    _ => this.environment.output_note = Some("No Run readiness signal was received".into()),
                }
                cx.notify();
            });
        }).detach();
    }

    fn watch_environment_output(
        &mut self, id: String, editor: Entity<EditorState>, streams: RunStreams, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let output = Arc::new(Mutex::new(Output::new(OUTPUT_LIMIT)));
        let (send, receive) = async_channel::bounded(1);
        for (name, reader) in [("stdout", streams.stdout), ("stderr", streams.stderr)] {
            let pipe = Arc::clone(&output);
            let notify = send.clone();
            let worker = thread::Builder::new().name(format!("revers-run-{name}")).spawn(move || {
                if let Err(error) = read_output(reader, name, &pipe, &notify) {
                    append_output(&pipe, &notify, name, &format!("Cannot read output: {error}\n"));
                }
            });
            if let Err(error) = worker {
                append_output(&output, &send, name, &format!("Cannot start output reader: {error}\n"));
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            while receive.recv().await.is_ok() {
                let (text, truncated) = {
                    let output = output.lock().expect("Run output lock");
                    (output.text(), output.truncated)
                };
                let updated = this.update_in(cx, |this, window, cx| {
                    if !this.environment.matches(&id) {
                        return false;
                    }
                    this.truncated = truncated;
                    editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
                    cx.notify();
                    true
                });
                if !updated.unwrap_or(false) {
                    break;
                }
            }
        }).detach();
    }
}

fn read_output(mut reader: impl Read, name: &str, output: &Mutex<Output>, signal: &Sender<()>) -> io::Result<()> {
    let mut buffer = [0; 8192];
    let mut retained = 0;
    loop {
        let count = match reader.read(&mut buffer[retained..]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        let len = retained + count;
        retained = 0;
        let mut chunks = buffer[..len].utf8_chunks().peekable();
        let mut text = String::new();
        while let Some(chunk) = chunks.next() {
            text.push_str(chunk.valid());
            if !chunk.invalid().is_empty() {
                if count > 0 && chunks.peek().is_none()
                    && std::str::from_utf8(chunk.invalid()).is_err_and(|error| error.error_len().is_none())
                {
                    retained = chunk.invalid().len();
                } else {
                    text.push('\u{fffd}');
                }
            }
        }
        if !text.is_empty() {
            append_output(output, signal, name, &text);
        }
        if count == 0 || signal.is_closed() {
            return Ok(());
        }
        buffer.copy_within(len - retained..len, 0);
    }
}

fn append_output(output: &Mutex<Output>, signal: &Sender<()>, name: &str, text: &str) {
    let mut output = output.lock().expect("Run output lock");
    output.push(&format!("[{name}] "));
    output.push(text);
    let _ = signal.try_send(());
}
