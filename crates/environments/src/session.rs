use std::fmt;
use std::path::PathBuf;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use crate::{DebugPaths, EnvironmentError, ErrorKind, PreparedLaunch, Reader, Writer, backend};

pub struct Session {
    pub control: SessionControl,
    pub ready: mpsc::Receiver<Result<Ready, EnvironmentError>>,
}

#[derive(Debug)]
pub enum Ready {
    Run(RunReady),
    Debug(DebugReady),
}

pub struct RunReady {
    pub stdin: Option<Writer>,
    pub output: Option<RunStreams>,
}

pub struct RunStreams {
    pub stdout: Reader,
    pub stderr: Reader,
}

#[derive(Debug)]
pub struct DebugReady {
    pub streams: DapStreams,
    pub paths: DebugPaths,
}

pub struct DapStreams {
    pub stdin: Writer,
    pub stdout: Reader,
    pub stderr: Reader,
}

impl fmt::Debug for RunStreams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RunStreams").finish_non_exhaustive()
    }
}

impl fmt::Debug for RunReady {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RunReady").field("output", &self.output).finish_non_exhaustive()
    }
}

impl fmt::Debug for DapStreams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("DapStreams").finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub enum SessionStatus {
    Starting,
    Running,
    Stopping,
    Finished(ExitReport),
    Unconfirmed(ExitReport),
}

#[derive(Clone, Debug)]
pub struct ExitReport {
    pub cause: ExitCause,
    pub exit_code: Option<i32>,
    pub error: Option<EnvironmentError>,
    pub cleanup: Cleanup,
    pub results_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug)]
pub enum ExitCause {
    Exited,
    Stopped,
    TimedOut,
    Failed,
    Unknown,
}

#[derive(Clone, Debug)]
pub enum Cleanup {
    Confirmed,
    Failed(EnvironmentError),
    Unconfirmed,
}

#[derive(Clone)]
pub struct SessionControl(Arc<Owner>);

impl fmt::Debug for SessionControl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("SessionControl").field("id", &self.id()).finish_non_exhaustive()
    }
}

struct Owner(Arc<Shared>);

struct Published {
    status: SessionStatus,
    listeners: Vec<async_channel::Sender<SessionStatus>>,
}

struct Shared {
    id: String,
    state: Mutex<Published>,
    changed: Condvar,
    stop: AtomicBool,
    owner_dropped: AtomicBool,
}

impl SessionControl {
    pub fn id(&self) -> &str {
        &self.0.0.id
    }

    pub fn status(&self) -> SessionStatus {
        self.0.0.state.lock().unwrap().status.clone()
    }

    pub fn subscribe(&self) -> async_channel::Receiver<SessionStatus> {
        let (send, receive) = async_channel::unbounded();
        let mut state = self.0.0.state.lock().unwrap();
        let _ = send.try_send(state.status.clone());
        state.listeners.push(send);
        receive
    }

    pub fn request_stop(&self) -> bool {
        let shared = &self.0.0;
        let state = shared.state.lock().unwrap();
        if matches!(state.status, SessionStatus::Finished(_) | SessionStatus::Stopping) {
            return false;
        }
        let accepted = !shared.stop.swap(true, Ordering::AcqRel);
        shared.changed.notify_all();
        accepted
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _state = self.0.state.lock().unwrap();
        self.0.owner_dropped.store(true, Ordering::Release);
        self.0.stop.store(true, Ordering::Release);
        self.0.changed.notify_all();
    }
}

impl Shared {
    fn publish(&self, status: SessionStatus) {
        let mut state = self.state.lock().unwrap();
        state.status = status.clone();
        state.listeners.retain(|listener| listener.try_send(status.clone()).is_ok());
    }

    fn ready(&self, sender: &mpsc::Sender<Result<Ready, EnvironmentError>>, result: Ready) -> bool {
        let mut state = self.state.lock().unwrap();
        if self.stop.load(Ordering::Acquire) {
            let _ = sender.send(Err(EnvironmentError::new(ErrorKind::Cancelled, "Launch cancelled before readiness")));
            return false;
        }
        if sender.send(Ok(result)).is_err() {
            return false;
        }
        state.status = SessionStatus::Running;
        state.listeners.retain(|listener| listener.try_send(SessionStatus::Running).is_ok());
        true
    }

    fn wait_for_stop(&self, duration: Duration) {
        let state = self.state.lock().unwrap();
        drop(self.changed.wait_timeout_while(state, duration, |_| !self.stop.load(Ordering::Acquire)).unwrap());
    }

    fn wait_for_retry(&self) -> bool {
        let state = self.state.lock().unwrap();
        let _state = self.changed.wait_while(state, |_| {
            !self.stop.load(Ordering::Acquire) && !self.owner_dropped.load(Ordering::Acquire)
        }).unwrap();
        !self.owner_dropped.load(Ordering::Acquire) && self.stop.swap(false, Ordering::AcqRel)
    }
}

pub(crate) fn start(prepared: PreparedLaunch) -> Result<Session, EnvironmentError> {
    start_with_preflight(prepared, |_, _| Ok(()))
}

pub(crate) fn start_with_preflight(
    prepared: PreparedLaunch,
    verify: impl FnOnce(&PreparedLaunch, &AtomicBool) -> Result<(), EnvironmentError> + Send + 'static,
) -> Result<Session, EnvironmentError> {
    let shared = Arc::new(Shared {
        id: prepared.snapshot.id.clone(),
        state: Mutex::new(Published { status: SessionStatus::Starting, listeners: Vec::new() }),
        changed: Condvar::new(),
        stop: AtomicBool::new(false),
        owner_dropped: AtomicBool::new(false),
    });
    let control = SessionControl(Arc::new(Owner(Arc::clone(&shared))));
    let (sender, ready) = mpsc::channel();
    std::thread::Builder::new().name("revers-environment".into())
        .spawn(move || worker(prepared, shared, sender, verify))
        .map_err(|error| EnvironmentError::io("Start the environment worker", error))?;
    Ok(Session { control, ready })
}

fn worker(
    prepared: PreparedLaunch, shared: Arc<Shared>, ready: mpsc::Sender<Result<Ready, EnvironmentError>>,
    verify: impl FnOnce(&PreparedLaunch, &AtomicBool) -> Result<(), EnvironmentError>,
) {
    let policy = prepared.profile.summary().policy;
    let mut driver = backend::driver(&prepared);
    let preflight = if shared.stop.load(Ordering::Acquire) { Ok(()) } else { verify(&prepared, &shared.stop) };
    let started = if shared.stop.load(Ordering::Acquire) {
        Err(EnvironmentError::new(ErrorKind::Cancelled, "Launch cancelled before creating a guest resource"))
    } else {
        preflight.and_then(|()| driver.start(&prepared, backend::deadline(policy.startup_timeout), &shared.stop))
    };
    let mut exit_code = None;
    let (cause, error) = match started {
        Ok(results) => {
            prepared.snapshot.preserve_output();
            if shared.ready(&ready, results) {
                match wait_for_exit(&prepared, &shared, driver.as_mut(), policy.run_timeout.map(backend::deadline)) {
                    Ok(code) => {
                        exit_code = code;
                        (ExitCause::Exited, None)
                    }
                    Err(error) => (classify(&error), Some(error)),
                }
            } else {
                (ExitCause::Stopped, None)
            }
        }
        Err(error) => {
            let _ = ready.send(Err(error.clone()));
            (classify(&error), Some(error))
        }
    };
    loop {
        shared.publish(SessionStatus::Stopping);
        shared.stop.store(false, Ordering::Release);
        let result = driver.finish(&prepared, !matches!(cause, ExitCause::Exited), backend::deadline(policy.stop_timeout));
        if result.had_resource {
            prepared.snapshot.preserve_output();
        }
        let unconfirmed = matches!(result.cleanup, Cleanup::Unconfirmed);
        prepared.snapshot.retain(unconfirmed || matches!(result.cleanup, Cleanup::Failed(_)));
        let report = ExitReport {
            cause,
            exit_code: result.exit_code.or(exit_code),
            error: error.clone().or(result.error),
            cleanup: result.cleanup,
            results_dir: result.had_resource.then(|| prepared.snapshot.output.clone()),
        };
        shared.publish(if unconfirmed { SessionStatus::Unconfirmed(report) } else { SessionStatus::Finished(report) });
        if !unconfirmed || !shared.wait_for_retry() {
            break;
        }
    }
}

fn classify(error: &EnvironmentError) -> ExitCause {
    match error.kind {
        ErrorKind::Cancelled => ExitCause::Stopped,
        ErrorKind::Timeout => ExitCause::TimedOut,
        ErrorKind::OwnershipUnconfirmed => ExitCause::Unknown,
        _ => ExitCause::Failed,
    }
}

fn wait_for_exit(
    prepared: &PreparedLaunch, shared: &Shared, driver: &mut dyn backend::Driver, deadline: Option<Instant>,
) -> Result<Option<i32>, EnvironmentError> {
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return Err(EnvironmentError::new(ErrorKind::Cancelled, "The environment was stopped"));
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err(EnvironmentError::new(ErrorKind::Timeout, "The environment exceeded its run timeout"));
        }
        if let Some(code) = driver.exited(prepared)? {
            return Ok(code);
        }
        shared.wait_for_stop(backend::OBSERVE_INTERVAL);
    }
}
