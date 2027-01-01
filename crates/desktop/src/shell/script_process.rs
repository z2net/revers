use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use async_channel::Sender;
use process_wrap::tokio::{CommandWrap, KillOnDrop};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::oneshot;

use crate::source::{SourceFile, is_runnable_bash_path};

// Use the same retained output and cleanup budget as the existing terminal process.
pub(super) const OUTPUT_LIMIT: usize = 1024 * 1024;
pub(super) const HOST_ENV: &[&str] = &[
    "PATH", "HOME", "USERPROFILE", "SystemRoot", "SystemDrive", "TEMP", "TMP", "LANG", "LC_ALL",
];
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn script_command(file: &SourceFile, bash: &Path) -> Result<Command> {
    ensure!(is_runnable_bash_path(&file.path), "Run is available for .sh and .bash files");
    let parent = file.path.parent().context("The script has no parent directory")?;
    let mut filename = OsString::from("./");
    filename.push(file.path.file_name().context("The script has no filename")?);
    let mut command = Command::new(bash);
    command.args(["--noprofile", "--norc", "--"]).arg(filename).current_dir(parent)
        .env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for key in HOST_ENV {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    Ok(command)
}

pub(super) enum Progress {
    Running,
    Output,
    Finished(Result<String, String>),
}

pub(super) async fn execute(
    file: SourceFile, program: Option<&Path>, mut stop: oneshot::Receiver<()>,
    output: &Mutex<Output>, progress: &Sender<Progress>,
) -> Result<String> {
    if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return Ok("Stopped before launch".into());
    }
    let bash = revers_bash::resolve_with(program)?;
    let mut command = script_command(&file, &bash.path)?;
    if let Some(path) = bash.bundled_child_path(std::env::var_os("PATH").as_deref())? {
        command.env("PATH", path);
    }
    file.check_saved_version()?;
    execute_command(command, stop, output, progress).await
}

pub(super) async fn execute_command(
    command: Command, mut stop: oneshot::Receiver<()>, output: &Mutex<Output>, progress: &Sender<Progress>,
) -> Result<String> {
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(windows)]
    {
        use process_wrap::tokio::{CreationFlags, JobObject};
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(JobObject);
    }
    #[cfg(unix)]
    command.wrap(process_wrap::tokio::ProcessGroup::leader());
    if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return Ok("Stopped before launch".into());
    }
    let mut child = command.spawn().context("Start GNU Bash")?;
    let stdout = child.stdout().take().context("Bash stdout unavailable")?;
    let stderr = child.stderr().take().context("Bash stderr unavailable")?;
    let _ = progress.send(Progress::Running).await;

    let drain_output = async {
        let (stdout, stderr) = tokio::join!(drain(stdout, output, progress), drain(stderr, output, progress));
        stdout.context("Read Bash stdout")?;
        stderr.context("Read Bash stderr")?;
        Ok::<_, anyhow::Error>(())
    };
    tokio::pin!(drain_output);
    let mut drained = None;
    let (stopped, status) = loop {
        tokio::select! {
            biased;
            _ = &mut stop => {
                if drained.is_some() && let Some(status) = child.try_wait()? {
                    break (false, status);
                }
                child.start_kill().context("Stop Bash")?;
                let status = tokio::time::timeout(CLEANUP_TIMEOUT, async {
                    loop {
                        tokio::select! {
                            status = child.wait() => break status,
                            result = &mut drain_output, if drained.is_none() => drained = Some(result),
                        }
                    }
                }).await.context("Bash did not exit after being stopped")??;
                break (true, status);
            }
            status = child.wait() => break (false, status.context("Wait for Bash")?),
            result = &mut drain_output, if drained.is_none() => drained = Some(result),
        }
    };
    let end = if stopped { "Stopped" } else { "Exited" };
    let outcome = format!("{end} ({})", exit_detail(status));
    if let Some(result) = drained {
        result?;
    } else {
        tokio::select! {
            result = tokio::time::timeout(CLEANUP_TIMEOUT, &mut drain_output) => {
                if let Ok(result) = result {
                    result?;
                } else {
                    let _ = child.start_kill();
                    return Ok(format!("{outcome} · output pipe remained open"));
                }
            }
            _ = &mut stop, if !stopped => {
                if child.start_kill().is_ok() {
                    return Ok(format!("{outcome} · remaining processes interrupted"));
                }
                return Ok(format!("{outcome} · no remaining process could be stopped"));
            }
        }
    }
    Ok(outcome)
}

fn exit_detail(status: ExitStatus) -> String {
    status.code().map_or_else(|| status.to_string(), |code| format!("code {code}"))
}

pub(super) struct Output {
    data: VecDeque<u8>,
    limit: usize,
    pub(super) truncated: bool,
}

impl Output {
    pub(super) fn new(limit: usize) -> Self {
        Self { data: VecDeque::new(), limit, truncated: false }
    }

    pub(super) fn push(&mut self, text: &str) {
        self.data.extend(text.bytes());
        if self.data.len() > self.limit {
            self.truncated = true;
            self.data.drain(..self.data.len() - self.limit);
            while self.data.front().is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000) {
                self.data.pop_front();
            }
        }
    }

    pub(super) fn text(&self) -> String {
        String::from_utf8(self.data.iter().copied().collect()).expect("Run output contains valid UTF-8")
    }
}

async fn drain(mut stream: impl AsyncRead + Unpin, output: &Mutex<Output>, progress: &Sender<Progress>)
    -> std::io::Result<()>
{
    let mut buffer = [0; 8192];
    let mut retained = 0;
    loop {
        let count = stream.read(&mut buffer[retained..]).await?;
        if count == 0 {
            break;
        }
        let total = retained + count;
        retained = 0;
        {
            let mut output = output.lock().expect("Run output lock");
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
        let _ = progress.try_send(Progress::Output);
        buffer.copy_within(total - retained..total, 0);
    }
    if retained != 0 {
        output.lock().expect("Run output lock").push("\u{fffd}");
        let _ = progress.try_send(Progress::Output);
    }
    Ok(())
}
