use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::io::{self, Write};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

pub enum Message {
    Request { id: Value, method: String, params: Value },
    Notification { method: String, params: Value },
    Result { id: u64, result: std::result::Result<Value, Value> },
}

pub struct Reader<R> {
    input: R,
    frame: Vec<u8>,
    limit: usize,
}

impl<R: AsyncBufRead + Unpin> Reader<R> {
    pub fn new(input: R, limit: usize) -> Self {
        Self { input, frame: Vec::new(), limit }
    }

    pub async fn read(&mut self) -> Result<Option<Message>> {
        loop {
            let available = self.input.fill_buf().await.context("Read ACP stdout")?;
            if available.is_empty() {
                ensure!(self.frame.is_empty(), "ACP stdout ended inside a JSON-RPC frame");
                return Ok(None);
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let len = newline.unwrap_or(available.len());
            ensure!(len <= self.limit.saturating_sub(self.frame.len()),
                "ACP frame exceeds the configured {} byte limit", self.limit);
            self.frame.extend_from_slice(&available[..len]);
            self.input.consume(len + usize::from(newline.is_some()));
            if newline.is_some() {
                let result = parse(&self.frame).context("Invalid ACP stdout frame");
                self.frame.clear();
                return result.map(Some);
            }
        }
    }
}

fn parse(frame: &[u8]) -> Result<Message> {
    let mut value: Value = serde_json::from_slice(frame)?;
    let object = value.as_object_mut().context("Expected one JSON-RPC object")?;
    ensure!(object.get("jsonrpc").and_then(Value::as_str) == Some("2.0"), "Missing JSON-RPC 2.0 envelope");
    let id = object.remove("id");
    if let Some(method) = object.remove("method") {
        let method = method.as_str().context("ACP method must be a string")?.to_owned();
        let params = object.remove("params").unwrap_or(Value::Null);
        ensure!(params.is_null() || params.is_object(), "ACP params must be an object");
        ensure!(!object.contains_key("result") && !object.contains_key("error"), "Invalid JSON-RPC request");
        return match id {
            Some(id) if id.is_string() || id.is_i64() || id.is_u64() => Ok(Message::Request { id, method, params }),
            Some(_) => bail!("Unsupported JSON-RPC request id"),
            None => Ok(Message::Notification { method, params }),
        };
    }
    let id = id.and_then(|id| id.as_u64()).context("Unexpected JSON-RPC response id")?;
    let result = match (object.remove("result"), object.remove("error")) {
        (Some(result), None) => Ok(result),
        (None, Some(error)) if error["code"].is_i64() && error["message"].is_string() => Err(error),
        _ => bail!("Invalid ACP response envelope"),
    };
    Ok(Message::Result { id, result })
}

pub fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

pub fn success(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

pub fn encode(frame: &Value, limit: usize) -> Result<Vec<u8>> {
    struct Bounded {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl Write for Bounded {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if data.len() > self.limit.saturating_sub(self.bytes.len()) {
                return Err(io::Error::other("ACP frame exceeds the configured outbound limit"));
            }
            self.bytes.extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut target = Bounded { bytes: Vec::new(), limit };
    serde_json::to_writer(&mut target, frame)?;
    target.bytes.push(b'\n');
    Ok(target.bytes)
}

pub async fn write(
    output: &mut (impl AsyncWrite + Unpin), bytes: &[u8], timeout: Duration,
) -> Result<()> {
    tokio::time::timeout(timeout, output.write_all(bytes)).await.context("ACP write timed out")?
        .context("Write ACP stdin")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn framed_input_keeps_bytes_between_refills_and_rejects_an_oversize_frame() {
        let input = br#"{"jsonrpc":"2.0","id":"p","method":"session/request_permission"}"#;
        let framed = [input.as_slice(), b"\n"].concat();
        let mut reader = Reader::new(BufReader::with_capacity(2, framed.as_slice()), input.len());
        assert!(matches!(reader.read().await.unwrap(), Some(Message::Request { id, .. }) if id == "p"));
        assert!(reader.read().await.unwrap().is_none());
        let mut reader = Reader::new(BufReader::with_capacity(2, framed.as_slice()), input.len() - 1);
        assert!(reader.read().await.is_err());
    }

    #[test]
    fn outbound_budget_counts_json_escaping_and_excludes_the_separator() {
        let frame = json!({ "text": "\n\u{0}路" });
        let len = serde_json::to_vec(&frame).unwrap().len();
        assert_eq!(encode(&frame, len).unwrap().len(), len + 1);
        assert!(encode(&frame, len - 1).is_err());
    }
}
