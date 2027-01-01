use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use revers_api::{Address, Change, Document, Source};
use serde_json::{Value, json};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);

struct Client {
    process: Child,
    input: Option<ChildStdin>,
    output: Receiver<Result<Value>>,
}

impl Client {
    fn new(path: &Path) -> Result<Self> {
        let mut process = Command::new(env!("CARGO_BIN_EXE_revers")).arg("--mcp").arg(path)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let input = process.stdin.take();
        let stdout = BufReader::new(process.stdout.take().context("missing MCP stdout")?);
        let (sender, output) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines() {
                let result = line.map_err(anyhow::Error::from)
                    .and_then(|line| serde_json::from_str(&line).context("invalid MCP JSON on stdout"));
                if sender.send(result).is_err() { break; }
            }
        });
        Ok(Self { process, input, output })
    }

    fn send(&mut self, message: Value) -> Result<()> {
        writeln!(self.input.as_mut().context("MCP stdin is closed")?, "{message}")?;
        Ok(())
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let response = self.output.recv_timeout(WAIT).context("waiting for MCP response")??;
        assert_eq!(response["id"], id, "{response}");
        Ok(response)
    }

    fn bytes(&mut self, id: u64, modern: bool, source: &str) -> Result<Value> {
        let mut params = json!({
            "name":"analysis_bytes","arguments":{"address":{"space":"file","offset":"0x0"},"byteCount":2,"source":source}
        });
        if modern {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion":"2026-07-28",
                "io.modelcontextprotocol/clientInfo":{"name":"fixture","version":"1"},
                "io.modelcontextprotocol/clientCapabilities":{}
            });
        }
        let reply = self.request(id, "tools/call", params)?;
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        if modern {
            assert_eq!(reply["result"]["resultType"], "complete", "{reply}");
        }
        Ok(reply["result"]["structuredContent"].clone())
    }

    fn finish(mut self) -> Result<()> {
        self.input.take();
        let deadline = Instant::now() + WAIT;
        while self.process.try_wait()?.is_none() {
            ensure!(Instant::now() < deadline, "MCP did not stop after EOF");
            std::thread::sleep(Duration::from_millis(10));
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

#[test]
fn mcp_cli_serves_saved_snapshots_through_its_worker_in_both_protocols() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("образ с пробелами.bin");
    std::fs::write(&path, [0x90, 0xc3])?;
    let mut document = Document::open(&path, Some(Source::Raw {
        language: "x86:LE:64:default:gcc".into(), base: 0x1000,
    }))?;
    let apply = |document: &mut Document, change| document.apply(Uuid::new_v4(), document.version(), change);
    apply(&mut document, Change::Patch(Address::file(0), vec![0x41]))?;
    apply(&mut document, Change::Save)?;

    let mut legacy = Client::new(&path)?;
    let hello = legacy.request(1, "initialize", json!({
        "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}
    }))?;
    assert_eq!(hello["result"]["protocolVersion"], "2025-11-25");
    legacy.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    assert!(legacy.request(2, "ping", json!({}))?.get("result").is_some());
    let saved = legacy.bytes(3, false, "working")?;
    assert_eq!(saved["rows"][0]["label"], "41 C3");

    let mut modern = Client::new(&path)?;
    let direct = modern.bytes(1, true, "working")?;
    assert_eq!(direct["rows"], saved["rows"]);
    assert_eq!(direct["snapshot"]["fingerprint"], saved["snapshot"]["fingerprint"]);
    assert_eq!(modern.bytes(2, true, "original")?["rows"][0]["label"], "90 C3");

    apply(&mut document, Change::Patch(Address::file(0), vec![0x42]))?;
    let mut while_dirty = Client::new(&path)?;
    assert_eq!(while_dirty.bytes(1, true, "working")?["rows"], saved["rows"]);
    while_dirty.finish()?;

    apply(&mut document, Change::Save)?;
    assert_eq!(legacy.bytes(4, false, "working")?["rows"], saved["rows"]);
    assert_eq!(modern.bytes(3, true, "working")?["rows"], saved["rows"]);
    let mut reopened = Client::new(&path)?;
    let current = reopened.bytes(1, true, "working")?;
    assert_eq!(current["rows"][0]["label"], "42 C3");
    assert_ne!(current["snapshot"]["fingerprint"], saved["snapshot"]["fingerprint"]);
    assert_eq!(current["snapshot"]["originalDigest"], saved["snapshot"]["originalDigest"]);
    let denied = legacy.request(5, "tools/call", json!({
        "name":"analysis_patch","arguments":{"address":{"space":"file","offset":"0x0"},"bytes":"CC"}
    }))?;
    assert_eq!(denied["error"]["code"], -32601, "{denied}");
    assert_eq!(legacy.bytes(6, false, "working")?["rows"], saved["rows"]);
    let other_path = dir.path().join("другой образ.bin");
    std::fs::write(&other_path, [0x31, 0xc0])?;
    let mut other_document = Document::open(&other_path, Some(Source::Raw {
        language: "x86:LE:64:default:gcc".into(), base: 0x1000,
    }))?;
    apply(&mut other_document, Change::Save)?;
    let mut other = Client::new(&other_path)?;
    let changed_path = other.bytes(1, true, "original")?;
    assert_eq!(changed_path["rows"][0]["label"], "31 C0");
    assert_ne!(changed_path["snapshot"]["originalDigest"], current["snapshot"]["originalDigest"]);
    other.finish()?;
    assert_eq!(std::fs::read(path)?, [0x90, 0xc3]);
    legacy.finish()?;
    modern.finish()?;
    reopened.finish()?;
    Ok(())
}
