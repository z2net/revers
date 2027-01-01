use std::io::{self, Write};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(super) const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub(super) async fn receive(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Option<Value>> {
    let mut remaining = MAX_FRAME_BYTES;
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let count = reader.take(remaining as u64).read_until(b'\n', &mut line).await?;
        if count == 0 && remaining == MAX_FRAME_BYTES {
            return Ok(None);
        }
        ensure!(count > 0 && line.ends_with(b"\r\n"), "Incomplete or oversized LSP header");
        remaining -= count;
        if line == b"\r\n" {
            break;
        }
        ensure!(line.is_ascii(), "Invalid LSP header encoding");
        let header = std::str::from_utf8(&line[..count - 2])?;
        let (name, value) = header.split_once(':').context("Invalid LSP header")?;
        if name.eq_ignore_ascii_case("Content-Length") {
            let value = value.trim();
            ensure!(!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
                "Invalid LSP frame length");
            let count: usize = value.parse().context("Invalid LSP frame length")?;
            ensure!(length.is_none() && count <= MAX_FRAME_BYTES, "Invalid or oversized LSP frame length");
            length = Some(count);
        } else if name.eq_ignore_ascii_case("Content-Type") {
            let charset = value.split(';').skip(1).find_map(|parameter| {
                let (key, value) = parameter.trim().split_once('=')?;
                key.trim().eq_ignore_ascii_case("charset").then(|| value.trim().trim_matches('"'))
            });
            ensure!(charset.is_none_or(|value| value.eq_ignore_ascii_case("utf-8")
                || value.eq_ignore_ascii_case("utf8")), "Unsupported LSP charset");
        }
    }

    let mut body = vec![0; length.context("Missing LSP Content-Length")?];
    reader.read_exact(&mut body).await.context("Incomplete LSP message")?;
    let value: Value = serde_json::from_slice(&body).context("Invalid LSP JSON")?;
    ensure!(value.get("jsonrpc").and_then(Value::as_str) == Some("2.0"), "Invalid LSP JSON-RPC version");
    Ok(Some(value))
}

pub(super) async fn send(writer: &mut (impl AsyncWrite + Unpin), message: &Value) -> Result<()> {
    struct Body(Vec<u8>);

    impl Write for Body {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > MAX_FRAME_BYTES - self.0.len() {
                return Err(io::Error::other("LSP message exceeds the frame budget"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut body = Body(Vec::new());
    serde_json::to_writer(&mut body, message)?;
    writer.write_all(format!("Content-Length: {}\r\n\r\n", body.0.len()).as_bytes()).await?;
    writer.write_all(&body.0).await?;
    writer.flush().await?;
    Ok(())
}
