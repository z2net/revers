use std::fs::{self, File};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;
use std::{env, thread};

use revers_environments::{
    Cleanup, ErrorKind, ExitCause, LaunchKind, LaunchRequest, Profile, ProfileConfig, ProfileReview, Ready, Session, Target,
    prepare, probe,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{OBSERVE, STARTUP, STOP, ready, read_pipe, terminal};

const MARKER: &[u8] = b"revers-bridge-acceptance-fixture";
const INPUT_BODY: &[u8] = br#"{"seq":1,"type":"request","command":"initialize"}"#;
const OUTPUT_BODY: &[u8] = br#"{"type":"event","event":"fixture"}"#;

pub(super) struct BridgeFixture {
    storage: tempfile::TempDir,
    executable: PathBuf,
    scenario: &'static str,
}

impl BridgeFixture {
    pub(super) fn new(scenario: &'static str) -> Self {
        let storage = tempfile::Builder::new().prefix("revers-bridge-stub-").tempdir().unwrap();
        let executable = storage.path().join("fixture-bridge.exe");
        fs::copy(env::current_exe().unwrap(), &executable).expect("Copy only the current test harness as a trusted stub");
        fs::write(storage.path().join("fixture.marker"), MARKER).unwrap();
        Self { storage, executable, scenario }
    }

    pub(super) fn declaration(&self) -> Value {
        json!({
            "schema": 1, "name": "Bridge acceptance fixture", "isolation": "strict_offline",
            "policy": {
                "startup_timeout_ms": STARTUP.as_millis() as u64,
                "stop_timeout_ms": STOP.as_millis() as u64,
                "bridge_max_frame_bytes": 1024 * 1024,
            },
            "backend": {"kind": "bridge", "executable": self.executable, "protocol": 1,
                "target_id": self.scenario, "guest": "windows"},
        })
    }

    fn profile(&self) -> Profile {
        let config = ProfileConfig::from_json(&self.declaration().to_string()).unwrap();
        ProfileReview::new(config).unwrap().trust().unwrap()
    }

    pub(super) fn executable(&self) -> &Path {
        &self.executable
    }

    pub(super) fn hello_marker(&self) -> PathBuf {
        self.storage.path().join("hello")
    }

    pub(super) fn prepare_marker(&self) -> PathBuf {
        self.storage.path().join("prepared")
    }

    fn attempt(&self, session: &Session) -> PathBuf {
        self.storage.path().join(Uuid::parse_str(session.control.id()).unwrap().to_string())
    }
}

pub(super) fn verify() {
    let duplicate = BridgeFixture::new("duplicate");
    assert_eq!(probe(&duplicate.profile()).unwrap_err().kind, ErrorKind::Protocol);
    let version = BridgeFixture::new("version");
    assert_eq!(probe(&version.profile()).unwrap_err().kind, ErrorKind::Protocol);

    let input = tempfile::Builder::new().prefix("revers-bridge-input-").tempdir().unwrap();
    fs::write(input.path().join("own.exe"), b"staged synthetic data, never executed").unwrap();
    let good = BridgeFixture::new("normal");
    let session = start_bridge(&good, input.path());
    let Ready::Debug(debug) = ready(&session) else { panic!("Expected typed Bridge Debug streams") };
    assert_eq!(debug.paths.launch().program, r"C:\fixture\own.exe");
    let mut stdin = debug.streams.stdin;
    stdin.write_all(&dap_frame(INPUT_BODY)).unwrap();
    stdin.flush().unwrap();
    let expected_frame = dap_frame(OUTPUT_BODY);
    let mut stdout = debug.streams.stdout;
    let first_len = expected_frame.len();
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = vec![0; first_len];
        let result = stdout.read_exact(&mut bytes).map(|_| (bytes, stdout));
        let _ = send.send(result);
    });
    let (first, _stdout) = receive.recv_timeout(STARTUP).expect("Wait for the first raw fixture DAP frame").unwrap();
    assert_eq!(first, expected_frame);
    let stderr = read_pipe(debug.streams.stderr);
    wait_marker(&good.attempt(&session).join("input-received"));
    assert!(session.control.request_stop());
    let (finished, report) = terminal(&session.control, STOP);
    assert!(finished && matches!(report.cause, ExitCause::Stopped) && matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
    assert!(!session.control.request_stop(), "Confirmed Stop must not send another stop request");
    assert_eq!(stderr.recv_timeout(STOP).unwrap().unwrap(), b"stub stderr\x00");
    assert!(good.attempt(&session).join("stopped").is_file());

    let cancelled = BridgeFixture::new("pause-before-ready");
    let session = start_bridge(&cancelled, input.path());
    wait_marker(&cancelled.attempt(&session).join("attaching"));
    assert!(session.control.request_stop());
    assert_eq!(session.ready.recv_timeout(STOP).unwrap().unwrap_err().kind, ErrorKind::Cancelled);
    let (finished, report) = terminal(&session.control, STOP);
    assert!(finished && matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");

    let lost = BridgeFixture::new("lost-prepare");
    let session = start_bridge(&lost, input.path());
    assert_eq!(session.ready.recv_timeout(STARTUP).unwrap().unwrap_err().kind, ErrorKind::Protocol);
    let (finished, report) = terminal(&session.control, STOP);
    assert!(finished && matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
    assert!(lost.attempt(&session).join("stopped").is_file());

    let wrong = BridgeFixture::new("foreign-inspect");
    let session = start_bridge(&wrong, input.path());
    let _ready = ready(&session);
    assert!(session.control.request_stop());
    let (finished, report) = terminal(&session.control, STOP);
    assert!(!finished && matches!(report.cleanup, Cleanup::Unconfirmed), "{report:?}");
    assert!(!wrong.attempt(&session).join("stopped").exists(), "A foreign resource must never receive Stop");
    println!("A3/A8 simulated: Bridge v1 readiness and raw streams, early cancellation, lost proof and scoped Stop");
}

fn start_bridge(fixture: &BridgeFixture, input: &Path) -> Session {
    prepare(&fixture.profile(), LaunchRequest {
        kind: LaunchKind::Debug, gui: false, root: input.to_owned(), files: vec!["own.exe".into()],
        target: Target::Program { path: "own.exe".into() }, cwd: PathBuf::new(), args: Vec::new(),
    }).unwrap().approve().start().unwrap()
}

fn wait_marker(marker: &Path) {
    let deadline = Instant::now() + STARTUP;
    while !marker.is_file() {
        assert!(Instant::now() < deadline, "Expected the owned fixture marker {}", marker.display());
        thread::sleep(OBSERVE);
    }
}

pub(super) fn serve(operation: &str) {
    assert!(matches!(operation, "control" | "attach"));
    let executable = env::current_exe().unwrap();
    let storage = executable.parent().unwrap();
    assert_eq!(executable.file_name().unwrap(), "fixture-bridge.exe");
    assert_eq!(fs::read(storage.join("fixture.marker")).unwrap(), MARKER);
    assert!(env::var_os("REVERS_PROVIDER_TEST_HOST_SENTINEL").is_none());
    let mut stdin = io::stdin().lock();
    let mut line = String::new();
    stdin.read_line(&mut line).unwrap();
    let request: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(request["protocol"], 1);
    let name = request["operation"].as_str().unwrap();
    let scenario = request["target_id"].as_str().unwrap();
    let mut reply = json!({"protocol": 1, "operation": name, "target_id": scenario, "ok": true});
    if name == "hello" {
        assert_eq!(operation, "control");
        File::create(storage.join("hello")).unwrap();
        match scenario {
            "duplicate" => { println!("{{\"protocol\":1,\"protocol\":1,\"operation\":\"hello\",\"target_id\":\"duplicate\",\"ok\":true}}"); return; }
            "version" => reply["protocol"] = json!(2),
            _ => {}
        }
        reply["guest"] = json!("windows");
        reply["isolation"] = json!("strict_offline");
        reply["capabilities"] = json!({"run": true, "run_gui": false, "dap_stdio": true, "dap_gui": false});
        println!("{reply}");
        return;
    }
    let attempt = Uuid::parse_str(request["attempt_id"].as_str().unwrap()).unwrap().to_string();
    let resource = format!("fixture-{attempt}");
    let proof = format!("fixture-owner-{attempt}");
    let folder = storage.join(&attempt);
    if name == "prepare" {
        fs::create_dir(&folder).unwrap();
        File::create(storage.join("prepared")).unwrap();
        assert_eq!(request["isolation"], "strict_offline");
        assert_eq!(request["target"]["mode"], "program");
        if scenario == "lost-prepare" {
            return;
        }
    } else {
        assert!(folder.is_dir(), "Fixture operations are limited to its prepared attempt");
        if name != "inspect" || request.get("ownership_proof").is_some() {
            assert_eq!(request["resource_id"], resource);
            assert_eq!(request["ownership_proof"], proof);
        }
    }
    reply["attempt_id"] = json!(attempt);
    reply["resource_id"] = json!(resource);
    reply["ownership_proof"] = json!(proof);
    match name {
        "prepare" => reply["state"] = json!("prepared"),
        "attach" => {
            assert_eq!(operation, "attach");
            File::create(folder.join("attaching")).unwrap();
            if scenario == "pause-before-ready" {
                stdin.read_to_end(&mut Vec::new()).unwrap();
                return;
            }
            reply["state"] = json!("ready");
            reply["kind"] = json!("debug");
            reply["gui"] = json!(false);
            reply["program"] = json!(r"C:\fixture\own.exe");
            reply["cwd"] = json!(r"C:\fixture");
            reply["paths"] = json!({"own.exe": r"C:\fixture\own.exe"});
            let mut stdout = io::stdout().lock();
            let mut frame = format!("{reply}\n").into_bytes();
            frame.extend_from_slice(&dap_frame(OUTPUT_BODY));
            stdout.write_all(&frame).unwrap();
            stdout.flush().unwrap();
            io::stderr().write_all(b"stub stderr\x00").unwrap();
            let expected = dap_frame(INPUT_BODY);
            let mut raw = vec![0; expected.len()];
            if stdin.read_exact(&mut raw).is_ok() {
                assert_eq!(raw, expected);
                File::create(folder.join("input-received")).unwrap();
                stdin.read_to_end(&mut Vec::new()).unwrap();
            }
            return;
        }
        "inspect" if folder.join("stopped").exists() => terminal_reply(&mut reply),
        "inspect" => {
            if scenario == "foreign-inspect" {
                reply["resource_id"] = json!("separate-synthetic-resource");
            }
            reply["state"] = if folder.join("attaching").exists() { json!("running") } else { json!("prepared") };
        }
        "stop" => {
            File::create(folder.join("stopped")).unwrap();
            terminal_reply(&mut reply);
        }
        _ => panic!("Unexpected fixture Bridge operation"),
    }
    println!("{reply}");
}

fn dap_frame(body: &[u8]) -> Vec<u8> {
    let mut frame = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    frame.extend_from_slice(body);
    frame
}

fn terminal_reply(reply: &mut Value) {
    reply["state"] = json!("exited");
    reply["cause"] = json!("stopped");
    reply["exit_code"] = json!(null);
    reply["cleanup"] = json!({"state": "confirmed"});
}
