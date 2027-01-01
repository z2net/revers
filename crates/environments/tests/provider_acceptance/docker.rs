use std::fs;
use std::io::{BufRead, BufReader};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

use revers_environments::{
    Cleanup, ErrorKind, ExitCause, LaunchKind, LaunchRequest, Profile, ProfileConfig, ProfileReview, Ready, RunReady,
    Session, SessionStatus, Target, prepare,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{OBSERVE, STARTUP, STOP, dap, ready, read_pipe, terminal};

const CLI: &str = r"C:\Program Files\Docker\Docker\resources\bin\docker.exe";
const PIPE: &str = "npipe:////./pipe/dockerDesktopLinuxEngine";
const PINNED_IMAGE: &str = "docker.io/library/swift@sha256:3fbe72cab3c132f3e441b6298f8626d11ff13eb363dcb23dea40871f9c5a4407";
const MANIFEST: &str = "sha256:3fbe72cab3c132f3e441b6298f8626d11ff13eb363dcb23dea40871f9c5a4407";
const LABEL: &str = "org.revers.environment.run";
const SCRIPT: &str = include_str!("../fixtures/provider_docker.sh");
const SOURCE: &[u8] = include_bytes!("../fixtures/provider_debug.c");

struct DockerFixture {
    executable: PathBuf,
    config_dir: tempfile::TempDir,
    image: String,
}

struct GuestTools {
    bash: String,
    clang: Option<String>,
    lldb_dap: Option<String>,
}

struct OwnedSession(Session);

impl Deref for OwnedSession {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.0
    }
}

impl Drop for OwnedSession {
    fn drop(&mut self) {
        let control = &self.0.control;
        if !matches!(control.status(), SessionStatus::Finished(_) | SessionStatus::Unconfirmed(_)) {
            control.request_stop();
        }
        let deadline = Instant::now() + STOP;
        let status = loop {
            let status = control.status();
            if matches!(status, SessionStatus::Finished(_) | SessionStatus::Unconfirmed(_)) || Instant::now() >= deadline {
                break status;
            }
            std::thread::sleep(OBSERVE);
        };
        if std::thread::panicking() {
            eprintln!("Owned Docker attempt {}: {status:?}", control.id());
        }
    }
}

pub(super) fn verify(cli: &Path, endpoint: &str, image: &str) {
    assert_eq!(endpoint, PIPE, "Only the approved Docker Desktop Linux named pipe is accepted");
    assert!(cli.is_absolute());
    assert_eq!(fs::canonicalize(cli).unwrap(), fs::canonicalize(CLI).unwrap(), "Use the approved installed Docker executable");
    assert!(image.strip_prefix("sha256:").is_some_and(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())));
    assert!(std::env::var_os("REVERS_PROVIDER_TEST_HOST_SENTINEL").is_some(), "Set the fixture-only forwarding sentinel");
    let fixture = DockerFixture { executable: cli.into(), config_dir: tempfile::tempdir().unwrap(), image: image.into() };
    let tools = fixture.discover();
    let profile = fixture.profile(Some(&tools.bash), tools.lldb_dap.as_deref());
    let project = tempfile::Builder::new().prefix("revers-docker-input-").tempdir().unwrap();
    fs::write(project.path().join("provider.sh"), SCRIPT.replace("\r\n", "\n")).unwrap();
    fs::write(project.path().join("selected.txt"), b"approved fixture input\n").unwrap();
    let exited = check_run(&fixture, &profile, &tools, project.path());
    let stopped = check_stop(&fixture, &profile, &tools, project.path());
    assert_ne!(exited, stopped, "Independent launches must keep independent result directories");
    check_cancel(&fixture, &profile, &tools, project.path());

    match (tools.clang.as_deref(), tools.lldb_dap.as_deref()) {
        (Some(clang), Some(_)) => compile_and_debug(&fixture, &profile, &tools.bash, clang, project.path()),
        _ => println!("A7 blocked: the pinned image did not expose both clang and lldb-dap"),
    }
}

impl DockerFixture {
    fn profile(&self, bash: Option<&str>, dap: Option<&str>) -> Profile {
        let declaration = json!({
            "schema": 1, "name": "Docker acceptance fixture", "isolation": "strict_offline",
            "policy": {"startup_timeout_ms": STARTUP.as_millis() as u64, "stop_timeout_ms": STOP.as_millis() as u64},
            "backend": {"kind": "docker", "executable": self.executable, "local_endpoint": PIPE,
                "image_id": self.image, "guest_bash": bash, "guest_dap": dap},
        });
        ProfileReview::new(ProfileConfig::from_json(&declaration.to_string()).unwrap()).unwrap().trust().unwrap()
    }

    fn command(&self, args: &[&str]) -> Vec<u8> {
        let mut command = Command::new(&self.executable);
        command.args(["--host", PIPE, "--config"]).arg(self.config_dir.path()).args(args)
            .current_dir(self.config_dir.path()).env_clear()
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for key in ["SystemRoot", "SystemDrive"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.env("TEMP", self.config_dir.path()).env("TMP", self.config_dir.path());
        let mut child = command.spawn().expect("Run the approved local Docker CLI");
        let stdout = read_pipe(Box::new(child.stdout.take().unwrap()));
        let stderr = read_pipe(Box::new(child.stderr.take().unwrap()));
        let deadline = Instant::now() + STARTUP;
        let status = loop {
            if let Some(status) = child.try_wait().expect("Observe the owned Docker CLI process") {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().expect("Stop the timed-out owned Docker CLI");
                child.wait().expect("Reap the timed-out owned Docker CLI");
                panic!("Docker {} exceeded the fixture deadline", args.join(" "));
            }
            std::thread::sleep(OBSERVE);
        };
        let stdout = stdout.recv_timeout(STOP).unwrap().unwrap();
        let stderr = stderr.recv_timeout(STOP).unwrap().unwrap();
        assert!(status.success(), "Docker {} failed: {}", args.join(" "), String::from_utf8_lossy(&stderr));
        stdout
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.command(args)).expect("Docker JSON observation")
    }

    fn discover(&self) -> GuestTools {
        let profile = self.profile(None, None);
        revers_environments::probe(&profile).expect("Probe the approved installed Docker executable and pinned image");
        let engine = self.json(&["info", "--format", "{{json .}}"]);
        assert_eq!(engine["OSType"], "linux");
        assert_eq!(engine["OperatingSystem"], "Docker Desktop");
        assert!(matches!(engine["Architecture"].as_str(), Some("x86_64" | "amd64")));
        let image = self.json(&["image", "inspect", "--format", "{{json .}}", PINNED_IMAGE]);
        assert_eq!(image["Id"], self.image);
        assert_eq!(image["Os"], "linux");
        assert_eq!(image["Architecture"], "amd64");
        assert!(image["RepoDigests"].as_array().is_some_and(|digests| digests.iter().any(|digest| {
            digest.as_str().is_some_and(|digest| digest.rsplit_once('@').is_some_and(|(_, value)| value == MANIFEST))
        })));
        let owner = format!("org.revers.provider.acceptance={}", Uuid::new_v4());
        let discovery = self.command(&[
            "container", "run", "--rm", "--pull=never", "--platform=linux/amd64", "--network=none",
            "--cap-drop=ALL", "--security-opt=no-new-privileges=true", "--read-only", "--label", &owner,
            "--entrypoint", "/bin/sh", &self.image, "-c",
            "for tool in bash clang lldb-dap; do path=$(command -v \"$tool\") || path=; printf '%s=%s\\n' \"$tool\" \"$path\"; done",
        ]);
        let output = String::from_utf8(discovery).expect("Guest tool path output is UTF-8");
        let find = |name| output.lines().filter_map(|line| line.split_once('='))
            .find(|(key, value)| *key == name && value.starts_with('/') && !value.chars().any(char::is_control))
            .map(|(_, value)| value.to_owned());
        let tools = GuestTools {
            bash: find("bash").expect("The pinned Docker image must contain GNU Bash"),
            clang: find("clang"),
            lldb_dap: find("lldb-dap"),
        };
        assert!(self.ids(&owner).is_empty(), "Docker discovery container must remove itself");
        println!("A4 live: Engine {}, daemon {}, image {}, Bash {}, clang {:?}, DAP {:?}",
            engine["ServerVersion"], engine["ID"], image["Id"], tools.bash, tools.clang, tools.lldb_dap);
        tools
    }

    fn ids(&self, label: &str) -> Vec<String> {
        String::from_utf8(self.command(&["container", "ls", "--all", "--no-trunc", "--filter", &format!("label={label}"),
            "--format", "{{.ID}}"])).unwrap().lines().map(|id| {
            assert!(id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()), "Expected a full container ID");
            id.to_owned()
        }).collect()
    }

    fn inspect(&self, session: &Session) -> Value {
        let ids = self.ids(&format!("{LABEL}={}", session.control.id()));
        assert_eq!(ids.len(), 1, "Find only the container belonging to this session");
        let observation = self.json(&["container", "inspect", "--format", "{{json .}}", &ids[0]]);
        assert_eq!(observation["Id"], ids[0]);
        assert_eq!(observation["Config"]["Labels"][LABEL], session.control.id());
        observation
    }

    fn assert_removed(&self, session: &Session) {
        assert!(self.ids(&format!("{LABEL}={}", session.control.id())).is_empty(), "The owned container must be removed");
    }
}

fn run_script(profile: &Profile, project: &Path, files: &[&str], args: Vec<String>) -> OwnedSession {
    let session = prepare(profile, LaunchRequest {
        kind: LaunchKind::Run, gui: false, root: project.to_owned(), files: files.iter().copied().map(PathBuf::from).collect(),
        target: Target::BashScript { path: "provider.sh".into() }, cwd: PathBuf::new(), args,
    }).unwrap().approve().start().unwrap();
    OwnedSession(session)
}

fn check_run(fixture: &DockerFixture, profile: &Profile, tools: &GuestTools, project: &Path) -> PathBuf {
    let args = ["", "гость 🧪", "two words/a", "say \"x\""];
    let mut argv = vec!["run".into(), tools.bash.clone()];
    argv.extend(args.map(str::to_owned));
    let session = run_script(profile, project, &["provider.sh", "selected.txt"], argv);
    let Ready::Run(RunReady { stdin: None, output: Some(output) }) = ready(&session) else {
        panic!("Expected two separate Docker Run pipes");
    };
    let stdout = read_pipe(output.stdout);
    let stderr = read_pipe(output.stderr);
    let (finished, report) = terminal(&session.control, STARTUP + STOP);
    let stdout = stdout.recv_timeout(STOP).unwrap().unwrap();
    let stderr = stderr.recv_timeout(STOP).unwrap().unwrap();
    assert!(finished && matches!(report.cause, ExitCause::Exited) && matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
    assert_eq!(report.exit_code, Some(37), "{report:?}\nstdout: {:?}\nstderr: {:?}", String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr));
    let mut parts = stdout.splitn(3, |byte| *byte == b'\n');
    let bash = parts.next().unwrap();
    assert_eq!(bash, format!("bash={}", tools.bash).as_bytes());
    assert!(parts.next().unwrap().starts_with(b"version="));
    let mut expected = Vec::new();
    for arg in args {
        expected.extend_from_slice(format!("arg={arg}\0").as_bytes());
    }
    assert_eq!(parts.next().unwrap(), expected);
    assert_eq!(stderr, b"fixture-stderr\0");
    assert_eq!(fs::read(project.join("selected.txt")).unwrap(), b"approved fixture input\n");
    let results = report.results_dir.unwrap();
    assert_eq!(fs::read(results.join("fixture-result")).unwrap(), b"run:approved fixture input\n");
    fs::remove_file(results.join("fixture-result")).unwrap();
    fs::remove_dir(&results).unwrap();
    fixture.assert_removed(&session);
    println!("A5/A6 live Run: selected Bash, clean environment, only loopback, RO/RW mounts, argv and byte streams");
    results
}

fn check_stop(fixture: &DockerFixture, profile: &Profile, tools: &GuestTools, project: &Path) -> PathBuf {
    let session = run_script(profile, project, &["provider.sh", "selected.txt"],
        vec!["hold".into(), tools.bash.clone(), (STARTUP + STOP).as_secs().to_string()]);
    let Ready::Run(RunReady { output: Some(output), .. }) = ready(&session) else { panic!("Expected Docker Run output") };
    let _stderr = read_pipe(output.stderr);
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(output.stdout);
        let lines = (&mut reader).lines().take(3).collect::<std::io::Result<Vec<_>>>();
        let _ = send.send(lines.map(|lines| (lines, reader)));
    });
    let (lines, _stdout) = receive.recv_timeout(STARTUP).unwrap().unwrap();
    assert_eq!(lines.last().map(String::as_str), Some("hold ready"));
    let owned = fixture.inspect(&session);
    assert_eq!(owned["Path"], tools.bash);
    assert_eq!(owned["Args"], json!(["--noprofile", "--norc", "--", "/revers/input/provider.sh",
        "hold", tools.bash, (STARTUP + STOP).as_secs().to_string()]));
    let host = &owned["HostConfig"];
    assert_eq!(host["NetworkMode"], "none");
    assert_eq!(host["Privileged"], false);
    assert_eq!(host["CapDrop"], json!(["ALL"]));
    let security = host["SecurityOpt"].as_array().unwrap();
    assert!(security.iter().any(|option| option == "no-new-privileges=true" || option == "no-new-privileges"));
    assert!(security.iter().all(|option| !option.as_str().unwrap_or("").starts_with("seccomp")));
    let env = owned["Config"]["Env"].as_array().unwrap();
    assert!(env.iter().any(|entry| entry == "PATH=/usr/bin:/bin"));
    assert!(env.iter().all(|entry| entry.as_str().is_some_and(|entry| !entry.starts_with("REVERS_PROVIDER_TEST_HOST_SENTINEL="))));
    let mounts = owned["Mounts"].as_array().unwrap();
    assert_eq!(mounts.len(), 2);
    assert!(mounts.iter().any(|mount| mount["Destination"] == "/revers/input" && mount["Type"] == "bind" && mount["RW"] == false));
    assert!(mounts.iter().any(|mount| mount["Destination"] == "/revers/output" && mount["Type"] == "bind" && mount["RW"] == true));
    let id = owned["Id"].as_str().unwrap();

    let statuses = session.control.subscribe();
    assert!(session.control.request_stop());
    let (finished, report) = terminal(&session.control, STOP);
    assert!(finished && matches!(report.cause, ExitCause::Stopped) && matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
    assert!(std::iter::from_fn(|| statuses.try_recv().ok()).any(|state| matches!(state, SessionStatus::Stopping)));
    assert!(!session.control.request_stop());
    let results = report.results_dir.unwrap();
    assert_eq!(fs::read(results.join("fixture-result")).unwrap(), b"hold:approved fixture input\n");
    fs::remove_file(results.join("fixture-result")).unwrap();
    fs::remove_dir(&results).unwrap();
    fixture.assert_removed(&session);
    println!("A3/A6 live Stop: inspected and removed only the owned container {id}");
    results
}

fn check_cancel(fixture: &DockerFixture, profile: &Profile, tools: &GuestTools, project: &Path) {
    let session = run_script(profile, project, &["provider.sh", "selected.txt"],
        vec!["hold".into(), tools.bash.clone(), STARTUP.as_secs().to_string()]);
    assert!(session.control.request_stop());
    let error = session.ready.recv_timeout(STARTUP + STOP).unwrap().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Cancelled, "{error}");
    let (finished, report) = terminal(&session.control, STOP);
    assert!(matches!(report.cause, ExitCause::Stopped), "{report:?}");
    if finished {
        assert!(matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
        fixture.assert_removed(&session);
    } else {
        assert!(matches!(report.cleanup, Cleanup::Unconfirmed), "{report:?}");
        println!("A3 early cancellation: readiness withheld, ownership unresolved for {}", session.control.id());
    }
    println!("A3 live: early cancellation did not publish Ready");
}

fn compile_and_debug(fixture: &DockerFixture, profile: &Profile, bash: &str, clang: &str, project: &Path) {
    fs::write(project.join("provider_debug.c"), SOURCE).unwrap();
    let compile = run_script(profile, project, &["provider.sh", "provider_debug.c"],
        vec!["compile".into(), bash.into(), clang.into()]);
    let Ready::Run(RunReady { output: Some(output), .. }) = ready(&compile) else { panic!("Expected guest clang output") };
    let stdout = read_pipe(output.stdout);
    let stderr = read_pipe(output.stderr);
    let (finished, report) = terminal(&compile.control, STARTUP + STOP);
    let stdout = stdout.recv_timeout(STOP).unwrap().unwrap();
    let stderr = stderr.recv_timeout(STOP).unwrap().unwrap();
    assert!(finished && matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
    assert_eq!(report.exit_code, Some(0), "{report:?}\nclang stdout: {}\nclang stderr: {}",
        String::from_utf8_lossy(&stdout), String::from_utf8_lossy(&stderr));
    let results = report.results_dir.unwrap();
    let elf = results.join("provider_debug");
    fs::copy(&elf, project.join("provider_debug")).unwrap();
    fs::remove_file(elf).unwrap();
    fs::remove_dir(results).unwrap();
    fixture.assert_removed(&compile);

    let session = OwnedSession(prepare(profile, LaunchRequest {
        kind: LaunchKind::Debug, gui: false, root: project.to_owned(),
        files: vec!["provider_debug".into(), "provider_debug.c".into()],
        target: Target::Program { path: "provider_debug".into() }, cwd: PathBuf::new(), args: Vec::new(),
    }).unwrap().approve().start().unwrap());
    let Ready::Debug(debug) = ready(&session) else { panic!("Expected actual guest DAP pipes and paths") };
    fixture.inspect(&session);
    let outcome = dap::verify(debug, &project.join("provider_debug.c"));
    if outcome.is_err() {
        session.control.request_stop();
    }
    let (finished, report) = terminal(&session.control, STOP);
    assert!(finished && matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
    fixture.assert_removed(&session);
    if let Some(path) = report.results_dir {
        fs::remove_dir(path).unwrap();
    }
    outcome.unwrap_or_else(|error| panic!("A7 blocked with the approved isolation policy: {error}"));
    println!("A7 live: own ELF reached an approved staged source breakpoint and disconnected");
}
