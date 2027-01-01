use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use revers_environments::{DapStreams, DebugReady, Reader, Writer};
use serde_json::{Value, json};

use super::{STARTUP, read_pipe};

const HEADER: &[u8] = b"Content-Length: ";
const MAX_FRAME: usize = 16 * 1024 * 1024;
const LINE: u32 = 2;

pub(super) fn verify(debug: DebugReady, source: &Path) -> io::Result<()> {
    let DebugReady { streams, paths } = debug;
    let DapStreams { stdin, stdout, stderr } = streams;
    let mut client = Client::new(stdin, stdout, stderr);
    let initialize = client.send("initialize", json!({
        "adapterID": "lldb-dap", "clientID": "revers-provider-acceptance", "pathFormat": "path",
        "linesStartAt1": true, "columnsStartAt1": true, "supportsRunInTerminalRequest": false,
    }))?;
    let initialized = client.response(initialize)?;
    let launch = paths.launch();
    let source = paths.host_to_guest(source).ok_or_else(|| io::Error::other("No exact approved staged source path"))?;
    let sequence = client.send("launch", json!({
        "program": launch.program, "cwd": launch.cwd, "args": launch.args, "console": "internalConsole",
        "stopOnEntry": false, "disableASLR": false, "shellExpandArguments": false,
    }))?;
    client.event("initialized")?;
    let request = client.send("setBreakpoints", json!({"source": {"path": source}, "breakpoints": [{"line": LINE}]}))?;
    let points = client.response(request)?;
    if points["body"]["breakpoints"][0]["verified"] != true {
        return Err(io::Error::other(format!("Guest DAP refused the owned breakpoint: {points}")));
    }
    if initialized["body"]["supportsConfigurationDoneRequest"] == true {
        let request = client.send("configurationDone", json!({}))?;
        client.response(request)?;
    }
    client.response(sequence)?;
    let stopped = client.event("stopped")?;
    if stopped["body"]["reason"] != "breakpoint" {
        return Err(io::Error::other(format!("Unexpected guest stop reason: {stopped}")));
    }
    let thread = stopped["body"]["threadId"].as_i64().ok_or_else(|| io::Error::other("Missing owned stopped thread"))?;
    let request = client.send("stackTrace", json!({"threadId": thread, "startFrame": 0, "levels": 1}))?;
    let frames = client.response(request)?;
    let frame = &frames["body"]["stackFrames"][0];
    if frame["line"] != LINE || frame["source"]["path"].as_str().and_then(|path| paths.guest_to_host(path)).is_none() {
        return Err(io::Error::other(format!("Guest top frame lacks the approved staged source: {frame}")));
    }
    let request = client.send("continue", json!({"threadId": thread}))?;
    client.response(request)?;
    let exited = client.event("exited")?;
    if exited["body"]["exitCode"] != 37 {
        return Err(io::Error::other(format!("Unexpected owned ELF exit status: {exited}")));
    }
    let disconnect = client.send("disconnect", json!({"terminateDebuggee": false}))?;
    client.response(disconnect)?;
    Ok(())
}

struct Client {
    stdin: Writer,
    frames: Receiver<io::Result<Value>>,
    stderr: Receiver<io::Result<Vec<u8>>>,
    buffered: VecDeque<Value>,
    sequence: u32,
}

impl Client {
    fn new(stdin: Writer, stdout: Reader, stderr: Reader) -> Self {
        let (send, frames) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match next_frame(&mut reader) {
                    Ok(Some(value)) => {
                        if send.send(Ok(value)).is_err() {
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
        Self { stdin, frames, stderr: read_pipe(stderr), buffered: VecDeque::new(), sequence: 0 }
    }

    fn send(&mut self, command: &str, arguments: Value) -> io::Result<u32> {
        self.sequence += 1;
        let value = json!({"seq": self.sequence, "type": "request", "command": command, "arguments": arguments});
        let body = serde_json::to_vec(&value)?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len())?;
        self.stdin.write_all(&body)?;
        self.stdin.flush()?;
        Ok(self.sequence)
    }

    fn response(&mut self, sequence: u32) -> io::Result<Value> {
        let reply = self.receive(|value| value["type"] == "response" && value["request_seq"] == sequence)?;
        if reply["success"] != true {
            return Err(io::Error::other(format!("Guest DAP rejected the request: {reply}")));
        }
        Ok(reply)
    }

    fn event(&mut self, name: &str) -> io::Result<Value> {
        self.receive(|value| value["type"] == "event" && value["event"] == name)
    }

    fn receive(&mut self, matches: impl Fn(&Value) -> bool) -> io::Result<Value> {
        if let Some(index) = self.buffered.iter().position(&matches) {
            return Ok(self.buffered.remove(index).unwrap());
        }
        let deadline = Instant::now() + STARTUP;
        loop {
            let value = self.frames.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|error| {
                let bytes = self.stderr.try_recv().ok().and_then(Result::ok).unwrap_or_default();
                io::Error::other(format!("Wait for guest DAP: {error}\nAdapter stderr: {}", String::from_utf8_lossy(&bytes)))
            })??;
            if value["type"] == "request" {
                return Err(io::Error::other("Unexpected reverse request. The fixture never launches anything on the host."));
            }
            if matches(&value) {
                return Ok(value);
            }
            self.buffered.push_back(value);
        }
    }
}

fn next_frame(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut header = Vec::new();
    let header_limit = HEADER.len() + usize::MAX.ilog10() as usize + 3;
    if reader.take(header_limit as u64).read_until(b'\n', &mut header)? == 0 {
        return Ok(None);
    }
    let length = header.strip_prefix(HEADER).and_then(|line| line.strip_suffix(b"\r\n"))
        .and_then(|length| std::str::from_utf8(length).ok()).and_then(|length| length.parse::<usize>().ok())
        .filter(|length| *length <= MAX_FRAME).ok_or_else(|| io::Error::other("Invalid guest DAP Content-Length"))?;
    let mut blank = [0; 2];
    reader.read_exact(&mut blank)?;
    if blank != *b"\r\n" {
        return Err(io::Error::other("Missing guest DAP header terminator"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(io::Error::other)
}
