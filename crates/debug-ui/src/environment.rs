mod form;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use revers_debug::{Connection, Phase, Session};
use revers_environments::{ErrorKind, PreparedLaunch, Profile, Ready, SessionControl, SessionStatus};

use super::DebugPanel;

pub enum DebugDestination {
    Local,
    Isolated(Arc<Profile>),
    Unavailable { name: String, reason: String },
}

pub(super) struct GuestDebug {
    pub(super) destination: DebugDestination,
    pub(super) revision: u64,
    pub(super) cwd: Entity<InputState>,
    files: Vec<PathBuf>,
    gui: bool,
    preparing: bool,
    review: Option<PreparedLaunch>,
    dialog: Option<(AnyWindowHandle, DialogId)>,
    pub(super) attempt: Option<Attempt>,
}

pub(super) struct Attempt {
    root: Option<PathBuf>,
    name: String,
    timeout: Duration,
    control: SessionControl,
    stop: bool,
    cleanup_requested: bool,
}

impl GuestDebug {
    pub(super) fn new(window: &mut Window, cx: &mut Context<DebugPanel>) -> Self {
        Self {
            destination: DebugDestination::Local, revision: 0,
            cwd: cx.new(|cx| InputState::new(window, cx).placeholder("Workspace root")),
            files: Vec::new(), gui: false, preparing: false, review: None, dialog: None, attempt: None,
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.preparing || self.review.is_some() || self.attempt.as_ref().is_some_and(|attempt| {
            !matches!(attempt.control.status(), SessionStatus::Finished(_))
        })
    }
}

impl DebugPanel {
    pub fn set_destination(&mut self, destination: DebugDestination, cx: &mut Context<Self>) {
        self.cancel_environment_review(cx);
        self.environment.destination = destination;
        cx.notify();
    }

    pub fn environment_starting(&self) -> bool {
        self.environment.attempt.as_ref().is_some_and(|attempt| matches!(attempt.control.status(), SessionStatus::Starting))
    }

    pub fn environment_session(&self) -> Option<SessionControl> {
        self.environment.attempt.as_ref().map(|attempt| attempt.control.clone())
    }

    pub fn cancel_environment_review(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.environment;
        state.revision = state.revision.wrapping_add(1);
        state.preparing = false;
        if let Some(prepared) = state.review.take() {
            cx.background_spawn(async move { drop(prepared) }).detach();
        }
        if let Some((handle, dialog)) = state.dialog.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| window.close_dialog_by_id(dialog, cx));
            });
        }
        cx.notify();
    }

    pub fn stop_environment(&mut self, cx: &mut Context<Self>) {
        let Some(attempt) = self.environment.attempt.as_mut() else { return };
        let control = attempt.control.clone();
        match control.status() {
            SessionStatus::Finished(_) | SessionStatus::Stopping => return,
            SessionStatus::Unconfirmed(_) => {
                control.request_stop();
                cx.notify();
                return;
            }
            SessionStatus::Starting | SessionStatus::Running => {}
        }
        if attempt.stop {
            return;
        }
        attempt.stop = true;
        let timeout = attempt.timeout;
        if self.connection.is_none() {
            self.request_environment_cleanup(cx);
        } else {
            self.apply(cx, Session::disconnect);
            let id = control.id().to_owned();
            let executor = cx.background_executor().clone();
            cx.spawn(async move |entity, cx| {
                executor.timer(timeout).await;
                let _ = entity.update(cx, |this, cx| {
                    if this.environment_session().as_ref().is_some_and(|current| current.id() == id) {
                        this.request_environment_cleanup(cx);
                    }
                });
            }).detach();
        }
        cx.notify();
    }

    fn request_environment_cleanup(&mut self, cx: &mut Context<Self>) {
        if let Some(attempt) = self.environment.attempt.as_mut() && !attempt.cleanup_requested {
            attempt.cleanup_requested = true;
            attempt.control.request_stop();
            cx.notify();
        }
    }

    pub(super) fn stop_environment_if_disconnected(&mut self, cx: &mut Context<Self>) {
        if self.connection.is_none() {
            self.request_environment_cleanup(cx);
        }
    }

    pub(super) fn invalidate_environment_source(&mut self) {
        if let Some(attempt) = &mut self.environment.attempt {
            attempt.root = None;
        }
    }

    pub(super) fn current_debug_source_context(&self) -> bool {
        self.environment.attempt.as_ref().is_none_or(|attempt| attempt.root.as_ref() == Some(&self.root))
    }

    pub(super) fn environment_destination_label(&self) -> String {
        if let Some(attempt) = &self.environment.attempt && self.environment.busy() {
            return attempt.name.clone();
        }
        match &self.environment.destination {
            DebugDestination::Local => "Local (host)".into(),
            DebugDestination::Isolated(profile) => profile.summary().name.clone(),
            DebugDestination::Unavailable { name, .. } => name.clone(),
        }
    }

    fn start_environment(&mut self, prepared: PreparedLaunch, window: &mut Window, cx: &mut Context<Self>) {
        let name = prepared.summary().profile.name.clone();
        let timeout = prepared.summary().profile.policy.stop_timeout;
        let points = self.session_points();
        let started = match prepared.approve().start_controlled() {
            Ok(started) => started,
            Err(error) => return self.fail(error.to_string(), cx),
        };
        let id = started.control.id().to_owned();
        self.watch_environment(&started.control, cx);
        self.reset_dump(window, cx);
        self.clear_live(window, cx);
        self.status.clear();
        self.historical = None;
        self.clear_session(cx);
        self.environment.attempt = Some(Attempt {
            root: Some(self.root.clone()), name, timeout, control: started.control, stop: false, cleanup_requested: false,
        });
        let ready = started.ready;
        self.task = Some(cx.spawn_in(window, async move |entity, cx| {
            let mut result = Some(cx.background_spawn(async move {
                match ready.recv() {
                    Ok(Ok(Ready::Debug(ready))) => Ok(Some((Connection::from_guest(ready.streams),
                        Session::from_guest(ready.paths, points)))),
                    Ok(Ok(Ready::Run(_))) => Err("The environment returned Run streams for Debug".to_owned()),
                    Ok(Err(error)) if error.kind == ErrorKind::Cancelled => Ok(None),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(_) => Err("The environment ended before supplying Debug streams".to_owned()),
                }
            }).await);
            let receiver = entity.update_in(cx, |this, _, cx| {
                let Some(attempt) = this.environment.attempt.as_ref().filter(|attempt| attempt.control.id() == id) else {
                    return None;
                };
                let active = !attempt.stop && matches!(attempt.control.status(), SessionStatus::Running);
                match result.as_ref() {
                    Some(Ok(Some(_))) if active => {
                        let Some(Ok(Some((connection, session)))) = result.take() else { return None };
                        let events = connection.events();
                        this.connection = Some(connection);
                        this.session = Some(session);
                        this.flush();
                        this.stop_environment_if_disconnected(cx);
                        cx.notify();
                        Some(events)
                    }
                    Some(Err(error)) => {
                        this.request_environment_cleanup(cx);
                        this.fail(error.clone(), cx);
                        None
                    }
                    _ => None,
                }
            }).ok().flatten();
            if let Some(Ok(Some(ready))) = result {
                cx.background_spawn(async move { drop(ready) }).detach();
            }
            if let Some(receiver) = receiver {
                while let Ok(message) = receiver.recv().await {
                    if !entity.update_in(cx, |this, _, cx| this.ingest(message, cx)).unwrap_or(false) {
                        break;
                    }
                }
            }
        }));
        cx.notify();
    }

    fn watch_environment(&self, control: &SessionControl, cx: &mut Context<Self>) {
        let changes = control.subscribe();
        let id = control.id().to_owned();
        cx.spawn(async move |entity, cx| {
            while let Ok(status) = changes.recv().await {
                let finished = matches!(&status, SessionStatus::Finished(_));
                let active = entity.update(cx, |this, cx| {
                    if this.environment_session().as_ref().is_none_or(|current| current.id() != id) {
                        return false;
                    }
                    if matches!(&status, SessionStatus::Finished(_) | SessionStatus::Unconfirmed(_))
                        && this.connection.take().is_some()
                    {
                        if let Some(session) = &mut this.session {
                            let message = if session.phase == Phase::Disconnecting {
                                "The environment ended without a DAP disconnect response"
                            } else {
                                "The environment closed the debug transport"
                            };
                            session.lost(message.into());
                        }
                        this.refresh_dump(cx);
                        this.refresh_live(cx);
                    }
                    cx.notify();
                    true
                }).unwrap_or(false);
                if !active || finished {
                    break;
                }
            }
        }).detach();
    }
}

fn relative_input(root: &Path, path: &Path) -> anyhow::Result<PathBuf> {
    let path = dunce::simplified(path);
    path.strip_prefix(dunce::simplified(root)).map(Path::to_path_buf)
        .map_err(|_| anyhow::anyhow!("Choose a path inside the workspace: {}", path.display()))
}
