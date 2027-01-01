mod backend;
mod profile;
mod session;
mod scoped_files;
mod snapshot;

use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

pub use profile::{
    BackendKind, DockerSummary, GuestKind, IsolationPolicy, Profile, ProfileConfig, ProfileReview, ProfileSource,
    ProfileSummary, ToolIdentity, TrustStamp, WINDOWS_PSE_POLICY, probe,
};
pub use session::{
    Cleanup, DapStreams, DebugReady, ExitCause, ExitReport, Ready, RunReady, RunStreams,
    Session, SessionControl, SessionStatus,
};
pub use snapshot::{ApprovedLaunch, DapLaunch, DebugPaths, LaunchSummary, PreparedLaunch, SourcePath, prepare};

pub type Reader = Box<dyn Read + Send>;
pub type Writer = Box<dyn Write + Send>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchKind {
    Run,
    Debug,
}

#[derive(Clone, Debug)]
pub enum Target {
    Program { path: PathBuf },
    BashScript { path: PathBuf },
}

#[derive(Clone, Debug)]
pub struct LaunchRequest {
    pub kind: LaunchKind,
    pub gui: bool,
    pub root: PathBuf,
    pub files: Vec<PathBuf>,
    pub target: Target,
    pub cwd: PathBuf,
    pub args: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaunchPolicy {
    pub startup_timeout: Duration,
    pub stop_timeout: Duration,
    pub run_timeout: Option<Duration>,
    pub bridge_max_frame_bytes: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    pub run: bool,
    pub run_gui: bool,
    pub dap_stdio: bool,
    pub dap_gui: bool,
}

impl Capabilities {
    pub fn supports(self, kind: LaunchKind, gui: bool) -> bool {
        match (kind, gui) {
            (LaunchKind::Run, false) => self.run,
            (LaunchKind::Run, true) => self.run_gui,
            (LaunchKind::Debug, false) => self.dap_stdio,
            (LaunchKind::Debug, true) => self.dap_gui,
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct EnvironmentError {
    pub kind: ErrorKind,
    pub message: String,
}

impl EnvironmentError {
    pub(crate) fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }

    pub(crate) fn io(action: &str, error: std::io::Error) -> Self {
        Self::new(ErrorKind::Io, format!("{action}: {error}"))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    InvalidProfile,
    UntrustedExecutable,
    InvalidInput,
    UnsupportedCapability,
    RuntimeUnavailable,
    Protocol,
    Io,
    Cancelled,
    Timeout,
    OwnershipUnconfirmed,
}
