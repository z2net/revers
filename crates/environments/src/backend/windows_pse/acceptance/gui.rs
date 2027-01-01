use std::io::{BufRead, BufReader};

use super::*;

const FIXTURE: &str = "revers-windows-pse-gui.exe";
const PAINTED: &str = "own window painted";
const CLOSED: &str = "own window closed";

#[test]
#[ignore = "opt-in Windows PSE test of one non-activating owned window"]
fn gui_v7() {
    assert!(std::env::var_os("REVERS_PSE_TEST_HOST_SENTINEL").is_some(), "Set the synthetic host sentinel for this test process");
    let project = tempfile::Builder::new().prefix("revers-pse-gui-").tempdir().unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target").join(FIXTURE);
    fs::copy(fixture, project.path().join(FIXTURE)).expect("Stage the locally compiled GUI fixture");

    let (session, paint, rest, stderr) = start_window(project.path());
    assert_paint(paint, &stderr);
    let policy = WINDOWS_PSE_POLICY;
    let report = finished(&session, policy.startup_timeout + policy.stop_timeout);
    assert!(matches!(report.cause, ExitCause::Exited), "{report:?}");
    assert_eq!(report.exit_code, Some(0), "{report:?}");
    assert_eq!(rest.recv_timeout(policy.stop_timeout).unwrap().unwrap().trim_end(), CLOSED);
    fs::remove_dir(report.results_dir.unwrap()).unwrap();

    let (session, paint, rest, stderr) = start_window(project.path());
    assert_paint(paint, &stderr);
    assert!(session.control.request_stop());
    let report = finished(&session, policy.stop_timeout);
    assert!(matches!(report.cause, ExitCause::Stopped), "{report:?}");
    assert!(rest.recv_timeout(policy.stop_timeout).unwrap().unwrap().is_empty());
    fs::remove_dir(report.results_dir.unwrap()).unwrap();
    println!("V7 fixture: own non-activating window painted, closed by its timer and stopped through SessionControl");
}

type WindowPipes = (Session, Receiver<io::Result<String>>, Receiver<io::Result<String>>, Receiver<io::Result<Vec<u8>>>);

fn start_window(project: &Path) -> WindowPipes {
    let session = start_fixture(FixtureMode::Gui, LaunchRequest {
        kind: LaunchKind::Run,
        gui: true,
        root: project.to_owned(),
        files: vec![FIXTURE.into()],
        target: Target::Program { path: FIXTURE.into() },
        cwd: PathBuf::new(),
        args: vec![WINDOWS_PSE_POLICY.startup_timeout.as_millis().to_string()],
    });
    let Ready::Run(RunReady { stdin, output }) = receive_ready(&session) else { panic!("Expected GUI fixture readiness") };
    drop(stdin.expect("Fixture stdin"));
    let output = output.expect("Fixture stdout and stderr");
    let stderr = read_pipe(output.stderr);
    let (send_marker, marker) = mpsc::channel();
    let (send_rest, rest) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(output.stdout);
        let mut first = String::new();
        let _ = send_marker.send(reader.read_line(&mut first).map(|_| first));
        let mut remaining = String::new();
        let _ = send_rest.send(reader.read_to_string(&mut remaining).map(|_| remaining));
    });
    (session, marker, rest, stderr)
}

fn assert_paint(marker: Receiver<io::Result<String>>, stderr: &Receiver<io::Result<Vec<u8>>>) {
    let result = marker.recv_timeout(WINDOWS_PSE_POLICY.startup_timeout).unwrap().unwrap();
    if result.trim_end() != PAINTED {
        let bytes = stderr.recv_timeout(WINDOWS_PSE_POLICY.stop_timeout).ok().and_then(Result::ok).unwrap_or_default();
        panic!("Own GUI fixture did not paint: {result:?}\nFixture stderr: {}", String::from_utf8_lossy(&bytes));
    }
}
