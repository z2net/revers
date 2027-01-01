use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use serde_json::{Value, json};

use super::*;
use crate::{DapStreams, DebugReady, SessionControl, Writer};

const ADAPTER: &str = r"C:\Program Files\LLVM\bin\lldb-dap.exe";
const LIBLLDB: &str = r"C:\Program Files\LLVM\bin\liblldb.dll";
const TARGET: &str = "revers-windows-pse-debug.exe";
const SYMBOLS: &str = "revers-windows-pse-debug.pdb";
const SOURCE: &str = "windows_pse_debug.rs";
const BREAKPOINT: u32 = 2;
const MAX_DAP_FRAME_BYTES: usize = 16 * 1024 * 1024;
const CONTENT_LENGTH: &[u8] = b"Content-Length: ";

#[test]
#[ignore = "opt-in Windows PSE LLDB-DAP compatibility with the locally compiled fixture"]
fn dap_v6() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = crate_dir.parent().and_then(Path::parent).expect("Revers workspace root").join("target");
    let python = target.join("revers-debug-runtime/python311.dll");
    let runtime = FixtureRuntime::review(Path::new(ADAPTER), &[Path::new(LIBLLDB), &python])
        .expect("Review the selected LLVM adapter and the two approved runtime libraries");
    let project = tempfile::Builder::new().prefix("revers-pse-dap-").tempdir().unwrap();
    let source = crate_dir.join("tests/fixtures").join(SOURCE);
    for (input, name) in [(target.join(TARGET), TARGET), (target.join(SYMBOLS), SYMBOLS), (source.clone(), SOURCE)] {
        fs::copy(input, project.path().join(name)).expect("Stage the selected debug fixture inputs");
    }

    let (session, mut dap, thread) = break_at_fixture(project.path(), &source, runtime.clone());
    let resumed = dap.send("continue", json!({"threadId": thread}));
    dap.response(resumed);
    assert_eq!(dap.event("exited")["body"]["exitCode"], 37);
    let disconnected = dap.send("disconnect", json!({"terminateDebuggee": false}));
    dap.response(disconnected);
    drop(dap);
    let report = finished(&session, WINDOWS_PSE_POLICY.stop_timeout);
    assert!(matches!(report.cause, ExitCause::Exited), "{report:?}");
    fs::remove_dir(report.results_dir.unwrap()).unwrap();

    let (session, dap, _) = break_at_fixture(project.path(), &source, runtime);
    assert!(session.control.request_stop());
    let report = finished(&session, WINDOWS_PSE_POLICY.stop_timeout);
    assert!(matches!(report.cause, ExitCause::Stopped), "{report:?}");
    drop(dap);
    fs::remove_dir(report.results_dir.unwrap()).unwrap();
    println!("V6: LLDB-DAP initialized in PSE, reached the approved source line, and both disconnect and Stop completed");
}

fn break_at_fixture(
    project: &Path, original_source: &Path, runtime: FixtureRuntime,
) -> (Session, ProbeDap, i64) {
    let session = start_fixture(FixtureMode::Dap { runtime }, LaunchRequest {
        kind: LaunchKind::Debug,
        gui: false,
        root: project.to_owned(),
        files: vec![TARGET.into(), SYMBOLS.into(), SOURCE.into()],
        target: Target::Program { path: TARGET.into() },
        cwd: PathBuf::new(),
        args: Vec::new(),
    });
    let Ready::Debug(DebugReady { streams, paths }) = receive_ready(&session) else { panic!("Expected typed DAP readiness") };
    let source = paths.host_to_guest(&project.join(SOURCE)).expect("Approved staged source mapping");
    let DapStreams { stdin, stdout, stderr } = streams;
    let mut dap = ProbeDap::new(stdin, stdout, stderr, session.control.clone());
    let initialize = dap.send("initialize", json!({
        "adapterID": "lldb-dap", "clientID": "revers-pse-acceptance", "pathFormat": "path",
        "linesStartAt1": true, "columnsStartAt1": true, "supportsRunInTerminalRequest": false,
    }));
    let initialized = dap.response(initialize);
    let version = initialized["body"]["$__lldb_version"].as_str().expect("LLDB version in initialize response");
    println!("V6 adapter: {}", version.lines().next().unwrap_or(version));
    let staged = paths.launch();
    let original = original_source.to_str().expect("Representable fixture source path").replace('\\', "\\\\");
    let mapped_source = source.replace('\\', "\\\\");
    let launch = dap.send("launch", json!({
        "program": staged.program, "cwd": staged.cwd, "args": staged.args,
        "stopOnEntry": false, "console": "internalConsole", "shellExpandArguments": false, "disableASLR": false,
        "enableAutoVariableSummaries": false, "enableSyntheticChildDebugging": false,
        "sourceMap": [[original, mapped_source]],
    }));
    dap.event("initialized");
    let breaks = dap.send("setBreakpoints", json!({"source": {"path": source}, "breakpoints": [{"line": BREAKPOINT}]}));
    assert_eq!(dap.response(breaks)["body"]["breakpoints"][0]["verified"], true);
    let configured = dap.send("configurationDone", json!({}));
    dap.response(configured);
    dap.response(launch);
    let stopped = dap.event("stopped");
    assert_eq!(stopped["body"]["reason"], "breakpoint");
    let thread = stopped["body"]["threadId"].as_i64().expect("Stopped fixture thread");
    let stack = dap.send("stackTrace", json!({"threadId": thread, "startFrame": 0, "levels": 1}));
    let frames = dap.response(stack);
    let frame = &frames["body"]["stackFrames"][0];
    assert_eq!(frame["line"], BREAKPOINT);
    let reported_source = frame["source"]["path"].as_str().expect("Stopped frame source");
    let approved = paths.guest_to_host(reported_source).expect("Stack source is an approved staged input");
    assert_eq!(approved.original, fs::canonicalize(project.join(SOURCE)).unwrap());
    (session, dap, thread)
}

struct ProbeDap {
    stdin: Writer,
    incoming: Receiver<io::Result<Value>>,
    stderr: Receiver<io::Result<Vec<u8>>>,
    control: SessionControl,
    pending: VecDeque<Value>,
    seq: u32,
}

impl ProbeDap {
    fn new(stdin: Writer, stdout: Reader, stderr: Reader, control: SessionControl) -> Self {
        let (send, incoming) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(message)) => {
                        if send.send(Ok(message)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        let _ = send.send(Err(error));
                        break;
                    }
                }
            }
        });
        Self { stdin, incoming, stderr: read_pipe(stderr), control, pending: VecDeque::new(), seq: 0 }
    }

    fn send(&mut self, command: &str, arguments: Value) -> u32 {
        self.seq += 1;
        let message = json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments});
        let body = serde_json::to_vec(&message).unwrap();
        write!(&mut self.stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        self.stdin.write_all(&body).unwrap();
        self.stdin.flush().unwrap();
        self.seq
    }

    fn response(&mut self, seq: u32) -> Value {
        let response = self.receive(|message| message["type"] == "response" && message["request_seq"] == seq);
        assert_eq!(response["success"], true, "{response}");
        response
    }

    fn event(&mut self, event: &str) -> Value {
        self.receive(|message| message["type"] == "event" && message["event"] == event)
    }

    fn receive(&mut self, matches: impl Fn(&Value) -> bool) -> Value {
        if let Some(index) = self.pending.iter().position(&matches) {
            return self.pending.remove(index).unwrap();
        }
        let deadline = Instant::now() + WINDOWS_PSE_POLICY.startup_timeout;
        loop {
            let message = match self.incoming.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Ok(message)) => message,
                Ok(Err(error)) => panic!("Read the owned DAP response: {error}"),
                Err(error) => {
                    let stderr = self.stderr.try_recv().ok().and_then(Result::ok).unwrap_or_default();
                    let status = terminal_status(&self.control);
                    panic!("Wait for the owned DAP response: {error}\nOwned adapter state: {status:?}\nAdapter stderr: {}",
                        String::from_utf8_lossy(&stderr));
                }
            };
            assert_ne!(message["type"], "request", "A reverse DAP request must never invoke host work");
            if matches(&message) {
                return message;
            }
            self.pending.push_back(message);
        }
    }
}

fn terminal_status(control: &SessionControl) -> SessionStatus {
    let deadline = Instant::now() + WINDOWS_PSE_POLICY.stop_timeout;
    loop {
        let status = control.status();
        if matches!(status, SessionStatus::Finished(_) | SessionStatus::Unconfirmed(_)) || Instant::now() >= deadline {
            return status;
        }
        thread::sleep(OBSERVE_INTERVAL);
    }
}

fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut header = Vec::new();
    let header_limit = CONTENT_LENGTH.len() + usize::MAX.ilog10() as usize + 3;
    if reader.take(header_limit as u64).read_until(b'\n', &mut header)? == 0 {
        return Ok(None);
    }
    let length = header.strip_prefix(CONTENT_LENGTH).and_then(|line| line.strip_suffix(b"\r\n"))
        .and_then(|length| std::str::from_utf8(length).ok()).and_then(|length| length.parse::<usize>().ok())
        .filter(|length| *length <= MAX_DAP_FRAME_BYTES).ok_or_else(|| io::Error::other("Invalid DAP Content-Length"))?;
    let mut blank = [0; 2];
    reader.read_exact(&mut blank)?;
    if blank != *b"\r\n" {
        return Err(io::Error::other("Missing DAP header terminator"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(io::Error::other)
}
