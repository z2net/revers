#![cfg(windows)]

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use revers_environments::{
    BackendKind, Capabilities, Cleanup, EnvironmentError, ErrorKind, ExitCause, ExitReport, LaunchKind, LaunchPolicy,
    LaunchRequest, PreparedLaunch, Profile, ProfileConfig, ProfileReview, ProfileSource, Reader, Ready, RunReady,
    Session, SessionControl, SessionStatus, Target, WINDOWS_PSE_POLICY, prepare, probe,
};

type PipeResult = Receiver<io::Result<Vec<u8>>>;

struct Fixture {
    root: tempfile::TempDir,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::Builder::new().prefix("revers-pse-acceptance-").tempdir().unwrap();
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        fs::create_dir(project.join("work")).unwrap();
        fs::write(project.join("work").join("selected.txt"), b"selected bytes").unwrap();
        fs::write(root.path().join("sentinel.txt"), b"synthetic outside input").unwrap();
        let executable = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
            .join("target").join("revers-windows-pse-fixture.exe");
        fs::copy(executable, project.join("fixture.exe")).expect("Stage the locally compiled console fixture");
        Self { root, project }
    }

    fn prepare(&self, profile: &Profile, args: Vec<String>) -> PreparedLaunch {
        let request = LaunchRequest {
            kind: LaunchKind::Run,
            gui: false,
            root: self.project.clone(),
            files: vec!["fixture.exe".into(), "work/selected.txt".into()],
            target: Target::Program { path: "fixture.exe".into() },
            cwd: "work".into(),
            args,
        };
        prepare(profile, request).expect("Prepare the approved console snapshot")
    }
}

#[test]
#[ignore = "opt-in Windows PSE runtime acceptance with a locally compiled fixture"]
fn windows_pse_acceptance() {
    assert!(env::var_os("REVERS_PSE_TEST_HOST_SENTINEL").is_some(), "Set the synthetic host sentinel for this test process");
    let policy = WINDOWS_PSE_POLICY;
    let review = ProfileReview::windows_pse(policy).expect("Construct the bundled profile without probing");
    assert_eq!(review.summary().backend, BackendKind::WindowsPse);
    assert!(matches!(review.summary().source,
        ProfileSource::WindowsPse { sdk_version: "1.3.0", routing_disabled: true }));
    let external = r#"{
        "schema":1,"name":"wInDoWs PsE","isolation":"strict_offline",
        "policy":{"startup_timeout_ms":1,"stop_timeout_ms":1,"bridge_max_frame_bytes":1},
        "backend":{"kind":"bridge","executable":"fixture.exe","protocol":1,"target_id":"synthetic","guest":"windows"}
    }"#;
    assert_eq!(ProfileReview::new(ProfileConfig::from_json(external).unwrap()).unwrap_err().kind, ErrorKind::InvalidProfile);
    let profile = review.trust().expect("Trust the bundled in-process provider");
    let restored = ProfileReview::windows_pse(policy).unwrap().restore(profile.trust_stamp()).unwrap();
    let capabilities = probe(&restored).unwrap_or_else(|error| panic!("V2 host probe rejected the local PSE: {error}"));
    assert_eq!(capabilities, Capabilities { run: true, run_gui: false, dap_stdio: false, dap_gui: false });
    println!("V2: built-in provenance, restored policy, and native console-only host probe");

    let fixture = Fixture::new();
    check_io(&fixture, &restored, policy);
    check_stop(&fixture, &restored, policy);
    check_cancel(&fixture, &restored, policy);
    check_timeout(&fixture, policy);
}

fn check_io(fixture: &Fixture, profile: &Profile, policy: LaunchPolicy) {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
    let peer = listener.local_addr().unwrap();
    let baseline = TcpStream::connect(peer).unwrap();
    let (observed, _) = listener.accept().unwrap();
    drop((baseline, observed));
    listener.set_nonblocking(true).unwrap();
    let sentinel = fixture.root.path().join("sentinel.txt");
    let outside = fixture.root.path().join("outside.txt");
    let args = vec![
        "io".into(), peer.to_string(), outside.to_str().unwrap().into(), sentinel.to_str().unwrap().into(),
        policy.startup_timeout.as_millis().to_string(), "гость 🧪".into(), "say \"x\" \\".into(), "".into(),
    ];
    let session = fixture.prepare(profile, args).approve().start().expect("Start the owned I/O fixture");
    let RunReady { stdin, output } = ready(&session, policy);
    let streams = output.expect("Expected separate console output");
    let stdout = read_pipe(streams.stdout);
    let stderr = read_pipe(streams.stderr);
    let mut stdin = stdin.expect("Expected the fixture stdin pipe");
    stdin.write_all(&[0, 0x80, 0xff]).unwrap();
    drop(stdin);
    let report = finished(&session.control, policy.startup_timeout + policy.stop_timeout);
    let stdout = stdout.recv_timeout(policy.stop_timeout).unwrap().unwrap();
    let stderr = stderr.recv_timeout(policy.stop_timeout).unwrap().unwrap();
    assert!(matches!(report.cause, ExitCause::Exited), "{report:?}");
    assert_eq!(report.exit_code, Some(37), "{report:?}\nFixture stderr: {}", String::from_utf8_lossy(&stderr));
    assert_eq!(stdout, b"stdout\x00\xff");
    assert_eq!(stderr, b"stderr\x00\xfe");
    assert_eq!(listener.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(fs::read(sentinel).unwrap(), b"synthetic outside input");
    assert!(!outside.exists());
    assert_eq!(fs::read(fixture.project.join("work/selected.txt")).unwrap(), b"selected bytes");
    let results = report.results_dir.expect("Expected the session's results directory");
    assert_eq!(fs::read(results.join("result.txt")).unwrap(), b"result marker");
    fs::remove_file(results.join("result.txt")).unwrap();
    fs::remove_dir(results).unwrap();
    println!("V3–V4: staged cwd, RO input, scoped output/temp, host sentinel, loopback denial, exact argv and pipes, exit 37");
}

fn check_stop(fixture: &Fixture, profile: &Profile, policy: LaunchPolicy) {
    let (selected, selected_eof) = start_tree(fixture, profile, policy);
    let (control, control_eof) = start_tree(fixture, profile, policy);
    assert!(selected.control.request_stop());
    let report = finished(&selected.control, policy.stop_timeout);
    assert!(matches!(report.cause, ExitCause::Stopped), "{report:?}");
    assert!(selected_eof.recv_timeout(policy.stop_timeout).unwrap().unwrap().is_empty());
    assert!(matches!(control.control.status(), SessionStatus::Running));
    assert!(matches!(control_eof.try_recv(), Err(mpsc::TryRecvError::Empty)));
    fs::remove_dir(report.results_dir.unwrap()).unwrap();
    assert!(control.control.request_stop());
    let report = finished(&control.control, policy.stop_timeout);
    assert!(matches!(report.cause, ExitCause::Stopped), "{report:?}");
    assert!(control_eof.recv_timeout(policy.stop_timeout).unwrap().unwrap().is_empty());
    fs::remove_dir(report.results_dir.unwrap()).unwrap();
    println!("V5: stopping one job closes its owned descendant's pipe while another job remains running");
}

fn check_cancel(fixture: &Fixture, profile: &Profile, policy: LaunchPolicy) {
    let session = fixture.prepare(profile, vec!["tree".into()]).approve().start().unwrap();
    assert!(session.control.request_stop());
    let error = session.ready.recv_timeout(policy.startup_timeout + policy.stop_timeout).unwrap().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Cancelled, "{error}");
    let report = finished(&session.control, policy.stop_timeout);
    assert!(matches!(report.cause, ExitCause::Stopped));
    if let Some(results) = report.results_dir {
        fs::remove_dir(results).unwrap();
    }
    println!("V5: early cancellation returns Cancelled without publishing Ready");
}

fn check_timeout(fixture: &Fixture, mut policy: LaunchPolicy) {
    policy.run_timeout = Some(policy.stop_timeout);
    let profile = ProfileReview::windows_pse(policy).unwrap().trust().unwrap();
    let (session, eof) = start_tree(fixture, &profile, policy);
    let report = finished(&session.control, policy.run_timeout.unwrap() + policy.stop_timeout);
    assert!(matches!(report.cause, ExitCause::TimedOut), "{report:?}");
    assert!(eof.recv_timeout(policy.stop_timeout).unwrap().unwrap().is_empty());
    fs::remove_dir(report.results_dir.unwrap()).unwrap();
    println!("V5: configured run deadline times out the owned job and its descendant's pipe closes");
}

fn start_tree(fixture: &Fixture, profile: &Profile, policy: LaunchPolicy) -> (Session, PipeResult) {
    let session = fixture.prepare(profile, vec!["tree".into()]).approve().start().unwrap();
    let RunReady { stdin, output } = ready(&session, policy);
    drop(stdin.expect("Expected the tree fixture stdin"));
    let streams = output.expect("Expected the tree fixture output");
    let stderr = read_pipe(streams.stderr);
    let (send_marker, marker) = mpsc::channel();
    let (send_eof, eof) = mpsc::channel();
    thread::spawn(move || {
        let mut stdout = BufReader::new(streams.stdout);
        let mut line = String::new();
        let _ = send_marker.send(stdout.read_line(&mut line).map(|_| line));
        let mut rest = Vec::new();
        let _ = send_eof.send(stdout.read_to_end(&mut rest).map(|_| rest));
    });
    let marker = marker.recv_timeout(policy.startup_timeout).unwrap().unwrap();
    if marker.is_empty() {
        let stderr = stderr.recv_timeout(policy.stop_timeout).unwrap().unwrap();
        panic!("Owned descendant never started: {}", String::from_utf8_lossy(&stderr));
    }
    assert_eq!(marker.trim_end(), "descendant ready");
    (session, eof)
}

fn ready(session: &Session, policy: LaunchPolicy) -> RunReady {
    let ready = session.ready.recv_timeout(policy.startup_timeout + policy.stop_timeout)
        .unwrap_or_else(|error| panic!("Wait for the owned Windows PSE readiness: {error}"))
        .unwrap_or_else(|error: EnvironmentError| panic!("Prepared Windows PSE refused console Run: {error}"));
    let Ready::Run(ready) = ready else { panic!("Expected console Run readiness") };
    ready
}

fn read_pipe(mut pipe: Reader) -> PipeResult {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = send.send(pipe.read_to_end(&mut bytes).map(|_| bytes));
    });
    receive
}

fn finished(control: &SessionControl, limit: Duration) -> ExitReport {
    let deadline = Instant::now() + limit;
    loop {
        match control.status() {
            SessionStatus::Finished(report) => {
                assert!(matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
                return report;
            }
            SessionStatus::Unconfirmed(report) => panic!("Windows PSE cleanup remains unconfirmed: {report:?}"),
            _ => {}
        }
        assert!(Instant::now() < deadline, "Expected the owned fixture to finish before the configured deadline");
        thread::sleep(Duration::from_millis(50));
    }
}
