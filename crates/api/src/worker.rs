use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};

use crate::{Answer, Job};

/// One cancellable local worker. Cancellation never makes this handle reusable.
#[derive(Default)]
pub struct WorkerProcess {
    executable: Option<PathBuf>,
    started: AtomicBool,
    cancelled: AtomicBool,
    child: Mutex<Option<Child>>,
}

impl WorkerProcess {
    pub fn new() -> Self {
        Self::default()
    }

    /// The caller supplies a trusted local executable that implements the worker protocol.
    pub fn for_executable(executable: PathBuf) -> Self {
        Self { executable: Some(executable), ..Self::default() }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.kill();
    }

    fn kill(&self) {
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }

    pub fn run(&self, job: Job) -> Result<Answer> {
        self.run_inner(job, None)
    }

    /// Limit bytes read from the worker before deserializing its response.
    pub fn run_with_output_limit(&self, job: Job, limit: u64) -> Result<Answer> {
        self.run_inner(job, Some(limit))
    }

    fn run_inner(&self, job: Job, output_limit: Option<u64>) -> Result<Answer> {
        ensure!(!self.started.swap(true, Ordering::SeqCst), "Analysis worker has already been used");
        ensure!(!self.cancelled.load(Ordering::SeqCst), "Analysis cancelled");
        let executable = self.executable.clone().map_or_else(std::env::current_exe, Ok)?;
        let mut child = Command::new(executable)
            .arg("--worker")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().context("Cannot start analysis worker")?;
        let input = child.stdin.take().expect("piped worker stdin");
        let output = child.stdout.take().expect("piped worker stdout");
        {
            let mut slot = self.child.lock().unwrap();
            if self.cancelled.load(Ordering::SeqCst) {
                let _ = child.kill();
            }
            *slot = Some(child);
        }
        let response = (|| {
            let mut input = BufWriter::new(input);
            serde_json::to_writer(&mut input, &job).context("Cannot send analysis job")?;
            input.flush().context("Cannot flush analysis job")?;
            drop(input);
            let output = BufReader::new(output);
            let result: std::result::Result<Answer, String> = if let Some(limit) = output_limit {
                let mut bytes = Vec::new();
                output.take(limit.saturating_add(1)).read_to_end(&mut bytes).context("Cannot read analysis worker")?;
                ensure!(bytes.len() as u64 <= limit, "Analysis exceeds the worker response size limit");
                serde_json::from_slice(&bytes)
            } else {
                serde_json::from_reader(output)
            }.context("Invalid analysis worker response")?;
            Ok(result)
        })();
        if response.is_err() {
            self.kill();
        }
        let status = loop {
            // A worker can close its pipes before exiting. Keep kill available while waiting for it.
            let observed = self.child.lock().unwrap().as_mut().expect("worker child").try_wait();
            match observed {
                Ok(Some(status)) => {
                    self.child.lock().unwrap().take();
                    break status;
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(error) => {
                    self.kill();
                    let mut child = self.child.lock().unwrap().take().expect("worker child");
                    let _ = child.wait();
                    return Err(error).context("Cannot reap analysis worker");
                }
            }
        };
        ensure!(!self.cancelled.load(Ordering::SeqCst), "Analysis cancelled");
        let answer = response.with_context(|| format!("Analysis worker ended with {status}"))?;
        ensure!(status.success(), "Analysis worker ended with {status}");
        let answer = answer.map_err(|message| anyhow!("{message}"))?;
        ensure!(job.matches_answer(&answer), "The analysis worker returned a mismatched report");
        Ok(answer)
    }
}
