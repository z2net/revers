use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use contracts::{Address, Source};
use project::Project;
use serde::{Deserialize, Serialize};

const WAIT: Duration = Duration::from_secs(10);
const ORIGINAL: [u8; 2] = [0x90, 0xc3];

#[derive(Debug, Deserialize, Serialize)]
struct Outcome {
    error: Option<String>,
    dirty: bool,
    revision: u64,
    byte: u8,
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref() {
        Some(mode) if mode == OsStr::new("--writer") => {
            let binary = PathBuf::from(args.next().context("missing binary")?);
            let gate = PathBuf::from(args.next().context("missing start file")?);
            let byte = args.next().context("missing byte")?.to_string_lossy().parse()?;
            writer(&binary, &gate, byte)
        }
        Some(mode) if mode == OsStr::new("--locker") => {
            locker(Path::new(&args.next().context("missing lock file")?))
        }
        _ => {
            independent_writers(false)?;
            independent_writers(true)?;
            release_lock_after_process_exit()?;
            refuse_changed_original()?;
            acknowledge_matching_publication()
        }
    }
}

fn raw(path: &Path) -> Result<Project> {
    Project::open(path, Some(Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4000 }))
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".revers.json");
    name.push(suffix);
    PathBuf::from(name)
}

fn writer(path: &Path, gate: &Path, byte: u8) -> Result<()> {
    let mut project = raw(path)?;
    project.patch(Address::file(0), &[byte])?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "ready")?;
    out.flush()?;
    let deadline = Instant::now() + WAIT;
    while !gate.is_file() {
        ensure!(Instant::now() < deadline, "writer did not receive the common start signal");
        thread::sleep(Duration::from_millis(5));
    }
    attempt(&mut project, &mut out)?;
    if std::io::stdin().lock().lines().next().transpose()?.as_deref() == Some("retry") {
        attempt(&mut project, &mut out)?;
    }
    Ok(())
}

fn attempt(project: &mut Project, output: &mut impl Write) -> Result<()> {
    let error = project.save().err().map(|error| format!("{error:#}"));
    let snapshot = project.snapshot();
    let outcome = Outcome {
        error, dirty: project.dirty(), revision: snapshot.revision(), byte: snapshot.value().edits.patches[&0],
    };
    serde_json::to_writer(&mut *output, &outcome)?;
    writeln!(output)?;
    output.flush()?;
    Ok(())
}

fn locker(lock_path: &Path) -> Result<()> {
    let lock = OpenOptions::new().read(true).write(true).open(lock_path)?;
    lock.try_lock()?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "ready")?;
    out.flush()?;
    let _ = std::io::stdin().lock().lines().next();
    Ok(())
}

struct Actor {
    process: Child,
    input: Option<ChildStdin>,
    lines: Receiver<std::io::Result<String>>,
}

impl Actor {
    fn spawn(mode: &str, path: &Path, writer: Option<(&Path, u8)>) -> Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(mode).arg(path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        if let Some((gate, byte)) = writer {
            command.arg(gate).arg(byte.to_string());
        }
        let mut process = command.spawn()?;
        let input = process.stdin.take();
        let stdout = process.stdout.take().context("missing actor stdout")?;
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line).is_err() { break; }
            }
        });
        Ok(Self { process, input, lines })
    }

    fn line(&self) -> Result<String> {
        Ok(self.lines.recv_timeout(WAIT).context("waiting for storage test actor")??)
    }

    fn outcome(&self) -> Result<Outcome> {
        serde_json::from_str(&self.line()?).context("invalid outcome from storage test actor")
    }

    fn finish(mut self) -> Result<()> {
        self.input = None;
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.process.try_wait()? {
                ensure!(status.success(), "storage test actor failed: {status}");
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "storage test actor did not exit");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Actor {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn independent_writers(existing: bool) -> Result<()> {
    let directory = tempfile::tempdir()?;
    let binary = directory.path().join("live program.bin");
    let start = directory.path().join("start both writers");
    fs::write(&binary, ORIGINAL)?;
    if existing {
        let mut outer = raw(&binary)?;
        outer.patch(Address::file(0), &[0xcc])?;
        outer.save()?;
    } else {
        assert!(!sidecar(&binary, "").exists());
    }
    let mut left = Actor::spawn("--writer", &binary, Some((&start, 0xa1)))?;
    let mut right = Actor::spawn("--writer", &binary, Some((&start, 0xb2)))?;
    assert_eq!(left.line()?, "ready");
    assert_eq!(right.line()?, "ready");
    fs::write(&start, b"")?;
    let left_outcome = left.outcome()?;
    let right_outcome = right.outcome()?;
    assert_ne!(left_outcome.error.is_none(), right_outcome.error.is_none(), "{left_outcome:?} {right_outcome:?}");
    let (success, refused, loser) = if left_outcome.error.is_none() {
        (left_outcome, right_outcome, &mut right)
    } else {
        (right_outcome, left_outcome, &mut left)
    };
    assert!(!success.dirty && refused.dirty);
    assert_eq!(success.revision, 1);
    assert_eq!(refused.revision, 1);
    let error = refused.error.as_deref().unwrap();
    assert!(error.contains("Another instance") || error.contains("The saved project changed on disk"), "{error}");
    loser.input.as_mut().unwrap().write_all(b"retry\n")?;
    let retry = loser.outcome()?;
    assert!(retry.error.as_deref().unwrap_or_default().contains("The saved project changed on disk"), "{retry:?}");
    assert!(retry.dirty);
    assert_eq!(retry.byte, refused.byte);
    assert_eq!(retry.revision, refused.revision);
    left.finish()?;
    right.finish()?;
    assert_eq!(Project::open(&binary, None)?.record().edits.patches[&0], success.byte);
    assert_eq!(fs::read(&binary)?, ORIGINAL);
    Ok(())
}

fn release_lock_after_process_exit() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let binary = directory.path().join("test.bin");
    fs::write(&binary, ORIGINAL)?;
    let mut project = raw(&binary)?;
    let lock_path = sidecar(&binary, ".lock");
    assert!(!lock_path.exists());
    project.save()?;
    assert!(lock_path.is_file());
    let mut other = Actor::spawn("--locker", &lock_path, None)?;
    assert_eq!(other.line()?, "ready");
    project.patch(Address::file(0), &[0xcc])?;
    let before = fs::read(sidecar(&binary, ""))?;
    let error = project.save().unwrap_err().to_string();
    assert!(error.contains("Another instance"), "{error}");
    assert!(project.dirty());
    assert_eq!(fs::read(sidecar(&binary, ""))?, before);
    other.process.kill()?;
    other.process.wait()?;
    assert!(lock_path.is_file());
    project.save()?;
    assert!(!project.dirty());
    Ok(())
}

fn refuse_changed_original() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let binary = directory.path().join("test.bin");
    fs::write(&binary, ORIGINAL)?;
    let mut project = raw(&binary)?;
    project.save()?;
    let before = fs::read(sidecar(&binary, ""))?;
    let revision = project.patch(Address::file(0), &[0xcc])?;
    fs::write(&binary, [0x90, 0x90])?;
    let error = project.save().unwrap_err().to_string();
    assert!(error.contains("Source binary changed on disk"), "{error}");
    assert_eq!(fs::read(sidecar(&binary, ""))?, before);
    assert_eq!(fs::read(&binary)?, [0x90, 0x90]);
    assert_eq!(project.snapshot().revision(), revision);
    assert!(project.dirty());
    fs::write(&binary, ORIGINAL)?;
    project.save()?;
    assert!(!project.dirty());
    Ok(())
}

fn acknowledge_matching_publication() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let binary = directory.path().join("test.bin");
    fs::write(&binary, ORIGINAL)?;
    let mut author = raw(&binary)?;
    let mut retry = raw(&binary)?;
    author.patch(Address::file(0), &[0xcc])?;
    let revision = retry.patch(Address::file(0), &[0xcc])?;
    author.save()?;
    let before = fs::read(sidecar(&binary, ""))?;
    retry.save()?;
    assert!(!retry.dirty());
    assert_eq!(retry.snapshot().revision(), revision);
    assert_eq!(fs::read(sidecar(&binary, ""))?, before);
    retry.patch(Address::file(0), &[0x41])?;
    retry.save()?;
    assert_eq!(Project::open(&binary, None)?.record().edits.patches[&0], 0x41);
    assert_eq!(fs::read(&binary)?, ORIGINAL);
    Ok(())
}
