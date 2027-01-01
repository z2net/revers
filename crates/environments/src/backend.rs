mod bridge;
mod docker;
#[cfg(windows)]
pub(crate) mod windows_pse;
mod wsb;

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use process_wrap::std::{ChildWrapper, CommandWrap, KillOnDrop};

use crate::{
    Capabilities, Cleanup, EnvironmentError, ErrorKind, LaunchKind, LaunchRequest, PreparedLaunch, Profile, ProfileSource,
    Ready, Target, profile::BackendConfig,
};

// A scheduling cadence, independent of the profile's startup and stop deadlines.
pub(crate) const OBSERVE_INTERVAL: Duration = Duration::from_millis(50);
const COMMAND_OUTPUT_LIMIT: u64 = 1024 * 1024;
type ProviderChild = Box<dyn ChildWrapper>;

pub(crate) struct End {
    pub(crate) exit_code: Option<i32>,
    pub(crate) cleanup: Cleanup,
    pub(crate) had_resource: bool,
    pub(crate) error: Option<EnvironmentError>,
}

impl End {
    fn absent() -> Self {
        Self { exit_code: None, cleanup: Cleanup::Confirmed, had_resource: false, error: None }
    }

    fn unknown(error: EnvironmentError) -> Self {
        Self { exit_code: None, cleanup: Cleanup::Unconfirmed, had_resource: true, error: Some(error) }
    }
}

pub(crate) trait Driver: Send {
    fn start(&mut self, prepared: &PreparedLaunch, deadline: Instant, stop: &AtomicBool) -> Result<Ready, EnvironmentError>;
    fn exited(&mut self, prepared: &PreparedLaunch) -> Result<Option<Option<i32>>, EnvironmentError>;
    fn finish(&mut self, prepared: &PreparedLaunch, stop: bool, deadline: Instant) -> End;
}

pub(crate) fn driver(prepared: &PreparedLaunch) -> Box<dyn Driver> {
    match prepared.profile.backend() {
        BackendConfig::Docker { .. } => Box::new(docker::Docker::default()),
        BackendConfig::WindowsSandbox { .. } => Box::new(wsb::Sandbox::default()),
        BackendConfig::Bridge { .. } => Box::new(bridge::Bridge::default()),
        #[cfg(windows)]
        BackendConfig::WindowsPse { .. } => Box::new(windows_pse::WindowsPse::default()),
    }
}

pub(crate) fn probe(profile: &Profile) -> Result<Capabilities, EnvironmentError> {
    let installed_probe: fn(&Profile, &Path, Instant) -> Result<Capabilities, EnvironmentError> = match profile.backend() {
        BackendConfig::Docker { .. } => docker::probe,
        BackendConfig::WindowsSandbox { .. } => wsb::probe,
        BackendConfig::Bridge { .. } => bridge::probe,
        #[cfg(windows)]
        BackendConfig::WindowsPse { .. } => return windows_pse::probe(profile),
    };
    let directory = tempfile::Builder::new().prefix("revers-provider-").tempdir()
        .map_err(|error| EnvironmentError::io("Prepare a private provider working directory", error))?;
    installed_probe(profile, directory.path(), deadline(profile.summary().policy.startup_timeout))
}

pub(crate) fn validate_target(profile: &Profile, request: &LaunchRequest) -> Result<(), EnvironmentError> {
    let supports = match profile.backend() {
        BackendConfig::Docker { guest_bash, guest_dap, .. } => {
            !request.gui && match (&request.target, request.kind) {
                (Target::BashScript { .. }, LaunchKind::Run) => guest_bash.is_some(),
                (Target::Program { .. }, LaunchKind::Debug) => guest_dap.is_some(),
                (Target::Program { .. }, LaunchKind::Run) => true,
                _ => false,
            }
        }
        BackendConfig::WindowsSandbox { .. } => {
            request.gui && request.kind == LaunchKind::Run && request.target.path()
                .extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
                && matches!(request.target, Target::Program { .. })
        }
        BackendConfig::Bridge { .. } => true,
        #[cfg(windows)]
        BackendConfig::WindowsPse { .. } => return windows_pse::validate_target(profile, request),
    };
    if !supports {
        return Err(EnvironmentError::new(ErrorKind::UnsupportedCapability, "This profile cannot execute the selected target type"));
    }
    Ok(())
}

pub(crate) fn deadline(timeout: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(timeout).unwrap_or(now)
}

fn check_pending(deadline: Instant, stop: Option<&AtomicBool>) -> Result<(), EnvironmentError> {
    if stop.is_some_and(|stop| stop.load(Ordering::Acquire)) {
        return Err(EnvironmentError::new(ErrorKind::Cancelled, "Environment launch cancelled"));
    }
    if Instant::now() >= deadline {
        return Err(EnvironmentError::new(ErrorKind::Timeout, "The provider exceeded its timeout"));
    }
    Ok(())
}

fn command(profile: &Profile, cwd: &Path) -> Result<Command, EnvironmentError> {
    profile.verify_tools()?;
    let ProfileSource::Installed { executable, .. } = &profile.summary().source else {
        return Err(EnvironmentError::new(ErrorKind::InvalidProfile, "An installed provider executable is required"));
    };
    let mut command = Command::new(executable);
    command.current_dir(cwd).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for key in ["SystemRoot", "SystemDrive"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.env("TEMP", cwd).env("TMP", cwd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command)
}

fn spawn(command: Command, deadline: Instant, stop: Option<&AtomicBool>) -> Result<ProviderChild, EnvironmentError> {
    check_pending(deadline, stop)?;
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(windows)]
    {
        use process_wrap::std::{CreationFlags, JobObject};
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(JobObject);
    }
    command.spawn().map_err(|error| EnvironmentError::new(
        ErrorKind::RuntimeUnavailable, format!("Cannot start the installed environment provider: {error}"),
    ))
}

fn spawn_gui(mut command: Command, deadline: Instant, stop: &AtomicBool) -> Result<Child, EnvironmentError> {
    check_pending(deadline, Some(stop))?;
    command.spawn().map_err(|error| EnvironmentError::new(
        ErrorKind::RuntimeUnavailable, format!("Cannot start the installed environment provider: {error}"),
    ))
}

struct Captured {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Captured {
    fn success(self, action: &str) -> Result<Vec<u8>, EnvironmentError> {
        if self.status.success() {
            Ok(self.stdout)
        } else {
            Err(EnvironmentError::new(ErrorKind::RuntimeUnavailable, format!(
                "{action} failed ({}): {}", self.status, String::from_utf8_lossy(&self.stderr).trim(),
            )))
        }
    }
}

fn collect(stream: impl Read + Send + 'static, limit: u64) -> std::sync::mpsc::Receiver<io::Result<Vec<u8>>> {
    let (send, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let value = stream.take(limit.saturating_add(1)).read_to_end(&mut bytes).and_then(|_| {
            if bytes.len() as u64 > limit {
                Err(io::Error::new(io::ErrorKind::InvalidData, "Provider reply exceeded its byte limit"))
            } else {
                Ok(bytes)
            }
        });
        let _ = send.send(value);
    });
    result
}

fn capture(
    mut command: Command, request: Option<Vec<u8>>, limit: u64, deadline: Instant, stop: Option<&AtomicBool>,
) -> Result<Captured, EnvironmentError> {
    if request.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = spawn(command, deadline, stop)?;
    let stdout = collect(child.stdout().take().expect("piped provider stdout"), limit);
    let stderr = collect(child.stderr().take().expect("piped provider stderr"), COMMAND_OUTPUT_LIMIT);
    if let Some(request) = request {
        let mut stdin = child.stdin().take().expect("piped provider stdin");
        std::thread::spawn(move || { let _ = stdin.write_all(&request); });
    }
    let result = (|| {
        loop {
            check_pending(deadline, stop)?;
            if let Some(status) = child.try_wait().map_err(|error| EnvironmentError::io("Wait for the provider", error))? {
                let stdout = receive_io(&stdout, deadline, stop)?;
                let stderr = receive_io(&stderr, deadline, stop)?;
                return Ok(Captured { status, stdout, stderr });
            }
            std::thread::sleep(OBSERVE_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
        }
    })();
    if result.is_err() {
        let _ = child.start_kill();
    }
    result
}

fn receive_io<T>(
    receiver: &std::sync::mpsc::Receiver<io::Result<T>>, deadline: Instant, stop: Option<&AtomicBool>,
) -> Result<T, EnvironmentError> {
    loop {
        check_pending(deadline, stop)?;
        match receiver.recv_timeout(OBSERVE_INTERVAL.min(deadline.saturating_duration_since(Instant::now()))) {
            Ok(result) => return result.map_err(|error| EnvironmentError::io("Read provider output", error)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(EnvironmentError::new(ErrorKind::Io, "The provider pipe closed before a reply"));
            }
        }
    }
}

fn discard_client(child: &mut Option<ProviderChild>) {
    if let Some(mut child) = child.take() {
        let _ = child.start_kill();
        let _ = child.try_wait();
    }
}
