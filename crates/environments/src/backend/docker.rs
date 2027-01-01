use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use serde_json::Value;

use crate::{
    Capabilities, Cleanup, DapLaunch, DapStreams, DebugPaths, DebugReady, EnvironmentError, ErrorKind, LaunchKind,
    PreparedLaunch, Profile, Ready, RunReady, RunStreams, Target, profile::BackendConfig,
};

use super::{COMMAND_OUTPUT_LIMIT, Driver, End, OBSERVE_INTERVAL, ProviderChild, capture, check_pending, command, deadline, discard_client, spawn};

const OWNER_LABEL: &str = "org.revers.environment.run";
const INPUT: &str = "/revers/input";
const OUTPUT: &str = "/revers/output";

#[derive(Default)]
pub(super) struct Docker {
    id: Option<String>,
    engine: Option<String>,
    stopped: Option<StoppedContainer>,
    create_issued: bool,
    client: Option<ProviderChild>,
}

#[derive(Clone)]
struct StoppedContainer {
    id: String,
    exit_code: Option<i32>,
}

fn protocol(message: &str) -> EnvironmentError {
    EnvironmentError::new(ErrorKind::Protocol, message)
}

fn docker(profile: &Profile, cwd: &Path) -> Result<Command, EnvironmentError> {
    let BackendConfig::Docker { local_endpoint, .. } = profile.backend() else { unreachable!() };
    let mut command = command(profile, cwd)?;
    command.arg("--host").arg(local_endpoint).arg("--config").arg(cwd);
    Ok(command)
}

fn json(
    profile: &Profile, cwd: &Path, args: &[&str], until: Instant, stop: Option<&AtomicBool>,
) -> Result<Value, EnvironmentError> {
    let mut command = docker(profile, cwd)?;
    command.args(args);
    let bytes = capture(command, None, COMMAND_OUTPUT_LIMIT, until, stop)?.success("Docker inspection")?;
    serde_json::from_slice(&bytes).map_err(|error| EnvironmentError::new(ErrorKind::Protocol, error.to_string()))
}

fn builtin_seccomp(info: &Value) -> bool {
    let Some(options) = info["SecurityOptions"].as_array() else { return false };
    let mut seccomp = options.iter().filter_map(Value::as_str)
        .filter(|option| option.split(',').any(|entry| entry == "name=seccomp"));
    matches!(seccomp.next(), Some("name=seccomp,profile=builtin" | "profile=builtin,name=seccomp"))
        && seccomp.next().is_none()
}

fn image(profile: &Profile, cwd: &Path, until: Instant, stop: Option<&AtomicBool>) -> Result<(Value, String), EnvironmentError> {
    let BackendConfig::Docker { image_id, .. } = profile.backend() else { unreachable!() };
    let info = json(profile, cwd, &["info", "--format", "{{json .}}"], until, stop)?;
    if info["OSType"] != "linux" || !builtin_seccomp(&info) {
        return Err(EnvironmentError::new(ErrorKind::RuntimeUnavailable, "Docker must use a Linux daemon with built-in seccomp"));
    }
    let engine = info["ID"].as_str().filter(|id| !id.trim().is_empty())
        .ok_or_else(|| protocol("Docker did not identify its Engine"))?;
    let image = json(profile, cwd, &["image", "inspect", "--format", "{{json .}}", image_id], until, stop)?;
    if image["Id"] != image_id.as_str() || image["Os"] != "linux"
        || image["Config"]["Volumes"].as_object().is_some_and(|volumes| !volumes.is_empty())
    {
        return Err(protocol("Installed Docker image does not match the pinned Linux image and allowed mounts"));
    }
    Ok((image, engine.to_owned()))
}

pub(super) fn probe(profile: &Profile, cwd: &Path, until: Instant) -> Result<Capabilities, EnvironmentError> {
    image(profile, cwd, until, None)?;
    let BackendConfig::Docker { guest_dap, .. } = profile.backend() else { unreachable!() };
    Ok(Capabilities { run: true, run_gui: false, dap_stdio: guest_dap.is_some(), dap_gui: false })
}

fn mount(path: &Path, guest: &str, read_only: bool) -> Result<String, EnvironmentError> {
    let path = path.to_str().filter(|path| !path.contains(['\r', '\n']))
        .ok_or_else(|| EnvironmentError::new(ErrorKind::InvalidInput, "Docker mount path cannot be represented"))?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let source = format!("source={path}");
    let source = if source.contains([',', '"']) {
        format!("\"{}\"", source.replace('"', "\"\""))
    } else {
        source
    };
    let mode = if read_only { ",readonly" } else { "" };
    Ok(format!("type=bind,{source},target={guest}{mode}"))
}

fn neutralize_image_environment(command: &mut Command, image: &Value) -> Result<(), EnvironmentError> {
    if let Some(entries) = image["Config"]["Env"].as_array() {
        for entry in entries {
            let name = entry.as_str().and_then(|entry| entry.split_once('=')).map(|(name, _)| name)
                .filter(|name| !name.is_empty() && name.bytes().all(|byte| byte == b'_' || byte.is_ascii_alphanumeric()))
                .ok_or_else(|| protocol("Docker image has an unsupported environment variable definition"))?;
            if name != "PATH" {
                command.arg("--env").arg(format!("{name}="));
            }
        }
    }
    command.args(["--env", "PATH=/usr/bin:/bin"]);
    Ok(())
}

fn inspect(prepared: &PreparedLaunch, id: &str, until: Instant) -> Result<Value, EnvironmentError> {
    json(&prepared.profile, &prepared.snapshot.control, &["container", "inspect", "--format", "{{json .}}", id], until, None)
}

fn own(value: &Value, prepared: &PreparedLaunch, id: &str) -> Result<(), EnvironmentError> {
    if value["Id"] != id || value["Config"]["Labels"][OWNER_LABEL] != prepared.snapshot.id.as_str() {
        return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Docker resource does not match this environment session"));
    }
    Ok(())
}

fn isolation(value: &Value) -> Result<(), EnvironmentError> {
    let host = &value["HostConfig"];
    let cap = host["CapDrop"].as_array().is_some_and(|entries| entries.iter().any(|entry| entry == "ALL"));
    let security = host["SecurityOpt"].as_array().is_some_and(|entries| {
        entries.iter().any(|entry| entry == "no-new-privileges=true" || entry == "no-new-privileges")
            && entries.iter().all(|entry| !entry.as_str().is_some_and(|entry| entry.starts_with("seccomp")))
    });
    let mounts = value["Mounts"].as_array().is_some_and(|mounts| {
        mounts.len() == 2 && mounts.iter().any(|mount| mount["Type"] == "bind" && mount["Destination"] == INPUT
            && mount["RW"] == false) && mounts.iter().any(|mount| mount["Type"] == "bind" && mount["Destination"] == OUTPUT
            && mount["RW"] == true)
    });
    if host["NetworkMode"] != "none" || host["Privileged"] != false || value["Config"]["Tty"] != false
        || !cap || !security || !mounts
    {
        return Err(protocol("Docker did not apply the required offline, privilege, mount, and stream settings"));
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn exit_code(value: &Value) -> Option<i32> {
    value["State"]["ExitCode"].as_i64().and_then(|code| i32::try_from(code).ok())
}

fn listed_container(bytes: &[u8], id: &str) -> Result<bool, EnvironmentError> {
    let text = std::str::from_utf8(bytes).map_err(|_| protocol("Docker returned an invalid container listing"))?;
    let mut ids = text.lines().filter(|line| !line.is_empty());
    match (ids.next(), ids.next()) {
        (None, _) => Ok(false),
        (Some(found), None) if found == id => Ok(true),
        _ => Err(protocol("Docker did not return the requested container identity")),
    }
}

fn verify_engine(expected: Option<&str>, observed: Option<&str>) -> Result<(), EnvironmentError> {
    if expected.is_none() || expected != observed {
        return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Docker Engine changed after this attempt started"));
    }
    Ok(())
}

fn removal_report(stopped: &StoppedContainer, error: EnvironmentError, observation: Result<bool, EnvironmentError>) -> End {
    match observation {
        Ok(false) => End { exit_code: stopped.exit_code, cleanup: Cleanup::Confirmed, had_resource: true, error: None },
        Ok(true) => End { exit_code: stopped.exit_code, cleanup: Cleanup::Failed(error), had_resource: true, error: None },
        Err(_) => End { exit_code: stopped.exit_code, ..End::unknown(error) },
    }
}

impl Docker {
    fn resolve_id(&mut self, prepared: &PreparedLaunch, until: Instant) -> Result<Option<String>, EnvironmentError> {
        if let Some(id) = &self.id {
            return Ok(Some(id.clone()));
        }
        let mut command = docker(&prepared.profile, &prepared.snapshot.control)?;
        command.args(["container", "ls", "--all", "--quiet", "--no-trunc", "--filter"])
            .arg(format!("label={OWNER_LABEL}={}", prepared.snapshot.id));
        let result = capture(command, None, COMMAND_OUTPUT_LIMIT, until, None)?.success("Find the owned Docker container")?;
        let text = std::str::from_utf8(&result).map_err(|_| protocol("Docker returned an invalid container ID"))?;
        let mut lines = text.lines().filter(|line| !line.is_empty());
        match (lines.next(), lines.next()) {
            (None, _) => Ok(None),
            (Some(id), None) if valid_id(id) => {
                self.id = Some(id.to_owned());
                Ok(self.id.clone())
            }
            _ => Err(protocol("Docker did not identify a unique owned container")),
        }
    }

    fn check_engine(&self, prepared: &PreparedLaunch, until: Instant) -> Result<(), EnvironmentError> {
        let value = json(&prepared.profile, &prepared.snapshot.control, &["info", "--format", "{{json .ID}}"], until, None)?;
        verify_engine(self.engine.as_deref(), value.as_str())
    }

    fn stopped_container_is_present(
        &self, prepared: &PreparedLaunch, stopped: &StoppedContainer, until: Instant,
    ) -> Result<bool, EnvironmentError> {
        self.check_engine(prepared, until)?;
        let mut command = docker(&prepared.profile, &prepared.snapshot.control)?;
        command.args(["container", "ls", "--all", "--quiet", "--no-trunc", "--filter"])
            .arg(format!("id={}", stopped.id));
        let bytes = capture(command, None, COMMAND_OUTPUT_LIMIT, until, None)?.success("Check the stopped Docker container")?;
        if !listed_container(&bytes, &stopped.id)? {
            self.check_engine(prepared, until)?;
            return Ok(false);
        }
        let state = inspect(prepared, &stopped.id, until)?;
        own(&state, prepared, &stopped.id)?;
        if state["State"]["Running"] != false {
            return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "The stopped Docker container is now running"));
        }
        Ok(true)
    }
}

impl Driver for Docker {
    fn start(&mut self, prepared: &PreparedLaunch, until: Instant, stop: &AtomicBool) -> Result<Ready, EnvironmentError> {
        let profile = &prepared.profile;
        let snapshot = &prepared.snapshot;
        let request = &prepared.summary.request;
        let BackendConfig::Docker { image_id, guest_bash, guest_dap, .. } = profile.backend() else { unreachable!() };
        let (image, engine) = image(profile, &snapshot.control, until, Some(stop))?;
        self.engine = Some(engine);
        let target = prepared.guest_path(INPUT, request.target.path(), "/");
        let cwd = prepared.guest_path(INPUT, &request.cwd, "/");
        let debug = request.kind == LaunchKind::Debug;
        let entrypoint = match (&request.target, request.kind) {
            (_, LaunchKind::Debug) => guest_dap.as_deref().ok_or_else(|| protocol("The Docker image has no configured DAP adapter"))?,
            (Target::BashScript { .. }, LaunchKind::Run) => guest_bash.as_deref().ok_or_else(|| protocol("The Docker image has no configured Bash"))?,
            (Target::Program { .. }, LaunchKind::Run) => &target,
        };
        let mut create = docker(profile, &snapshot.control)?;
        create.args(["container", "create", "--pull=never", "--network=none", "--restart=no", "--no-healthcheck",
            "--cap-drop=ALL", "--security-opt=no-new-privileges=true", "--label"])
            .arg(format!("{OWNER_LABEL}={}", snapshot.id))
            .arg("--mount").arg(mount(&snapshot.input, INPUT, true)?)
            .arg("--mount").arg(mount(&snapshot.output, OUTPUT, false)?)
            .args(["--workdir", &cwd, "--entrypoint", entrypoint]);
        if debug {
            create.arg("--interactive");
        }
        neutralize_image_environment(&mut create, &image)?;
        create.arg(image_id);
        if !debug {
            if matches!(request.target, Target::BashScript { .. }) {
                create.args(["--noprofile", "--norc", "--", &target]);
            }
            create.args(&request.args);
        }
        check_pending(until, Some(stop))?;
        self.create_issued = true;
        let result = capture(create, None, COMMAND_OUTPUT_LIMIT, until, Some(stop))?.success("Create offline Docker container")?;
        let id = std::str::from_utf8(&result).ok().map(str::trim).filter(|id| valid_id(id))
            .ok_or_else(|| protocol("Docker did not return the created container ID"))?.to_owned();
        self.id = Some(id.clone());
        std::fs::write(snapshot.control.join("docker-container-id"), &id)
            .map_err(|error| EnvironmentError::io("Preserve Docker ownership", error))?;
        let state = inspect(prepared, &id, until)?;
        own(&state, prepared, &id)?;
        isolation(&state)?;
        let mut start = docker(profile, &snapshot.control)?;
        start.args(["container", "start", "--attach"]);
        if debug {
            start.arg("--interactive").stdin(Stdio::piped());
        }
        start.arg(&id);
        self.client = Some(spawn(start, until, Some(stop))?);
        loop {
            check_pending(until, Some(stop))?;
            let state = inspect(prepared, &id, until)?;
            own(&state, prepared, &id)?;
            if state["State"]["Running"] == true || state["State"]["Status"] == "exited" {
                break;
            }
            let client = self.client.as_mut().expect("Attached Docker client");
            if client.try_wait().map_err(|error| EnvironmentError::io("Observe Docker attached start", error))?.is_some() {
                return Err(protocol("Docker attach ended before container start was confirmed"));
            }
            std::thread::sleep(OBSERVE_INTERVAL.min(until.saturating_duration_since(Instant::now())));
        }
        let client = self.client.as_mut().expect("Attached Docker client");
        let stdout = Box::new(client.stdout().take().expect("piped Docker stdout"));
        let stderr = Box::new(client.stderr().take().expect("piped Docker stderr"));
        if debug {
            let stdin = Box::new(client.stdin().take().expect("piped Docker stdin"));
            let mapping: HashMap<_, _> = snapshot.files.iter().map(|file| {
                (file.relative.clone(), prepared.guest_path(INPUT, &file.relative, "/"))
            }).collect();
            let launch = DapLaunch { program: target, cwd, args: request.args.clone() };
            let paths = DebugPaths::new(prepared, launch, mapping)?;
            Ok(Ready::Debug(DebugReady { streams: DapStreams { stdin, stdout, stderr }, paths }))
        } else {
            Ok(Ready::Run(RunReady { stdin: None, output: Some(RunStreams { stdout, stderr }) }))
        }
    }

    fn exited(&mut self, prepared: &PreparedLaunch) -> Result<Option<Option<i32>>, EnvironmentError> {
        let client = self.client.as_mut().expect("Attached Docker client");
        if client.try_wait().map_err(|error| EnvironmentError::io("Observe attached Docker client", error))?.is_none() {
            return Ok(None);
        }
        let id = self.id.as_deref().expect("Created Docker container");
        let state = inspect(prepared, id, deadline(prepared.profile.summary().policy.stop_timeout))?;
        own(&state, prepared, id)?;
        if state["State"]["Running"] != false {
            return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Docker attach closed while the container was still running"));
        }
        Ok(Some(exit_code(&state)))
    }

    fn finish(&mut self, prepared: &PreparedLaunch, stop: bool, until: Instant) -> End {
        if !self.create_issued {
            return End::absent();
        }
        if stop {
            discard_client(&mut self.client);
        }
        let stopped = (|| {
            if let Some(stopped) = &self.stopped {
                return Ok(stopped.clone());
            }
            self.check_engine(prepared, until)?;
            let Some(id) = self.resolve_id(prepared, until)? else {
                return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Docker create was requested but its result is not known"));
            };
            let mut state = inspect(prepared, &id, until)?;
            own(&state, prepared, &id)?;
            if stop && state["State"]["Running"] == true {
                let mut command = docker(&prepared.profile, &prepared.snapshot.control)?;
                command.args(["container", "stop", &id]);
                let attempt = capture(command, None, COMMAND_OUTPUT_LIMIT, until, None)?.success("Stop owned Docker container");
                state = inspect(prepared, &id, until)?;
                if state["State"]["Running"] != false {
                    attempt?;
                }
            }
            own(&state, prepared, &id)?;
            if state["State"]["Running"] != false {
                return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Docker did not confirm the container stopped"));
            }
            Ok(StoppedContainer { id, exit_code: (state["State"]["Status"] != "created").then(|| exit_code(&state)).flatten() })
        })();
        discard_client(&mut self.client);
        let stopped = match stopped {
            Ok(result) => result,
            Err(error) => return End::unknown(error),
        };
        let retry = self.stopped.is_some();
        self.stopped = Some(stopped.clone());
        let confirmed = || End {
            exit_code: stopped.exit_code, cleanup: Cleanup::Confirmed, had_resource: true, error: None,
        };
        if retry {
            match self.stopped_container_is_present(prepared, &stopped, until) {
                Ok(false) => return confirmed(),
                Ok(true) => {}
                Err(error) => return End::unknown(error),
            }
        }
        let removed = (|| {
            let mut command = docker(&prepared.profile, &prepared.snapshot.control)?;
            command.args(["container", "rm", &stopped.id]);
            capture(command, None, COMMAND_OUTPUT_LIMIT, until, None)?.success("Remove owned Docker container")?;
            Ok::<_, EnvironmentError>(())
        })();
        if let Err(error) = removed {
            return removal_report(&stopped, error, self.stopped_container_is_present(prepared, &stopped, until));
        }
        confirmed()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn docker_reconciles_owned_removal_and_requires_builtin_seccomp() {
        let builtin = json!({"SecurityOptions": ["name=seccomp,profile=builtin", "name=cgroupns"]});
        assert!(builtin_seccomp(&builtin));
        for options in [
            json!(["name=seccomp"]),
            json!(["name=seccomp,profile=unconfined"]),
            json!(["name=seccomp,profile=custom"]),
            json!(["name=seccomp,profile=builtin", "name=seccomp,profile=unconfined"]),
            json!([]),
        ] {
            assert!(!builtin_seccomp(&json!({"SecurityOptions": options})));
        }

        let stopped = StoppedContainer { id: "a".repeat(64), exit_code: Some(0) };
        let lost_reply = protocol("Docker did not return the removal response");
        let absent = verify_engine(Some("own-engine"), Some("own-engine"))
            .and_then(|()| listed_container(b"", &stopped.id));
        let outcome = removal_report(&stopped, lost_reply.clone(), absent);
        assert!(matches!(outcome.cleanup, Cleanup::Confirmed));
        assert_eq!(outcome.exit_code, Some(0));
        let present = listed_container(format!("{}\n", stopped.id).as_bytes(), &stopped.id);
        assert!(matches!(removal_report(&stopped, lost_reply.clone(), present).cleanup, Cleanup::Failed(_)));
        let wrong_engine = verify_engine(Some("own-engine"), Some("other-engine"))
            .and_then(|()| listed_container(b"", &stopped.id));
        assert!(matches!(removal_report(&stopped, lost_reply.clone(), wrong_engine).cleanup, Cleanup::Unconfirmed));
        let foreign_id = listed_container(b"another container\n", &stopped.id);
        assert!(matches!(removal_report(&stopped, lost_reply, foreign_id).cleanup, Cleanup::Unconfirmed));
    }
}
