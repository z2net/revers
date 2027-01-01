use std::{
    fs,
    path::Path,
    sync::atomic::AtomicBool,
    time::Instant,
};

use mxc_sdk::{
    mxc_common::cmdline::{CommandLineContext, cmdline_from_argv_for_context},
    mxc_telemetry::REQUIRED_COLLECTION_ELIGIBLE,
    v1::{
        self, ClipboardPolicy, ContainerRequest, Containment, ErrorCode, FilesystemPolicy, MxcProcess, NetworkAction,
        NetworkEgressPolicy, NetworkIngressPolicy, NetworkPolicy, SpawnOptions, UiPolicy, WaitResult,
    },
};

use crate::{
    Capabilities, Cleanup, EnvironmentError, ErrorKind, LaunchKind, LaunchRequest, PreparedLaunch, Profile, Ready,
    RunReady, RunStreams, Target, scoped_files,
};

use super::{Driver, End, OBSERVE_INTERVAL, check_pending};

#[cfg(test)]
mod acceptance;
#[cfg(test)]
use crate::{DapStreams, DebugReady};
#[cfg(test)]
mod fixture_mode;
#[cfg(test)]
pub(crate) use fixture_mode::FixtureMode;

pub(crate) const SDK_VERSION: &str = "1.3.0";
pub(crate) const ROUTING_DISABLED: bool = !REQUIRED_COLLECTION_ELIGIBLE;

const _: () = assert!(
    ROUTING_DISABLED,
    "Windows PSE requires MXC without telemetry routing. Run Cargo from the Revers project root with its .cargo/config.toml setting MXC_TELEMETRY_COMPONENT_PATH to an empty value.",
);

#[derive(Default)]
pub(super) struct WindowsPse {
    process: Option<MxcProcess>,
    ownership_lost: bool,
    exit_code: Option<i32>,
}

pub(super) fn probe(_profile: &Profile) -> Result<Capabilities, EnvironmentError> {
    check_policy(None)?;
    #[cfg(test)]
    match FixtureMode::of(_profile) {
        Some(FixtureMode::Dap { .. }) =>
            return Ok(Capabilities { run: true, run_gui: false, dap_stdio: true, dap_gui: false }),
        Some(FixtureMode::Gui) => return Ok(Capabilities { run: true, run_gui: true, dap_stdio: false, dap_gui: false }),
        _ => {}
    }
    Ok(Capabilities { run: true, run_gui: false, dap_stdio: false, dap_gui: false })
}

pub(super) fn validate_target(_profile: &Profile, request: &LaunchRequest) -> Result<(), EnvironmentError> {
    #[cfg(test)]
    if let Some(fixture) = FixtureMode::of(_profile) {
        return fixture.validate_target(request);
    }
    if request.kind == LaunchKind::Run && !request.gui
        && matches!(&request.target, Target::Program { path }
            if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")))
    {
        return Ok(());
    }
    Err(EnvironmentError::new(ErrorKind::UnsupportedCapability, "Windows PSE currently supports console Win32 programs"))
}

fn sdk_error(action: &str, error: v1::Error) -> EnvironmentError {
    let kind = match error.code {
        ErrorCode::UnsupportedContainment | ErrorCode::UnsupportedPhase | ErrorCode::PolicyValidation =>
            ErrorKind::UnsupportedCapability,
        ErrorCode::BackendUnavailable => ErrorKind::RuntimeUnavailable,
        ErrorCode::MalformedRequest => ErrorKind::InvalidInput,
        _ => ErrorKind::Io,
    };
    EnvironmentError::new(kind, format!("{action}: {error}"))
}

fn check_policy(request: Option<&ContainerRequest>) -> Result<(), EnvironmentError> {
    let action = if request.is_some() { "Check the prepared Windows PSE policy" } else { "Check Windows PSE on this host" };
    let state = v1::probe(request).map_err(|error| sdk_error(action, error))?;
    if !state.probes.base_container_api_present {
        return Err(EnvironmentError::new(
            ErrorKind::RuntimeUnavailable,
            format!("{action}: {}", state.error.as_deref().unwrap_or("Native ProcessContainer API is unavailable")),
        ));
    }
    if let Some(reason) = state.error {
        return Err(EnvironmentError::new(ErrorKind::UnsupportedCapability, format!("{action}: {reason}")));
    }
    if state.tier != Some("base-container") || state.needs_dacl_augmentation != Some(false) {
        return Err(EnvironmentError::new(
            ErrorKind::UnsupportedCapability,
            format!("{action}: expected native BaseContainer with no DACL augmentation"),
        ));
    }
    #[cfg(test)]
    if request.and_then(|request| request.ui.as_ref()).is_some_and(|policy| !policy.disable) {
        let ui = state.probes.ui_capabilities;
        if !(ui.can_block_clipboard_read && ui.can_block_clipboard_write && ui.can_block_input_injection
            && ui.can_block_input_method_changes && ui.can_block_external_ui_objects && ui.can_block_global_ui_namespace
            && ui.can_block_desktop_switching && ui.can_block_logoff_or_shutdown && ui.can_block_system_parameter_changes
            && ui.can_block_display_settings_changes)
        {
            return Err(EnvironmentError::new(ErrorKind::UnsupportedCapability,
                "The local Windows PSE does not report every required GUI restriction"));
        }
    }
    Ok(())
}

fn native_path(path: &Path) -> Result<String, EnvironmentError> {
    let path = path.to_str().filter(|_| path.is_absolute()).ok_or_else(|| {
        EnvironmentError::new(ErrorKind::InvalidInput, "Windows PSE requires a representable local absolute path")
    })?;
    Ok(path.to_owned())
}

fn command_line(argv: &[String]) -> Result<String, EnvironmentError> {
    // MXC calls CreateProcessW with lpApplicationName = NULL. Windows limits argv[0] to MAX_PATH.
    const MAX_MODULE_PATH: usize = 260;
    const MAX_COMMAND_LINE: usize = 32_767;
    if argv.first().is_none_or(|path| path.encode_utf16().count() >= MAX_MODULE_PATH) {
        return Err(EnvironmentError::new(ErrorKind::InvalidInput, "The Windows executable path is missing or too long"));
    }
    let command = cmdline_from_argv_for_context(argv, CommandLineContext::WindowsCreateProcess)
        .map_err(|_| EnvironmentError::new(ErrorKind::InvalidInput, "Cannot represent the approved Windows arguments"))?;
    if command.encode_utf16().count() >= MAX_COMMAND_LINE {
        return Err(EnvironmentError::new(ErrorKind::InvalidInput, "The approved Windows command line is too long"));
    }
    Ok(command)
}

fn request(prepared: &PreparedLaunch) -> Result<ContainerRequest, EnvironmentError> {
    let snapshot = &prepared.snapshot;
    let selected = &prepared.summary.request;
    validate_target(&prepared.profile, selected)?;
    let temp = snapshot.control.join("temp");
    fs::create_dir(&temp).map_err(|error| EnvironmentError::io("Create Windows PSE temporary directory", error))?;
    let (input_root, input) = scoped_files::open_root(&snapshot.input)
        .map_err(|error| EnvironmentError::io("Verify the read-only input directory", error))?;
    let _target = scoped_files::open_file(&input_root, selected.target.path())
        .map_err(|error| EnvironmentError::io("Verify the staged Windows PSE target", error))?;
    let _cwd = scoped_files::open_directory(&input_root, &selected.cwd)
        .map_err(|error| EnvironmentError::io("Verify the staged working directory", error))?;
    let (_, output) = scoped_files::open_root(&snapshot.output)
        .map_err(|error| EnvironmentError::io("Verify the writable result directory", error))?;
    let (_, temp) = scoped_files::open_root(&temp)
        .map_err(|error| EnvironmentError::io("Verify the writable temporary directory", error))?;
    let system_root = std::env::var_os("SystemRoot").ok_or_else(|| {
        EnvironmentError::new(ErrorKind::RuntimeUnavailable, "Windows PSE requires the local Windows SystemRoot")
    })?;
    let (_, system_root) = scoped_files::open_root(Path::new(&system_root))
        .map_err(|error| EnvironmentError::io("Verify the local Windows SystemRoot", error))?;
    let input_path = native_path(&input)?;
    let output_path = native_path(&output)?;
    let temp_path = native_path(&temp)?;
    let target_path = native_path(&input.join(selected.target.path()))?;
    let argv: Vec<_> = std::iter::once(target_path).chain(selected.args.iter().cloned()).collect();
    let request = ContainerRequest {
        command: command_line(&argv)?,
        filesystem: Some(FilesystemPolicy {
            readonly_paths: vec![input_path.clone()],
            readwrite_paths: vec![output_path.clone(), temp_path.clone()],
            denied_paths: Vec::new(),
            clear_policy_on_exit: Some(true),
        }),
        network: Some(NetworkPolicy {
            egress: Some(NetworkEgressPolicy { default: Some(NetworkAction::Deny), allow: None, deny: None }),
            ingress: Some(NetworkIngressPolicy { default: Some(NetworkAction::Deny), host_loopback: Some(NetworkAction::Deny) }),
            runtime_config: None,
        }),
        ui: Some(UiPolicy { disable: true, clipboard: ClipboardPolicy::None, allow_input_injection: false }),
        timeout_ms: None,
        containment: Containment::Process,
        container_name: None,
        working_directory: Some(native_path(&input.join(&selected.cwd))?),
        environment: Some(vec![
            // PSEC requires both names in a verbatim environment. Only the staged temp is the child's LocalAppData.
            ("SystemRoot".into(), native_path(&system_root)?),
            ("LOCALAPPDATA".into(), temp_path.clone()),
            ("TEMP".into(), temp_path.clone()),
            ("TMP".into(), temp_path),
            ("REVERS_INPUT".into(), input_path),
            ("REVERS_OUTPUT".into(), output_path),
        ]),
        inherit_default_environment: Some(false),
    };
    #[cfg(test)]
    if let Some(fixture) = FixtureMode::of(&prepared.profile) {
        return fixture.apply(prepared, &argv[0], request);
    }
    Ok(request)
}

impl WindowsPse {
    fn read_exit(&mut self) -> Result<Option<WaitResult>, EnvironmentError> {
        let process = self.process.as_mut().ok_or_else(|| {
            EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Windows PSE process ownership was not returned")
        })?;
        process.try_wait_detailed().map_err(|error| sdk_error("Read Windows PSE process status", error))
    }
}

impl Driver for WindowsPse {
    fn start(&mut self, prepared: &PreparedLaunch, deadline: Instant, stop: &AtomicBool) -> Result<Ready, EnvironmentError> {
        check_pending(deadline, Some(stop))?;
        let request = request(prepared)?;
        #[cfg(test)]
        let debug_paths = FixtureMode::of(&prepared.profile).map(|mode| mode.debug_paths(prepared)).transpose()?.flatten();
        check_policy(Some(&request))?;
        check_pending(deadline, Some(stop))?;
        match v1::spawn(request, SpawnOptions::default()) {
            Ok(process) => self.process = Some(process),
            Err(error) => {
                // These SDK results are emitted for validation or availability failures before launch.
                // BackendError also covers failures after CreateProcessW, so it cannot prove absence.
                self.ownership_lost = !matches!(error.code,
                    ErrorCode::MalformedRequest | ErrorCode::UnsupportedContainment | ErrorCode::UnsupportedPhase
                    | ErrorCode::BackendUnavailable | ErrorCode::PolicyValidation);
                return Err(sdk_error("Start the native Windows PSE process", error));
            }
        }
        check_pending(deadline, Some(stop))?;

        let process = self.process.as_mut().expect("Started Windows PSE");
        let missing_pipe = || EnvironmentError::new(ErrorKind::Protocol, "Windows PSE did not provide all three process streams");
        let stdin = process.take_stdin().ok_or_else(missing_pipe)?;
        let stdout = process.take_stdout().ok_or_else(missing_pipe)?;
        let stderr = process.take_stderr().ok_or_else(missing_pipe)?;
        #[cfg(test)]
        if let Some(paths) = debug_paths {
            return Ok(Ready::Debug(DebugReady { streams: DapStreams { stdin, stdout, stderr }, paths }));
        }
        Ok(Ready::Run(RunReady { stdin: Some(stdin), output: Some(RunStreams { stdout, stderr }) }))
    }

    fn exited(&mut self, _prepared: &PreparedLaunch) -> Result<Option<Option<i32>>, EnvironmentError> {
        match self.read_exit()? {
            Some(WaitResult::Exited(code)) => {
                self.exit_code = Some(code);
                Ok(Some(Some(code)))
            }
            Some(WaitResult::TimedOut) => Err(EnvironmentError::new(ErrorKind::Timeout, "Windows PSE reported a process timeout")),
            None => Ok(None),
        }
    }

    fn finish(&mut self, _prepared: &PreparedLaunch, stop: bool, deadline: Instant) -> End {
        let Some(process) = self.process.as_mut() else {
            return if self.ownership_lost {
                End::unknown(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed,
                    "Windows PSE did not return ownership and cannot verify resource cleanup"))
            } else {
                End::absent()
            };
        };
        let result = (|| {
            check_pending(deadline, None)?;
            let mut observed = process.try_wait_detailed().map_err(|error| sdk_error("Read Windows PSE process status", error))?;
            if stop && observed.is_none() {
                process.kill().map_err(|error| EnvironmentError::io("Stop the owned Windows PSE process", error))?;
            }
            while observed.is_none() {
                check_pending(deadline, None)?;
                observed = process.try_wait_detailed().map_err(|error| sdk_error("Read Windows PSE process status", error))?;
                if observed.is_none() {
                    std::thread::sleep(OBSERVE_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
                }
            }
            if let Some(WaitResult::Exited(code)) = observed {
                self.exit_code = Some(code);
            }
            // A terminal status observes only the root. The owning wait also requests job teardown and closes PSEC.
            let code = match process.wait_detailed().map_err(|error| sdk_error("Release the owned Windows PSE process", error))? {
                WaitResult::Exited(code) => Some(code),
                WaitResult::TimedOut => self.exit_code,
            };
            Ok(code)
        })();
        match result {
            Ok(exit_code) => {
                self.process.take();
                End { exit_code, cleanup: Cleanup::Confirmed, had_resource: true, error: None }
            }
            Err(error) => End { exit_code: self.exit_code, ..End::unknown(error) },
        }
    }
}
