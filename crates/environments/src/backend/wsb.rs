use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    Capabilities, Cleanup, EnvironmentError, ErrorKind, PreparedLaunch, Profile, ProfileSource, Ready, RunReady,
    scoped_files,
};

use super::{COMMAND_OUTPUT_LIMIT, Driver, End, OBSERVE_INTERVAL, capture, check_pending, command, deadline, spawn_gui};

const GUEST_INPUT: &str = r"C:\ReversInput";
const GUEST_OUTPUT: &str = r"C:\ReversOutput";
const GUEST_BOOT: &str = r"C:\ReversBoot";
const LAUNCHER: &str = "revers-wsb-launcher.exe";

#[derive(Default)]
pub(super) struct Sandbox {
    issued: bool,
    id: Option<Uuid>,
    client: Option<Child>,
    next_inspect: Option<Instant>,
}

fn protocol(message: &str) -> EnvironmentError {
    EnvironmentError::new(ErrorKind::Protocol, message)
}

fn requested(
    profile: &Profile, cwd: &Path, args: &[&str], until: Instant, stop: Option<&AtomicBool>,
) -> Result<Vec<u8>, EnvironmentError> {
    let mut command = command(profile, cwd)?;
    command.arg("--raw").args(args);
    capture(command, None, COMMAND_OUTPUT_LIMIT, until, stop)?.success("Windows Sandbox CLI")
}

fn known_id(value: &Value) -> Option<Uuid> {
    let id = value.as_str().or_else(|| {
        let object = value.as_object()?;
        object.iter().find(|(key, _)| key.eq_ignore_ascii_case("id") || key.eq_ignore_ascii_case("sandboxId"))?.1.as_str()
    })?;
    Uuid::parse_str(id).ok().filter(|uuid| !uuid.is_nil())
}

fn listing(profile: &Profile, cwd: &Path, until: Instant) -> Result<Vec<(Uuid, String)>, EnvironmentError> {
    let bytes = requested(profile, cwd, &["list"], until, None)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| protocol("Windows Sandbox list did not return JSON"))?;
    let items = value.as_array().or_else(|| {
        value.as_object()?.iter().find(|(key, _)| key.eq_ignore_ascii_case("sandboxes"))?.1.as_array()
    }).ok_or_else(|| protocol("Windows Sandbox list did not identify its sessions"))?;
    items.iter().map(|item| {
        let id = known_id(item).ok_or_else(|| protocol("Windows Sandbox list returned no recognizable GUID"))?;
        let status = item.as_object().and_then(|object| object.iter().find(|(name, _)| {
            name.eq_ignore_ascii_case("status") || name.eq_ignore_ascii_case("state")
        })).and_then(|(_, status)| status.as_str()).ok_or_else(|| protocol("Windows Sandbox list returned no session state"))?;
        Ok((id, status.to_ascii_lowercase()))
    }).collect()
}

pub(super) fn probe(profile: &Profile, cwd: &Path, until: Instant) -> Result<Capabilities, EnvironmentError> {
    listing(profile, cwd, until)?;
    Ok(Capabilities { run: false, run_gui: true, dap_stdio: false, dap_gui: false })
}

fn escape_xml(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&apos;")
}

fn xml(prepared: &PreparedLaunch, boot: &Path) -> Result<String, EnvironmentError> {
    let mut xml = String::from(concat!(
        "<Configuration><Networking>Disable</Networking><ClipboardRedirection>Disable</ClipboardRedirection>",
        "<PrinterRedirection>Disable</PrinterRedirection><AudioInput>Disable</AudioInput>",
        "<VideoInput>Disable</VideoInput><vGPU>Disable</vGPU><ProtectedClient>Enable</ProtectedClient><MappedFolders>",
    ));
    for (host, guest, readonly) in [
        (prepared.snapshot.input.as_path(), GUEST_INPUT, true),
        (prepared.snapshot.output.as_path(), GUEST_OUTPUT, false),
        (boot, GUEST_BOOT, true),
    ] {
        let host = host.to_str().filter(|path| !path.chars().any(char::is_control))
            .ok_or_else(|| EnvironmentError::new(ErrorKind::InvalidInput, "Sandbox mount path cannot be represented as XML"))?;
        xml.push_str(&format!(
            "<MappedFolder><HostFolder>{}</HostFolder><SandboxFolder>{guest}</SandboxFolder><ReadOnly>{readonly}</ReadOnly></MappedFolder>",
            escape_xml(host.strip_prefix(r"\\?\").unwrap_or(host)),
        ));
    }
    xml.push_str("</MappedFolders>");
    xml.push_str(&format!(
        "<LogonCommand><Command>{GUEST_BOOT}\\{LAUNCHER}</Command></LogonCommand></Configuration>",
    ));
    Ok(xml)
}

fn copy_launcher(prepared: &PreparedLaunch, boot: &Path) -> Result<(), EnvironmentError> {
    let ProfileSource::Installed { guest_launcher: Some(identity), .. } = &prepared.profile.summary().source else {
        return Err(protocol("Missing Windows guest launcher"));
    };
    let parent = identity.executable.parent().ok_or_else(|| protocol("Invalid guest launcher path"))?;
    let name = identity.executable.file_name().ok_or_else(|| protocol("Invalid guest launcher name"))?;
    let copy = || {
        let (source, _) = scoped_files::open_root(parent)?;
        let mut file = scoped_files::open_file(&source, Path::new(name))?;
        let mut dest = fs::File::options().write(true).read(true).create_new(true).open(boot.join(LAUNCHER))?;
        std::io::copy(&mut file, &mut dest)?;
        use std::io::Seek;
        dest.rewind()?;
        scoped_files::fingerprint(&dest)
    };
    let digest = copy().map_err(|error| EnvironmentError::io("Stage the verified guest-only launcher", error))?;
    if digest != identity.digest {
        return Err(EnvironmentError::new(ErrorKind::UntrustedExecutable, "The Windows guest launcher changed after review"));
    }
    Ok(())
}

fn read_state(prepared: &PreparedLaunch, name: &str) -> Result<Option<Value>, EnvironmentError> {
    let read = || {
        let (root, _) = scoped_files::open_root(&prepared.snapshot.output)?;
        let file = scoped_files::open_file(&root, Path::new(name))?;
        let mut bytes = Vec::new();
        file.take(COMMAND_OUTPUT_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > COMMAND_OUTPUT_LIMIT {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Guest status exceeds its byte limit"));
        }
        Ok::<_, std::io::Error>(bytes)
    };
    let bytes = match read() {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(EnvironmentError::io("Read guest session state", error)),
    };
    let state: Value = serde_json::from_slice(&bytes).map_err(|_| protocol("Guest launcher returned invalid status data"))?;
    if state["attempt_id"] != prepared.snapshot.id.as_str() {
        return Err(protocol("Guest launcher status belongs to another attempt"));
    }
    Ok(Some(state))
}

impl Driver for Sandbox {
    fn start(&mut self, prepared: &PreparedLaunch, until: Instant, stop: &AtomicBool) -> Result<Ready, EnvironmentError> {
        let profile = &prepared.profile;
        let snapshot = &prepared.snapshot;
        let request = &prepared.summary.request;
        let boot = snapshot.control.join("guest");
        fs::create_dir(&boot).map_err(|error| EnvironmentError::io("Create Windows Sandbox bootstrap directory", error))?;
        copy_launcher(prepared, &boot)?;
        let manifest = serde_json::to_vec(&json!({
            "schema": 1, "attempt_id": snapshot.id, "target": request.target.path(),
            "cwd": request.cwd, "args": request.args,
        })).map_err(|_| protocol("Cannot encode the Windows guest launch manifest"))?;
        fs::write(boot.join("launch.json"), manifest).map_err(|error| EnvironmentError::io("Save the Windows guest launch manifest", error))?;
        let xml = xml(prepared, &boot)?;
        check_pending(until, Some(stop))?;
        // Refuse pre-existing sessions rather than treating an existing GUID as our own.
        if !listing(profile, &snapshot.control, until)?.is_empty() {
            return Err(EnvironmentError::new(ErrorKind::RuntimeUnavailable, "Close the existing Windows Sandbox before launching another session"));
        }
        self.issued = true;
        let bytes = requested(profile, &snapshot.control, &["start", "--config", &xml], until, Some(stop))?;
        let reply: Value = serde_json::from_slice(&bytes).map_err(|_| protocol("Windows Sandbox start did not return JSON"))?;
        let id = known_id(&reply).ok_or_else(|| protocol("Windows Sandbox start did not provide its own GUID"))?;
        self.id = Some(id);
        fs::write(snapshot.control.join("sandbox-guid"), id.to_string())
            .map_err(|error| EnvironmentError::io("Preserve the owned Sandbox GUID", error))?;
        let id = id.to_string();
        let mut connect = command(profile, &snapshot.control)?;
        connect.args(["connect", "--id", &id]).stdout(Stdio::null()).stderr(Stdio::null());
        self.client = Some(spawn_gui(connect, until, stop)?);
        loop {
            check_pending(until, Some(stop))?;
            if read_state(prepared, "ready.json")?.is_some() {
                return Ok(Ready::Run(RunReady { stdin: None, output: None }));
            }
            std::thread::sleep(OBSERVE_INTERVAL.min(until.saturating_duration_since(Instant::now())));
        }
    }

    fn exited(&mut self, prepared: &PreparedLaunch) -> Result<Option<Option<i32>>, EnvironmentError> {
        if let Some(state) = read_state(prepared, "exit.json")? {
            return Ok(Some(state["exit_code"].as_i64().and_then(|code| i32::try_from(code).ok())));
        }
        if self.next_inspect.is_none_or(|next| Instant::now() >= next) {
            let policy = prepared.profile.summary().policy.stop_timeout;
            self.next_inspect = Some(deadline(policy));
            let id = self.id.expect("Owned Windows Sandbox");
            let list = listing(&prepared.profile, &prepared.snapshot.control, deadline(policy))?;
            if !list.iter().any(|(guid, status)| *guid == id && status != "stopped") {
                return Err(protocol("The owned Windows Sandbox closed without a guest process exit record"));
            }
        }
        Ok(None)
    }

    fn finish(&mut self, prepared: &PreparedLaunch, _stop: bool, until: Instant) -> End {
        if !self.issued {
            return End::absent();
        }
        let Some(id) = self.id else {
            return End::unknown(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Windows Sandbox did not confirm the created GUID"));
        };
        let result = (|| {
            let profile = &prepared.profile;
            let cwd = &prepared.snapshot.control;
            let id_text = id.to_string();
            let state = listing(profile, cwd, until)?.into_iter().find(|(listed, _)| *listed == id);
            if state.is_some_and(|(_, state)| state != "stopped") {
                let stop = requested(profile, cwd, &["stop", "--id", &id_text], until, None);
                let still_running = listing(profile, cwd, until)?.iter().any(|(listed, status)| *listed == id && status != "stopped");
                if still_running {
                    stop?;
                    return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Windows Sandbox did not confirm Stop"));
                }
            }
            let exit = read_state(prepared, "exit.json");
            let code = exit.as_ref().ok().and_then(|state| state.as_ref())
                .and_then(|state| state["exit_code"].as_i64()).and_then(|code| i32::try_from(code).ok());
            Ok(End {
                exit_code: code, cleanup: Cleanup::Confirmed, had_resource: true, error: exit.err(),
            })
        })();
        if let Some(mut client) = self.client.take() {
            let _ = client.kill();
            let _ = client.try_wait();
        }
        result.unwrap_or_else(End::unknown)
    }
}
