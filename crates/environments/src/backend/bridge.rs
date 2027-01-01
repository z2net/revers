use std::collections::HashMap;
use std::fs;
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{atomic::AtomicBool, mpsc};
use std::time::Instant;

use serde::{Deserialize, Deserializer, Serialize, de::{self, MapAccess, SeqAccess, Visitor}};
use serde_json::{Value, json};

use crate::{
    Capabilities, Cleanup, DapLaunch, DapStreams, DebugPaths, DebugReady, EnvironmentError, ErrorKind, GuestKind,
    LaunchKind, PreparedLaunch, Profile, Ready, RunReady, RunStreams, Target, profile::BackendConfig,
};

use super::{Driver, End, OBSERVE_INTERVAL, ProviderChild, capture, check_pending, command, deadline, discard_client, receive_io, spawn};

#[derive(Default)]
pub(super) struct Bridge {
    issued: bool,
    proof: Option<Proof>,
    attached: Option<ProviderChild>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Proof {
    attempt_id: String,
    resource_id: String,
    ownership_proof: String,
}

fn wire_error(message: impl Into<String>) -> EnvironmentError {
    EnvironmentError::new(ErrorKind::Protocol, message)
}

fn encode(profile: &Profile, operation: &str, payload: Value) -> Result<Vec<u8>, EnvironmentError> {
    let BackendConfig::Bridge { target_id, .. } = profile.backend() else { unreachable!() };
    let mut payload = payload.as_object().cloned().ok_or_else(|| wire_error("Invalid local bridge request"))?;
    payload.insert("operation".into(), json!(operation));
    payload.insert("target_id".into(), json!(target_id));
    payload.insert("protocol".into(), json!(1));
    let mut bytes = serde_json::to_vec(&payload).map_err(|error| wire_error(error.to_string()))?;
    bytes.push(b'\n');
    if bytes.len() as u64 > limit(profile) {
        return Err(wire_error("Bridge request exceeds the control byte limit"));
    }
    Ok(bytes)
}

fn limit(profile: &Profile) -> u64 {
    u64::from(profile.summary().policy.bridge_max_frame_bytes.expect("Validated bridge profile"))
}

fn parse(profile: &Profile, bytes: &[u8], operation: &str) -> Result<Value, EnvironmentError> {
    let BackendConfig::Bridge { target_id, .. } = profile.backend() else { unreachable!() };
    let line = bytes.strip_suffix(b"\n").filter(|line| !line.contains(&b'\n'))
        .ok_or_else(|| wire_error("Expected exactly one newline-terminated bridge reply"))?;
    let value: UniqueValue = serde_json::from_slice(line).map_err(|_| wire_error("Bridge reply contains invalid or ambiguous JSON"))?;
    let value = value.0;
    if value["protocol"] != 1 || value["operation"] != operation || value["target_id"] != target_id.as_str()
        || value["ok"].as_bool().is_none()
    {
        return Err(wire_error("Bridge reply did not match the requested protocol operation and target"));
    }
    Ok(value)
}

struct UniqueValue(Value);

impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueVisitor;

        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueValue;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("JSON without duplicate object fields")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Null))
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::Bool(value)))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::from(value)))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                self.visit_string(value.to_owned())
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(UniqueValue(Value::String(value)))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                while let Some(UniqueValue(value)) = access.next_element()? {
                    values.push(value);
                }
                Ok(UniqueValue(Value::Array(values)))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, UniqueValue(value))) = access.next_entry()? {
                    if values.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate bridge field"));
                    }
                }
                Ok(UniqueValue(Value::Object(values)))
            }
        }

        deserializer.deserialize_any(UniqueVisitor)
    }
}

fn rejection(reply: &Value) -> EnvironmentError {
    let kind = match reply["code"].as_str() {
        Some("unavailable") => ErrorKind::RuntimeUnavailable,
        Some("policy_denied" | "unsupported_version") => ErrorKind::UnsupportedCapability,
        _ => ErrorKind::Protocol,
    };
    EnvironmentError::new(kind, "The registered bridge rejected the operation")
}

fn control(
    profile: &Profile, cwd: &Path, operation: &str, payload: Value, until: Instant, stop: Option<&AtomicBool>,
) -> Result<Value, EnvironmentError> {
    let mut command = command(profile, cwd)?;
    command.args(["--revers-environment-stdio", "control"]);
    let request = encode(profile, operation, payload)?;
    let output = capture(command, Some(request), limit(profile), until, stop)?;
    let reply = parse(profile, &output.stdout, operation)?;
    if reply["ok"] == true && !output.status.success() {
        return Err(wire_error("Bridge claimed success but its control process failed"));
    }
    Ok(reply)
}

pub(super) fn probe(profile: &Profile, cwd: &Path, until: Instant) -> Result<Capabilities, EnvironmentError> {
    let reply = control(profile, cwd, "hello", json!({"isolation":"strict_offline"}), until, None)?;
    if reply["ok"] == false {
        return Err(rejection(&reply));
    }
    let guest = serde_json::from_value::<GuestKind>(reply["guest"].clone())
        .map_err(|_| wire_error("Bridge did not declare a supported guest"));
    if reply["isolation"] != "strict_offline" || guest? != profile.summary().guest {
        return Err(wire_error("Bridge did not confirm the selected guest and strict offline policy"));
    }
    serde_json::from_value(reply["capabilities"].clone()).map_err(|error| wire_error(error.to_string()))
}

fn proof_value(proof: &Proof) -> Value {
    json!({
        "attempt_id": proof.attempt_id,
        "resource_id": proof.resource_id,
        "ownership_proof": proof.ownership_proof,
    })
}

fn verify_resource(reply: &Value, proof: &Proof) -> Result<(), EnvironmentError> {
    if reply["attempt_id"] != proof.attempt_id.as_str() || reply["resource_id"] != proof.resource_id.as_str() {
        return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Bridge resource did not match the owned launch"));
    }
    Ok(())
}

fn until_ready(
    child: &mut ProviderChild, profile: &Profile, until: Instant, stop: &AtomicBool,
) -> Result<(Value, BufReader<std::process::ChildStdout>), EnvironmentError> {
    let stdout = child.stdout().take().expect("piped bridge stdout");
    let max = limit(profile);
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut reader = BufReader::new(stdout);
        let mut bytes = Vec::new();
        let result = reader.by_ref().take(max).read_until(b'\n', &mut bytes).map(|_| (bytes, reader));
        let _ = send.send(result);
    });
    loop {
        check_pending(until, Some(stop))?;
        match receive.recv_timeout(OBSERVE_INTERVAL.min(until.saturating_duration_since(Instant::now()))) {
            Ok(received) => {
                let (bytes, reader) = received.map_err(|error| EnvironmentError::io("Read bridge readiness", error))?;
                return Ok((parse(profile, &bytes, "attach")?, reader));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(wire_error("Bridge closed before identifying readiness")),
        }
    }
}

fn guest_path(path: &str, guest: GuestKind) -> bool {
    if path.chars().any(char::is_control) {
        return false;
    }
    match guest {
        GuestKind::Linux => {
            path.starts_with('/') && !path.contains('\\') && !path.split('/').any(|part| matches!(part, "." | ".."))
        }
        GuestKind::Windows => {
            let bytes = path.as_bytes();
            bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\"
                && !path[3..].contains(['/', ':']) && !path[3..].split('\\').any(|part| matches!(part, "." | ".."))
        }
    }
}

impl Bridge {
    fn remember(&mut self, prepared: &PreparedLaunch, value: &Value) -> Result<(), EnvironmentError> {
        let proof: Proof = serde_json::from_value(value.clone()).map_err(|_| wire_error("Bridge did not return an ownership proof"))?;
        if proof.attempt_id != prepared.snapshot.id || proof.resource_id.is_empty() || proof.ownership_proof.is_empty() {
            return Err(wire_error("Bridge returned an invalid ownership proof"));
        }
        self.proof = Some(proof);
        let bytes = serde_json::to_vec(self.proof.as_ref().expect("Stored proof"))
            .map_err(|error| wire_error(error.to_string()))?;
        fs::write(prepared.snapshot.control.join("bridge-ownership.json"), bytes)
            .map_err(|error| EnvironmentError::io("Preserve bridge ownership", error))
    }

    fn inspect(&self, prepared: &PreparedLaunch, until: Instant) -> Result<Value, EnvironmentError> {
        let payload = self.proof.as_ref().map_or_else(|| json!({"attempt_id": prepared.snapshot.id}), proof_value);
        let reply = control(&prepared.profile, &prepared.snapshot.control, "inspect", payload, until, None)?;
        if reply["attempt_id"] != prepared.snapshot.id.as_str() {
            return Err(wire_error("Bridge inspection did not identify this attempt"));
        }
        if let Some(proof) = &self.proof {
            verify_resource(&reply, proof)?;
        }
        Ok(reply)
    }
}

impl Driver for Bridge {
    fn start(&mut self, prepared: &PreparedLaunch, until: Instant, stop: &AtomicBool) -> Result<Ready, EnvironmentError> {
        let profile = &prepared.profile;
        let snapshot = &prepared.snapshot;
        let request = &prepared.summary.request;
        let kind = match request.kind { LaunchKind::Run => "run", LaunchKind::Debug => "debug" };
        let mode = match request.target { Target::Program { .. } => "program", Target::BashScript { .. } => "bash_script" };
        check_pending(until, Some(stop))?;
        self.issued = true;
        let reply = control(profile, &snapshot.control, "prepare", json!({
            "attempt_id": snapshot.id, "isolation": "strict_offline", "kind": kind, "gui": request.gui,
            "target": {"mode": mode, "path": request.target.path()}, "cwd": request.cwd, "argv": request.args,
            "input_dir": snapshot.input, "output_dir": snapshot.output, "manifest": snapshot.files,
            "snapshot_digest": prepared.summary.snapshot_digest,
        }), until, Some(stop))?;
        if reply["ok"] == false {
            return Err(rejection(&reply));
        }
        self.remember(prepared, &reply)?;
        if reply["state"] != "prepared" {
            return Err(wire_error("Bridge did not reserve a new guest resource"));
        }
        let proof = self.proof.as_ref().expect("Prepared bridge proof");
        let mut attach = command(profile, &snapshot.control)?;
        attach.args(["--revers-environment-stdio", "attach"]).stdin(Stdio::piped());
        let mut child = spawn(attach, until, Some(stop))?;
        let mut stdin = child.stdin().take().expect("piped bridge stdin");
        let stderr = child.stderr().take().expect("piped bridge stderr");
        self.attached = Some(child);
        let request_bytes = encode(profile, "attach", proof_value(proof))?;
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(stdin.write_all(&request_bytes).map(|_| stdin));
        });
        let stdin = receive_io(&receive, until, Some(stop))?;
        let stdin = if request.kind == LaunchKind::Debug { Some(stdin) } else { drop(stdin); None };
        let (reply, stdout) = until_ready(self.attached.as_mut().expect("Attached bridge"), profile, until, stop)?;
        verify_resource(&reply, proof)?;
        if reply["ok"] == false {
            return Err(rejection(&reply));
        }
        if reply["state"] != "ready" || reply["kind"] != kind || reply["gui"].as_bool() != Some(request.gui) {
            return Err(wire_error("Bridge readiness did not match the requested mode"));
        }
        if let Some(stdin) = stdin {
            let guest = profile.summary().guest;
            let program = reply["program"].as_str().filter(|path| guest_path(path, guest))
                .ok_or_else(|| wire_error("Bridge returned an invalid guest program path"))?;
            let cwd = reply["cwd"].as_str().filter(|path| guest_path(path, guest))
                .ok_or_else(|| wire_error("Bridge returned an invalid guest working directory"))?;
            let mapping: HashMap<PathBuf, String> = serde_json::from_value(reply["paths"].clone())
                .map_err(|_| wire_error("Bridge returned an invalid staged source map"))?;
            if !mapping.values().all(|path| guest_path(path, guest)) {
                return Err(wire_error("Bridge returned an invalid guest source path"));
            }
            let launch = DapLaunch { program: program.to_owned(), cwd: cwd.to_owned(), args: request.args.clone() };
            let paths = DebugPaths::new(prepared, launch, mapping)?;
            let streams = DapStreams { stdin: Box::new(stdin), stdout: Box::new(stdout), stderr: Box::new(stderr) };
            Ok(Ready::Debug(DebugReady { streams, paths }))
        } else {
            let output = match reply["output_streams"].as_bool() {
                Some(true) => Some(RunStreams { stdout: Box::new(stdout), stderr: Box::new(stderr) }),
                Some(false) => None,
                None => return Err(wire_error("Bridge did not identify Run output availability")),
            };
            Ok(Ready::Run(RunReady { stdin: None, output }))
        }
    }

    fn exited(&mut self, prepared: &PreparedLaunch) -> Result<Option<Option<i32>>, EnvironmentError> {
        let child = self.attached.as_mut().expect("Attached bridge");
        if child.try_wait().map_err(|error| EnvironmentError::io("Observe external bridge", error))?.is_none() {
            return Ok(None);
        }
        let reply = self.inspect(prepared, deadline(prepared.profile.summary().policy.stop_timeout))?;
        if reply["ok"] == false || reply["state"] != "exited" {
            return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Bridge data pipe closed without a confirmed exit"));
        }
        Ok(Some(code(&reply)))
    }

    fn finish(&mut self, prepared: &PreparedLaunch, stop: bool, until: Instant) -> End {
        if !self.issued {
            return End::absent();
        }
        let result = (|| {
            let mut reply = self.inspect(prepared, until)?;
            if self.proof.is_none() && reply["ok"] == false && reply["code"] == "unknown_attempt" {
                return Ok(End::absent());
            }
            if reply["ok"] == false {
                return Err(rejection(&reply));
            }
            if self.proof.is_none() {
                self.remember(prepared, &reply)?;
            }
            let proof = self.proof.as_ref().expect("Owned bridge resource");
            verify_resource(&reply, proof)?;
            if stop && reply["state"] != "exited" {
                reply = control(&prepared.profile, &prepared.snapshot.control, "stop", proof_value(proof), until, None)?;
                verify_resource(&reply, proof)?;
            }
            while reply["ok"] == true && reply["state"] == "stopping" {
                check_pending(until, None)?;
                std::thread::sleep(OBSERVE_INTERVAL.min(until.saturating_duration_since(Instant::now())));
                reply = self.inspect(prepared, until)?;
            }
            if reply["ok"] == false || reply["state"] != "exited" {
                return Err(EnvironmentError::new(ErrorKind::OwnershipUnconfirmed, "Bridge did not confirm the resource stopped"));
            }
            let cleanup = match reply["cleanup"]["state"].as_str() {
                Some("confirmed") => Cleanup::Confirmed,
                Some("failed") => Cleanup::Failed(wire_error("Bridge confirmed exit but could not clean up")),
                _ => Cleanup::Unconfirmed,
            };
            Ok(End { exit_code: code(&reply), cleanup, had_resource: true, error: None })
        })();
        discard_client(&mut self.attached);
        result.unwrap_or_else(End::unknown)
    }
}

fn code(reply: &Value) -> Option<i32> {
    reply["exit_code"].as_i64().and_then(|value| i32::try_from(value).ok())
}
