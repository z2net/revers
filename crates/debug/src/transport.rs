use std::io::{BufRead, BufReader, Read, Write};
use std::process::Stdio;
use std::thread;

use anyhow::{Context, Result, ensure};
use async_channel::{Receiver, Sender};
use process_wrap::std::{ChildWrapper, CommandWrap};
use revers_environments::DapStreams;
use serde_json::Value;

use crate::Launch;

const HEADER: &[u8] = b"Content-Length: ";
pub(crate) const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub enum Incoming {
    Message(Value),
    Broken(String),
}

pub struct Connection {
    child: Option<Box<dyn ChildWrapper>>,
    outgoing: Sender<Value>,
    events: Receiver<Incoming>,
    stderr: std::sync::Arc<std::sync::Mutex<String>>,
}

impl Connection {
    pub fn spawn(launch: &Launch) -> Result<Self> {
        let runtime_path = launch.runtime.as_ref().map(|directory| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let existing = std::env::split_paths(&path).filter(|path| path.is_absolute());
            std::env::join_paths(std::iter::once(directory.clone()).chain(existing))
        }).transpose().context("Adapter runtime cannot be added to PATH")?;
        let mut command = CommandWrap::with_new(&launch.adapter, |command| {
            command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            if let Some(runtime_path) = runtime_path {
                command.env("PATH", runtime_path);
            }
            if let Some(parent) = launch.adapter.parent() {
                command.current_dir(parent);
            }
        });
        #[cfg(windows)]
        command.wrap(process_wrap::std::JobObject)
            .wrap(process_wrap::std::CreationFlags(0x08000000));
        #[cfg(unix)]
        command.wrap(process_wrap::std::ProcessGroup::leader());
        let mut child = command.spawn().with_context(|| format!("Cannot launch {}", launch.adapter.display()))?;
        let input = child.stdin().take().context("Adapter stdin unavailable")?;
        let output = child.stdout().take().context("Adapter stdout unavailable")?;
        let error = child.stderr().take().context("Adapter stderr unavailable")?;
        Ok(Self::connect(Some(child), input, output, error))
    }

    pub fn from_guest(streams: DapStreams) -> Self {
        Self::connect(None, streams.stdin, streams.stdout, streams.stderr)
    }

    fn connect(child: Option<Box<dyn ChildWrapper>>, mut input: impl Write + Send + 'static,
        output: impl Read + Send + 'static, mut error: impl Read + Send + 'static,
    ) -> Self {
        let mut output = BufReader::new(output);
        let (sender, events) = async_channel::bounded(1);
        let (outgoing, requests) = async_channel::unbounded();
        let stderr = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let error_log = stderr.clone();
        thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(count) = error.read(&mut chunk) {
                if count == 0 { break; }
                let mut log = error_log.lock().unwrap();
                log.push_str(&String::from_utf8_lossy(&chunk[..count]));
                let excess = log.len().saturating_sub(chunk.len());
                if excess > 0 {
                    let boundary = log.ceil_char_boundary(excess);
                    log.drain(..boundary);
                }
            }
        });
        let writer = sender.clone();
        thread::spawn(move || {
            while let Ok(message) = requests.recv_blocking() {
                if let Err(error) = write_frame(&mut input, &message) {
                    let _ = writer.send_blocking(Incoming::Broken(format!("Adapter input failed: {error:#}")));
                    break;
                }
            }
        });
        thread::spawn(move || loop {
            let incoming = match read_frame(&mut output) {
                Ok(Some(message)) => Incoming::Message(message),
                Ok(None) => Incoming::Broken("Adapter closed its protocol output".into()),
                Err(error) => Incoming::Broken(format!("Invalid adapter output: {error:#}")),
            };
            let closed = matches!(incoming, Incoming::Broken(_));
            if sender.send_blocking(incoming).is_err() || closed {
                break;
            }
        });
        Self { child, outgoing, events, stderr }
    }

    pub fn events(&self) -> Receiver<Incoming> {
        self.events.clone()
    }

    pub fn send(&self, message: Value) -> Result<()> {
        self.outgoing.try_send(message).context("Adapter input is closed")
    }

    pub fn stderr(&self) -> String {
        self.stderr.lock().unwrap().trim().to_owned()
    }

    pub fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.child.as_mut()?.try_wait().ok().flatten()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.events.close();
        self.outgoing.close();
        if let Some(mut child) = self.child.take() {
            thread::spawn(move || { let _ = child.kill(); });
        }
    }
}

fn read_frame(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut line = Vec::new();
    let max = HEADER.len() + usize::MAX.ilog10() as usize + 3;
    if reader.take(max as u64).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    let length = line.strip_prefix(HEADER).and_then(|line| line.strip_suffix(b"\r\n"))
        .context("Expected Content-Length with CRLF")?;
    let length: usize = std::str::from_utf8(length)?.parse().context("Invalid Content-Length")?;
    ensure!(length <= MAX_FRAME_BYTES, "DAP message exceeds the {MAX_FRAME_BYTES}-byte frame limit");
    let mut blank = [0; 2];
    reader.read_exact(&mut blank)?;
    ensure!(&blank == b"\r\n", "Missing DAP header terminator");
    let mut bytes = Vec::new();
    reader.take(length as u64).read_to_end(&mut bytes)?;
    ensure!(bytes.len() == length, "Incomplete DAP message body");
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn write_frame(writer: &mut impl Write, message: &Value) -> Result<()> {
    let body = serde_json::to_vec(message)?;
    ensure!(body.len() <= MAX_FRAME_BYTES, "DAP message exceeds the {MAX_FRAME_BYTES}-byte frame limit");
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn framing_uses_utf8_bytes_and_reads_the_next_frame() -> Result<()> {
        let first = json!({"output":"привет"});
        let second = json!({"event":"stopped"});
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &first)?;
        write_frame(&mut bytes, &second)?;
        let mut reader = Cursor::new(bytes);
        assert_eq!(read_frame(&mut reader)?, Some(first));
        assert_eq!(read_frame(&mut reader)?, Some(second));
        assert_eq!(read_frame(&mut reader)?, None);
        Ok(())
    }

    #[test]
    fn malformed_and_truncated_frames_fail() {
        for sample in ["hello\n", "Content-Length: -1\r\n\r\n", "Content-Length: 9\r\n\r\n{}",
            "Content-Length: 999999999\r\n\r\n"] {
            assert!(read_frame(&mut Cursor::new(sample)).is_err());
        }
    }
}
