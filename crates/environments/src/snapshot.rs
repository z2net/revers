use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

use serde::Serialize;

use crate::{
    EnvironmentError, ErrorKind, LaunchKind, LaunchRequest, Profile, ProfileSource, ProfileSummary, Reader, Session, Target,
    backend, probe, scoped_files, session,
};

#[derive(Clone, Debug)]
pub struct LaunchSummary {
    pub profile: ProfileSummary,
    pub request: LaunchRequest,
    pub files: Vec<PathBuf>,
    pub snapshot_digest: String,
}

#[derive(Debug)]
pub struct PreparedLaunch {
    pub(crate) profile: Profile,
    pub(crate) snapshot: Arc<Snapshot>,
    pub(crate) summary: LaunchSummary,
}

#[derive(Debug)]
pub struct ApprovedLaunch(pub(crate) PreparedLaunch);

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Input {
    pub(crate) relative: PathBuf,
    #[serde(skip)]
    pub(crate) original: PathBuf,
    pub(crate) digest: String,
}

#[derive(Debug)]
pub(crate) struct Snapshot {
    pub(crate) id: String,
    pub(crate) input: PathBuf,
    pub(crate) output: PathBuf,
    pub(crate) control: PathBuf,
    pub(crate) files: Vec<Input>,
    temp: Option<tempfile::TempDir>,
    result_temp: Option<tempfile::TempDir>,
    retain: AtomicBool,
    preserve_output: AtomicBool,
}

impl Snapshot {
    pub(crate) fn retain(&self, value: bool) {
        self.retain.store(value, Ordering::Relaxed);
    }

    pub(crate) fn preserve_output(&self) {
        self.preserve_output.store(true, Ordering::Relaxed);
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if self.retain.load(Ordering::Relaxed) && let Some(temp) = self.temp.take() {
            let _ = temp.keep();
        }
        if self.preserve_output.load(Ordering::Relaxed) && let Some(output) = self.result_temp.take() {
            let _ = output.keep();
        }
    }
}

#[derive(Debug)]
pub struct DapLaunch {
    pub program: String,
    pub cwd: String,
    pub args: Vec<String>,
}

#[derive(Debug)]
pub struct SourcePath {
    pub original: PathBuf,
    pub snapshot: PathBuf,
}

#[derive(Debug)]
pub struct DebugPaths {
    _snapshot: Arc<Snapshot>,
    launch: DapLaunch,
    binary: PathBuf,
    by_host: HashMap<PathBuf, String>,
    by_guest: HashMap<String, SourcePath>,
}

impl DebugPaths {
    pub(crate) fn new(
        prepared: &PreparedLaunch, launch: DapLaunch, mapping: HashMap<PathBuf, String>,
    ) -> Result<Self, EnvironmentError> {
        if mapping.len() != prepared.snapshot.files.len() {
            return Err(EnvironmentError::new(ErrorKind::Protocol, "The guest path map does not match the input snapshot"));
        }
        let mut by_host = HashMap::new();
        let mut by_guest = HashMap::new();
        for input in &prepared.snapshot.files {
            let guest = mapping.get(&input.relative).filter(|path| !path.contains('\0')).ok_or_else(|| {
                EnvironmentError::new(ErrorKind::Protocol, "A staged source has no valid guest path")
            })?;
            by_host.insert(input.original.clone(), guest.clone());
            let source = SourcePath {
                original: input.original.clone(),
                snapshot: prepared.snapshot.input.join(&input.relative),
            };
            if by_guest.insert(guest.clone(), source).is_some() {
                return Err(EnvironmentError::new(ErrorKind::Protocol, "Guest source paths collide"));
            }
        }
        let target = prepared.summary.request.target.path();
        if mapping.get(target) != Some(&launch.program) {
            return Err(EnvironmentError::new(ErrorKind::Protocol, "The guest program does not match the approved target"));
        }
        Ok(Self {
            _snapshot: Arc::clone(&prepared.snapshot),
            launch,
            binary: prepared.snapshot.input.join(target),
            by_host,
            by_guest,
        })
    }

    pub fn launch(&self) -> &DapLaunch {
        &self.launch
    }

    pub fn binary_snapshot(&self) -> &Path {
        &self.binary
    }

    pub fn host_to_guest(&self, original: &Path) -> Option<&str> {
        self.by_host.get(original).or_else(|| {
            let canonical = std::fs::canonicalize(original).ok()?;
            self.by_host.get(&canonical)
        }).map(String::as_str)
    }

    pub fn guest_to_host(&self, guest: &str) -> Option<&SourcePath> {
        self.by_guest.get(guest)
    }

    pub fn sources(&self) -> impl Iterator<Item = (&str, &SourcePath)> {
        self.by_guest.iter().map(|(guest, source)| (guest.as_str(), source))
    }
}

impl Target {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Program { path } | Self::BashScript { path } => path,
        }
    }
}

impl PreparedLaunch {
    pub fn summary(&self) -> &LaunchSummary {
        &self.summary
    }

    pub fn open_target_snapshot(&self) -> Result<Reader, EnvironmentError> {
        let (root, _) = scoped_files::open_root(&self.snapshot.input)
            .map_err(|error| EnvironmentError::io("Open the protected input snapshot", error))?;
        let file = scoped_files::open_file(&root, self.summary.request.target.path())
            .map_err(|error| EnvironmentError::io("Open the approved target snapshot", error))?;
        Ok(Box::new(file))
    }

    pub fn approve(self) -> ApprovedLaunch {
        ApprovedLaunch(self)
    }

    pub(crate) fn guest_path(&self, root: &str, path: &Path, separator: &str) -> String {
        let parts: Vec<_> = path.iter().map(|component| component.to_str().expect("Validated snapshot path")).collect();
        if parts.is_empty() { root.to_owned() } else { format!("{root}{separator}{}", parts.join(separator)) }
    }
}

impl ApprovedLaunch {
    pub fn start(self) -> Result<Session, EnvironmentError> {
        self.0.verify_for_start(|| false)?;
        session::start(self.0)
    }

    /// Return the session control before revalidating approved inputs in the worker.
    /// Verification and cancellation before readiness are reported on the session's ready receiver.
    pub fn start_controlled(self) -> Result<Session, EnvironmentError> {
        session::start_with_preflight(self.0, |prepared, stop| {
            prepared.verify_for_start(|| stop.load(Ordering::Acquire))
        })
    }
}

impl PreparedLaunch {
    fn verify_for_start(&self, stopped: impl Fn() -> bool) -> Result<(), EnvironmentError> {
        let check_stop = || {
            if stopped() {
                Err(EnvironmentError::new(ErrorKind::Cancelled, "Launch cancelled before creating a guest resource"))
            } else {
                Ok(())
            }
        };
        check_stop()?;
        self.profile.verify_tools()?;
        check_stop()?;
        let (root, canonical) = scoped_files::open_root(&self.summary.request.root)
            .map_err(|error| EnvironmentError::io("Reopen the selected input root", error))?;
        if canonical != self.summary.request.root {
            return Err(invalid("The input root changed; review a newly prepared launch"));
        }
        for input in &self.snapshot.files {
            check_stop()?;
            let file = scoped_files::open_file(&root, &input.relative)
                .map_err(|error| EnvironmentError::io("Reopen an approved input", error))?;
            let digest = scoped_files::fingerprint(&file)
                .map_err(|error| EnvironmentError::io("Verify an approved input", error))?;
            if digest != input.digest {
                return Err(invalid(format!("Input changed since review: {}", input.original.display())));
            }
        }
        check_stop()
    }
}

fn invalid(message: impl Into<String>) -> EnvironmentError {
    EnvironmentError::new(ErrorKind::InvalidInput, message)
}

fn input_path(path: &Path) -> Result<PathBuf, EnvironmentError> {
    scoped_files::relative(path).map_err(|_| invalid(format!("Not an ordinary relative input path: {}", path.display())))
}

pub(crate) fn in_root(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let starts_in_root = path.components().zip(root.components()).all(|(path, root)| {
            path.as_os_str().to_string_lossy().to_lowercase() == root.as_os_str().to_string_lossy().to_lowercase()
        });
        starts_in_root && path.components().count() >= root.components().count()
    }
    #[cfg(not(windows))]
    path.starts_with(root)
}

pub fn prepare(profile: &Profile, mut request: LaunchRequest) -> Result<PreparedLaunch, EnvironmentError> {
    if request.args.iter().any(|arg| arg.contains('\0')) {
        return Err(invalid("Program arguments cannot contain NUL"));
    }
    let bash = matches!(request.target, Target::BashScript { .. });
    let target = input_path(request.target.path())?;
    if target.as_os_str().is_empty() || bash && request.kind == LaunchKind::Debug {
        return Err(invalid("Choose a launchable file; Debug requires an ordinary program"));
    }
    request.target = if bash { Target::BashScript { path: target.clone() } } else { Target::Program { path: target.clone() } };
    request.cwd = input_path(&request.cwd)?;
    let selected: BTreeSet<_> = request.files.iter().map(|path| input_path(path)).collect::<Result<_, _>>()?;
    if !selected.contains(&target) || selected.iter().any(|path| path.as_os_str().is_empty()) {
        return Err(invalid("The explicit input selection must include the target file"));
    }
    request.files = selected.into_iter().collect();
    let (root, root_path) = scoped_files::open_root(&request.root)
        .map_err(|error| EnvironmentError::io("Open the selected local root", error))?;
    request.root = root_path;
    let profile_summary = profile.summary();
    if let ProfileSource::Installed { executable, guest_launcher, .. } = &profile_summary.source {
        let tools = std::iter::once(executable.as_path())
            .chain(guest_launcher.as_ref().map(|tool| tool.executable.as_path()));
        if tools.into_iter().any(|tool| in_root(tool, &request.root)) {
            return Err(invalid("The execution provider must be installed outside the selected project root"));
        }
    }
    backend::validate_target(profile, &request)?;
    if !probe(profile)?.supports(request.kind, request.gui) {
        return Err(EnvironmentError::new(ErrorKind::UnsupportedCapability, "The selected environment cannot run this mode"));
    }
    let temp = tempfile::Builder::new().prefix("revers-environment-").tempdir()
        .map_err(|error| EnvironmentError::io("Create private staging", error))?;
    let id = uuid::Uuid::new_v4().to_string();
    let input = temp.path().join("in");
    let control = temp.path().join("control");
    let result_temp = tempfile::Builder::new().prefix("revers-results-").tempdir()
        .map_err(|error| EnvironmentError::io("Create a separate results directory", error))?;
    let output = result_temp.path().to_owned();
    for directory in [&input, &control] {
        fs::create_dir(directory).map_err(|error| EnvironmentError::io("Create a session directory", error))?;
    }
    let mut files = Vec::with_capacity(request.files.len());
    for path in &request.files {
        let Some(parent) = path.parent() else { return Err(invalid("Input file has no parent")) };
        fs::create_dir_all(input.join(parent)).map_err(|error| EnvironmentError::io("Create an input directory", error))?;
        let digest = copy_input(&root, path, &input.join(path))
            .map_err(|error| EnvironmentError::io(&format!("Copy selected file {}", path.display()), error))?;
        let original = fs::canonicalize(request.root.join(path))
            .map_err(|error| EnvironmentError::io("Resolve a selected source name", error))?;
        if !in_root(&original, &request.root) {
            return Err(invalid("A selected source no longer resolves within the approved root"));
        }
        files.push(Input { original, relative: path.clone(), digest });
    }
    if !input.join(&request.cwd).is_dir() {
        return Err(invalid("The working directory must be present in the staged input selection"));
    }
    let encoded = serde_json::to_vec(&files).map_err(|error| invalid(error.to_string()))?;
    let summary = LaunchSummary {
        profile: profile_summary.clone(),
        request,
        files: files.iter().map(|input| input.original.clone()).collect(),
        snapshot_digest: blake3::hash(&encoded).to_hex().to_string(),
    };
    let snapshot = Snapshot {
        id, input, output, control, files, temp: Some(temp), result_temp: Some(result_temp),
        retain: AtomicBool::new(false), preserve_output: AtomicBool::new(false),
    };
    Ok(PreparedLaunch { profile: profile.clone(), snapshot: Arc::new(snapshot), summary })
}

fn copy_input(root: &cap_std::fs::Dir, path: &Path, target: &Path) -> io::Result<String> {
    let mut source = scoped_files::open_file(root, path)?;
    let before = source.metadata()?;
    let mut staged = File::options().read(true).write(true).create_new(true).open(target)?;
    let copied = io::copy(&mut source.by_ref().take(before.len()), &mut staged)?;
    let has_extra = source.read(&mut [0; 1])? != 0;
    let after = source.metadata()?;
    if has_extra || before.len() != copied || after.len() != copied || before.modified().ok() != after.modified().ok() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The input changed while preparing the snapshot"));
    }
    staged.rewind()?;
    scoped_files::fingerprint(&staged)
}

#[cfg(all(test, windows))]
mod tests {
    use std::{sync::mpsc, time::{Duration, Instant}};

    use super::*;
    use crate::{Cleanup, ExitCause, ProfileReview, SessionStatus, WINDOWS_PSE_POLICY};

    #[test]
    fn controlled_start_cancels_before_provider_on_stop_or_drop() {
        let timeout = Duration::from_secs(5);
        for drop_owner in [false, true] {
            let profile = ProfileReview::windows_pse(WINDOWS_PSE_POLICY).unwrap().trust().unwrap();
            let temp = tempfile::tempdir().unwrap();
            let results = tempfile::tempdir().unwrap();
            let request = LaunchRequest {
                kind: LaunchKind::Run, gui: false, root: temp.path().into(), cwd: PathBuf::new(),
                target: Target::Program { path: "unavailable-fixture.exe".into() }, files: Vec::new(), args: Vec::new(),
            };
            let output = results.path().to_owned();
            let snapshot = Snapshot {
                id: uuid::Uuid::new_v4().to_string(), input: temp.path().join("input"), control: temp.path().join("control"),
                output: output.clone(), files: Vec::new(), temp: Some(temp), result_temp: Some(results),
                retain: AtomicBool::new(false), preserve_output: AtomicBool::new(false),
            };
            let summary = LaunchSummary { profile: profile.summary().clone(), request,
                files: Vec::new(), snapshot_digest: String::new() };
            let prepared = PreparedLaunch { profile, snapshot: Arc::new(snapshot), summary };
            let (entered, in_preflight) = mpsc::sync_channel(0);
            let (resume, wait_for_resume) = mpsc::sync_channel(0);
            let session = session::start_with_preflight(prepared, move |_, stop| {
                entered.send(()).unwrap();
                wait_for_resume.recv_timeout(timeout).unwrap();
                assert!(stop.load(Ordering::Acquire));
                Ok(())
            }).unwrap();
            let statuses = session.control.subscribe();
            in_preflight.recv_timeout(timeout).unwrap();
            assert!(matches!(session.control.status(), SessionStatus::Starting));
            let control = if drop_owner {
                drop(session.control);
                None
            } else {
                assert!(session.control.request_stop());
                Some(session.control)
            };
            resume.send(()).unwrap();
            let error = session.ready.recv_timeout(timeout).unwrap().unwrap_err();
            assert_eq!(error.kind, ErrorKind::Cancelled);
            let deadline = Instant::now() + timeout;
            loop {
                match statuses.try_recv() {
                    Ok(SessionStatus::Finished(report)) => {
                        assert!(matches!(report.cause, ExitCause::Stopped));
                        assert!(matches!(report.cleanup, Cleanup::Confirmed));
                        assert!(report.results_dir.is_none() && report.exit_code.is_none());
                        break;
                    }
                    Ok(SessionStatus::Starting | SessionStatus::Stopping) | Err(async_channel::TryRecvError::Empty) => {
                        assert!(Instant::now() < deadline, "No terminal report for cancelled preflight");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    other => panic!("Unexpected cancelled preflight status: {other:?}"),
                }
            }
            drop(control);
            while output.exists() {
                assert!(Instant::now() < deadline, "Cancelled preflight retained the empty results directory");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
