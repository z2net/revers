use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use revers_api::{Answer, Change, Document, Job, Note, Registry, Row, Source};
use serde_json::{Value, json};
use uuid::Uuid;

const LEGACY: &str = "2025-11-25";
const MODERN: &str = "2026-07-28";
const WAIT: Duration = Duration::from_secs(10);

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref() {
        Some(arg) if arg == OsStr::new("--mcp") => revers_mcp::serve(Path::new(&args.next().context("missing path")?)),
        Some(arg) if arg == OsStr::new("--worker") => worker(),
        _ => run_clients(),
    }
}

fn worker() -> Result<()> {
    let request: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let filter = request["query"]["filter"].as_str().unwrap_or_default();
    if matches!(filter, "fixture-cancel" | "fixture-eof") {
        let path: PathBuf = serde_json::from_value(request["path"].clone())?;
        fs::write(path.with_extension(filter), b"")?;
        loop {
            thread::park();
        }
    }
    if filter == "fixture-oversized" {
        let mut output = std::io::stdout().lock();
        output.write_all(b"\"")?;
        let chunk = "é".repeat(8192);
        for _ in 0..1100 {
            output.write_all(chunk.as_bytes())?;
        }
        output.write_all(b"\"")?;
        return Ok(());
    }
    let escaped = filter == "fixture-escaped";
    let job: Job = serde_json::from_value(request)?;
    let result: Result<Answer, String> = job.run(&Registry::standard()).map(|mut answer| {
        if escaped {
            answer.report.rows.push(Row::new(None, "Escaped fixture", "\\".repeat(4 * 1024 * 1024)));
        }
        answer
    }).map_err(|error| format!("{error:#}"));
    serde_json::to_writer(std::io::stdout().lock(), &result)?;
    Ok(())
}

struct Client {
    process: Child,
    writer: Option<ChildStdin>,
    output: Receiver<Result<Value>>,
}

impl Client {
    fn new(path: &Path) -> Result<Self> {
        let mut process = Command::new(std::env::current_exe()?).arg("--mcp").arg(path)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
        let writer = process.stdin.take();
        let stdout = process.stdout.take().context("missing stdout pipe")?;
        let (sender, output) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let parsed = line.map_err(anyhow::Error::from)
                    .and_then(|line| serde_json::from_str(&line).context("invalid MCP JSON on stdout"));
                if sender.send(parsed).is_err() { break; }
            }
        });
        Ok(Self { process, writer, output })
    }

    fn send(&mut self, message: Value) -> Result<()> {
        let writer = self.writer.as_mut().context("MCP input is closed")?;
        serde_json::to_writer(&mut *writer, &message)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        Ok(())
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))?;
        let response = self.output.recv_timeout(WAIT).context("waiting for MCP response")??;
        assert_eq!(response["id"], id, "{response}");
        Ok(response)
    }

    fn finish(mut self) -> Result<()> {
        self.writer.take();
        let deadline = Instant::now() + WAIT;
        while let None = self.process.try_wait()? {
            ensure!(Instant::now() < deadline, "MCP did not stop after EOF");
            thread::sleep(Duration::from_millis(10));
        }
        ensure!(self.process.wait()?.success(), "MCP exited with an error after EOF");
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn modern(mut params: Value, version: &str) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion":version,
        "io.modelcontextprotocol/clientInfo":{"name":"fixture","version":"1"},
        "io.modelcontextprotocol/clientCapabilities":{}
    });
    params
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"name":name, "arguments":arguments})
}

fn report(kind: &str, rows: usize, filter: &str) -> Value {
    call("analysis_report", json!({"kind":kind, "rows":rows, "filter":filter}))
}

fn content(response: &Value) -> &Value {
    assert_eq!(response["result"]["isError"], false, "{response}");
    &response["result"]["structuredContent"]
}

fn error(response: &Value, message: &str) {
    assert_eq!(response["result"]["isError"], true, "{response}");
    assert!(response["result"]["content"][0]["text"].as_str().unwrap().contains(message), "{response}");
}

fn wait_for_file(path: &Path) -> Result<()> {
    let deadline = Instant::now() + WAIT;
    while !path.is_file() {
        ensure!(Instant::now() < deadline, "worker did not begin its fixture");
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn save_note(document: &mut Document, address: u64, name: &str) -> Result<()> {
    let note = Note { name: name.into(), ..Note::default() };
    document.apply(Uuid::new_v4(), document.version(), Change::Annotate(address, note))?;
    document.apply(Uuid::new_v4(), document.version(), Change::Save)?;
    Ok(())
}

fn run_clients() -> Result<()> {
    let root = tempfile::tempdir()?;
    let missing = Command::new(std::env::current_exe()?).arg("--mcp").arg(root.path().join("missing"))
        .stdin(Stdio::null()).output()?;
    assert!(!missing.status.success() && missing.stdout.is_empty());
    let path = root.path().join("input with spaces.bin");
    fs::write(&path, [0x90, 0xc3, 0xcc, 0x41])?;
    let base = 0x20000000000001;
    let mut document = Document::open(&path, Some(Source::Raw { language: "x86:LE:64:default".into(), base }))?;
    save_note(&mut document, base, "Prior annotation")?;

    let mut legacy = Client::new(&path)?;
    let hello = legacy.request(1, "initialize", json!({
        "protocolVersion":LEGACY,"capabilities":{},"clientInfo":{"name":"legacy fixture","version":"1"}
    }))?;
    assert_eq!(hello["result"]["protocolVersion"], LEGACY);
    legacy.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    assert!(legacy.request(10, "ping", json!({}))?.get("result").is_some());
    let tools = legacy.request(2, "tools/list", json!({}))?;
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 3);
    assert!(tools["result"].get("resultType").is_none());
    let prior = legacy.request(3, "tools/call", report("notes", 8, ""))?;
    assert_eq!(content(&prior)["rows"][0]["at"]["offset"], format!("{base:#x}"));
    assert!(content(&prior)["rows"][0]["label"].as_str().unwrap().contains("Prior annotation"));

    let mut client = Client::new(&path)?;
    let direct = client.request(1, "tools/call", modern(report("notes", 8, ""), MODERN))?;
    assert_eq!(direct["result"]["resultType"], "complete");
    assert_eq!(direct["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "revers");
    assert_eq!(content(&direct)["rows"], content(&prior)["rows"]);
    assert_eq!(content(&direct)["snapshot"]["originalDigest"], content(&prior)["snapshot"]["originalDigest"]);
    assert_eq!(content(&direct)["snapshot"]["fingerprint"], content(&prior)["snapshot"]["fingerprint"]);
    let discovery = client.request(2, "server/discover", modern(json!({}), MODERN))?;
    let supported = discovery["result"]["supportedVersions"].as_array().context(discovery.to_string())?;
    assert_eq!(supported, &[json!(MODERN), json!(LEGACY)]);
    let unknown = client.request(3, "tools/list", modern(json!({}), "2099-01-01"))?;
    assert_eq!(unknown["error"]["code"], -32022, "{unknown}");
    let absent = client.request(4, "tools/list", json!({}))?;
    assert_eq!(absent["error"]["code"], -32602, "{absent}");
    let deprecated = client.request(30, "ping", modern(json!({}), MODERN))?;
    assert_eq!(deprecated["error"]["code"], -32601);
    let mut anonymous = modern(json!({}), MODERN);
    anonymous["_meta"].as_object_mut().unwrap().remove("io.modelcontextprotocol/clientInfo");
    assert!(client.request(31, "tools/list", anonymous)?.get("result").is_some());
    let regions = client.request(35, "tools/call", modern(report("regions", 8, ""), MODERN))?;
    assert!(!content(&regions).to_string().contains("input with spaces.bin"));
    {
        let writer = client.writer.as_mut().unwrap();
        writer.write_all(br#"{"jsonrpc":"2.0","id":36,"method":"tools/list","params":{"oversized":""#)?;
        let chunk = [b'x'; 8192];
        for _ in 0..=rmcp::transport::async_rw::DEFAULT_MAX_LINE_LENGTH / chunk.len() {
            writer.write_all(&chunk)?;
        }
        writer.write_all(b"\"}}\n")?;
    }
    let too_large = client.output.recv_timeout(WAIT)??;
    assert_eq!(too_large["id"], 36);
    assert_eq!(too_large["error"]["code"], -32600, "{too_large}");
    for (id, offset) in [(32, " +2"), (33, "0x00000000000000001"), (34, "+2")] {
        let args = call("analysis_bytes",
            json!({"address":{"space":"file","offset":offset},"byteCount":1,"source":"original"}));
        error(&client.request(id, "tools/call", modern(args, MODERN))?, "hexadecimal address");
    }
    let bytes = |count| call("analysis_bytes",
        json!({"address":{"space":"virtual","offset":format!("{base:#x}")},"byteCount":count,"source":"working"}));
    let three = client.request(5, "tools/call", modern(bytes(3), MODERN))?;
    assert_eq!(content(&three)["rows"][0]["label"], "90 C3 CC");
    error(&client.request(6, "tools/call", modern(bytes(5), MODERN))?, "entire byte range");
    let arbitrary = call("analysis_snapshot", json!({"path":"some other path"}));
    error(&client.request(7, "tools/call", modern(arbitrary, MODERN))?, "takes no arguments");
    let write = client.request(8, "tools/call", modern(call("analysis_write", json!({})), MODERN))?;
    assert_eq!(write["error"]["code"], -32601);
    let page = client.request(9, "tools/call", modern(report("overview", 1, ""), MODERN))?;
    let cursor = content(&page)["nextCursor"].clone();
    let following = call("analysis_report", json!({"cursor":cursor}));
    let next = client.request(10, "tools/call", modern(following.clone(), MODERN))?;
    assert_ne!(content(&page)["rows"][0]["label"], content(&next)["rows"][0]["label"]);
    let none = client.request(11, "tools/call", modern(report("notes", 8, "does not exist"), MODERN))?;
    assert_eq!(content(&none)["rows"], json!([]));

    save_note(&mut document, base, "New annotation")?;
    let pinned = client.request(12, "tools/call", modern(report("notes", 8, ""), MODERN))?;
    assert_eq!(content(&pinned)["rows"], content(&direct)["rows"]);
    let mut reopened = Client::new(&path)?;
    assert!(reopened.request(50, "server/discover", modern(json!({}), MODERN))?.get("result").is_some());
    let fresh = reopened.request(1, "tools/call", modern(report("notes", 8, ""), MODERN))?;
    assert!(content(&fresh)["rows"][0]["label"].as_str().unwrap().contains("New annotation"));
    assert_eq!(content(&fresh)["snapshot"]["originalDigest"], content(&pinned)["snapshot"]["originalDigest"]);
    assert_ne!(content(&fresh)["snapshot"]["fingerprint"], content(&pinned)["snapshot"]["fingerprint"]);
    error(&reopened.request(2, "tools/call", modern(following, MODERN))?, "different snapshot");
    reopened.finish()?;

    error(&client.request(13, "tools/call", modern(report("notes", 8, "fixture-oversized"), MODERN))?, "size limit");
    error(&client.request(14, "tools/call", modern(report("notes", 8, "fixture-escaped"), MODERN))?, "frame budget");

    for (id, filter) in [(16, "fixture-cancel"), (19, "fixture-eof")] {
        client.send(json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":modern(report("notes", 8, filter), MODERN)}))?;
        wait_for_file(&path.with_extension(filter))?;
        if filter == "fixture-cancel" {
            let busy = client.request(17, "tools/call", modern(report("notes", 8, ""), MODERN))?;
            error(&busy, "already running");
            client.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}}))?;
            let list = client.request(18, "tools/list", modern(json!({}), MODERN))?;
            assert!(list.get("result").is_some(), "{list}");
            let deadline = Instant::now() + WAIT;
            for retry in 100.. {
                let result = client.request(retry, "tools/call", modern(report("notes", 8, ""), MODERN))?;
                if result["result"]["isError"] == false { break; }
                error(&result, "already running");
                ensure!(Instant::now() < deadline, "worker did not stop after cancellation");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    client.finish()?;
    fs::write(&path, [0x90, 0xc3, 0xcc, 0x42])?;
    let changed = legacy.request(4, "tools/call", call("analysis_snapshot", json!({})))?;
    error(&changed, "different binary content");
    assert!(!changed.to_string().contains("input with spaces.bin"));
    legacy.finish()?;
    Ok(())
}
