use crate::process;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{Notify, watch};

#[derive(Clone, Debug)]
pub struct TerminalOffer {
    pub bash: PathBuf,
    pub cwd: PathBuf,
    pub script: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub output_limit: usize,
    inherited_path: Option<OsString>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateParams {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: Vec<EnvVariable>,
    cwd: Option<PathBuf>,
    output_byte_limit: Option<usize>,
}

#[derive(Deserialize)]
struct EnvVariable {
    name: String,
    value: String,
}

impl TerminalOffer {
    pub fn from_request(params: Value, bash: &revers_bash::Bash, root: &Path, max_output: usize) -> Result<Self> {
        let params: CreateParams = serde_json::from_value(params)?;
        let command = Path::new(&params.command);
        ensure!(matches!(params.command.as_str(), "bash" | "bash.exe") || command == bash.path.as_path(),
            "Terminal accepts only the configured GNU Bash with -c");
        let mut args = params.args.into_iter();
        ensure!(args.next().as_deref() == Some("-c"), "Terminal requires Bash -c SCRIPT");
        let script = args.next().context("Terminal requires a Bash script")?;
        let cwd = params.cwd.unwrap_or_else(|| root.to_path_buf());
        ensure!(cwd.is_absolute(), "Terminal working directory must be absolute");
        let cwd = cwd.canonicalize().context("Resolve terminal working directory")?;
        ensure!(cwd.is_dir() && cwd.starts_with(root), "Terminal working directory is outside this session");
        let env = params.env.into_iter().map(|variable| {
            let name = variable.name.to_ascii_uppercase();
            ensure!(!name.is_empty() && !name.contains(['=', '\0']) && !variable.value.contains('\0'),
                "Invalid terminal environment variable");
            ensure!(!matches!(name.as_str(), "BASH_ENV" | "ENV" | "SHELLOPTS" | "BASHOPTS" |
                "LD_PRELOAD" | "LD_LIBRARY_PATH" | "LD_AUDIT") &&
                !name.starts_with("BASH_FUNC_") && !name.starts_with("DYLD_"),
                "Terminal environment variable {name} changes process initialization");
            Ok((variable.name, variable.value))
        }).collect::<Result<Vec<_>>>()?;
        let output_limit = params.output_byte_limit.unwrap_or(max_output);
        ensure!(output_limit <= max_output, "Requested terminal output exceeds this session's {max_output} byte budget");
        let inherited_path = if env.iter().any(|(name, _)| revers_bash::is_path_variable(name)) {
            None
        } else {
            let inherited = std::env::var_os("PATH");
            bash.bundled_child_path(inherited.as_deref())?.or(inherited)
        };
        Ok(Self { bash: bash.path.clone(), cwd, script, args: args.collect(), env, output_limit, inherited_path })
    }

    fn command(&self, root: &Path) -> Result<Command> {
        let cwd = self.cwd.canonicalize().context("Recheck terminal working directory")?;
        ensure!(cwd == self.cwd && cwd.is_dir() && cwd.starts_with(root), "Terminal working directory changed");
        let mut command = Command::new(&self.bash);
        command.args(["--noprofile", "--norc", "-c"]).arg(&self.script).args(&self.args)
            .current_dir(cwd).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for key in ["HOME", "USERPROFILE", "SystemRoot", "SystemDrive", "TEMP", "TMP", "LANG", "LC_ALL"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        if let Some(path) = &self.inherited_path {
            command.env("PATH", path);
        }
        command.envs(self.env.iter().map(|(key, value)| (key, value)));
        Ok(command)
    }
}

pub struct Terminal {
    output: Arc<Capture>,
    stop: watch::Sender<bool>,
    pub exit: watch::Receiver<Option<std::result::Result<Value, String>>>,
}

impl Terminal {
    pub fn spawn(offer: TerminalOffer, root: &Path, shutdown: Duration, updates: Arc<Notify>) -> Result<Self> {
        let mut child = process::spawn(offer.command(root)?)?;
        let stdout = child.stdout().take().context("Bash stdout unavailable")?;
        let stderr = child.stderr().take().context("Bash stderr unavailable")?;
        let (stop, mut interrupted) = watch::channel(false);
        let (exit_tx, exit) = watch::channel(None);
        let output = Arc::new(Capture::new(offer.output_limit, updates));
        let report = output.clone();
        let mut stdout = tokio::spawn(drain(stdout, output.clone()));
        let mut stderr = tokio::spawn(drain(stderr, output.clone()));
        tokio::spawn(async move {
            let status = tokio::select! {
                biased;
                _ = interrupted.changed() => match child.start_kill() {
                    Ok(()) => tokio::time::timeout(shutdown, child.wait()).await
                        .context("Bash did not exit after being stopped").and_then(|result| Ok(result?)),
                    Err(error) => match child.try_wait() {
                        Ok(Some(status)) => Ok(status),
                        _ => Err(error.into()),
                    },
                },
                status = child.wait() => status.map_err(Into::into),
            };
            if tokio::time::timeout(shutdown, async { tokio::join!(&mut stdout, &mut stderr) }).await.is_err() {
                stdout.abort();
                stderr.abort();
                exit_tx.send_replace(Some(Err("Bash exited with an open output pipe".into())));
                report.changed();
                return;
            }
            exit_tx.send_replace(Some(status.map(exit_status).map_err(|error| error.to_string())));
            report.changed();
        });
        Ok(Self { output, stop, exit })
    }

    pub fn stop(&self) {
        self.stop.send_replace(true);
    }

    pub fn take_update(&self) -> bool {
        self.output.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn snapshot(&self) -> Result<Value> {
        let exit = self.exit.borrow().clone().transpose().map_err(anyhow::Error::msg)?;
        let output = self.output.contents.lock().expect("Bash output lock");
        let mut snapshot = json!({ "output": output.text(), "truncated": output.truncated });
        if let Some(exit) = exit {
            snapshot["exitStatus"] = exit;
        }
        Ok(snapshot)
    }
}

struct Capture {
    contents: Mutex<Output>,
    dirty: AtomicBool,
    notify: Arc<Notify>,
}

impl Capture {
    fn new(limit: usize, notify: Arc<Notify>) -> Self {
        Self { contents: Mutex::new(Output::new(limit)), dirty: AtomicBool::new(false), notify }
    }

    fn changed(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            self.notify.notify_one();
        }
    }
}

pub async fn wait(mut exit: watch::Receiver<Option<std::result::Result<Value, String>>>) -> Result<Value> {
    loop {
        if let Some(result) = exit.borrow_and_update().clone() {
            return result.map_err(anyhow::Error::msg);
        }
        exit.changed().await.context("Bash status unavailable")?;
    }
}

fn exit_status(status: ExitStatus) -> Value {
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.signal().map(|signal| {
            status.to_string().split_once('(').and_then(|(_, suffix)| suffix.strip_suffix(')'))
                .map(str::to_owned).unwrap_or_else(|| signal.to_string())
        })
    };
    #[cfg(not(unix))]
    let signal: Option<String> = None;
    json!({ "exitCode": status.code(), "signal": signal })
}

struct Output {
    data: VecDeque<u8>,
    limit: usize,
    truncated: bool,
}

impl Output {
    fn new(limit: usize) -> Self {
        Self { data: VecDeque::new(), limit, truncated: false }
    }

    fn push(&mut self, text: &str) {
        self.data.extend(text.bytes());
        if self.data.len() <= self.limit {
            return;
        }
        self.truncated = true;
        self.data.drain(..self.data.len() - self.limit);
        while self.data.front().is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000) {
            self.data.pop_front();
        }
    }

    fn text(&self) -> String {
        String::from_utf8(self.data.iter().copied().collect()).expect("Bash output is valid UTF-8")
    }
}

async fn drain(mut stream: impl AsyncRead + Unpin, captured: Arc<Capture>) {
    let mut buffer = [0; 8192];
    let mut retained = 0;
    while let Ok(count) = stream.read(&mut buffer[retained..]).await {
        if count == 0 {
            break;
        }
        let total = retained + count;
        retained = 0;
        {
            let mut output = captured.contents.lock().expect("Bash output lock");
            let mut chunks = buffer[..total].utf8_chunks().peekable();
            while let Some(chunk) = chunks.next() {
                output.push(chunk.valid());
                let invalid = chunk.invalid();
                if !invalid.is_empty() {
                    if chunks.peek().is_none() && std::str::from_utf8(invalid)
                        .is_err_and(|error| error.error_len().is_none())
                    {
                        retained = invalid.len();
                    } else {
                        output.push("\u{fffd}");
                    }
                }
            }
        }
        captured.changed();
        buffer.copy_within(total - retained..total, 0);
    }
    if retained != 0 {
        captured.contents.lock().expect("Bash output lock").push("\u{fffd}");
        captured.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_tail_starts_at_a_complete_character_and_zero_retains_nothing() {
        let mut output = Output::new(3);
        output.push("路ab");
        assert_eq!(output.text(), "ab");
        assert!(output.truncated);
        let mut output = Output::new(0);
        output.push("路");
        assert!(output.truncated);
        assert!(output.text().is_empty());
    }

    #[tokio::test]
    async fn malformed_byte_does_not_consume_a_later_split_character() {
        use tokio::io::AsyncWriteExt;
        let output = Arc::new(Capture::new(8, Arc::new(Notify::new())));
        let (reader, mut writer) = tokio::io::duplex(2);
        let (written, ()) = tokio::join!(async move {
            writer.write_all(&[0xff, 0xe8, 0xb7, 0xaf]).await
        }, drain(reader, output.clone()));
        written.unwrap();
        assert_eq!(output.contents.lock().unwrap().text(), "\u{fffd}路");
    }
}
