use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{fs, thread};

use crate::{
    Cleanup, ExitCause, ExitReport, LaunchKind, LaunchRequest, ProfileReview, Reader, Ready, RunReady, Session, SessionStatus,
    Target, WINDOWS_PSE_POLICY, prepare,
};

use super::{FixtureMode, OBSERVE_INTERVAL, fixture_mode::FixtureRuntime};

mod dap;
mod gui;

const BASH: &str = r"C:\Program Files\Git\usr\bin\bash.exe";
const MSYS: &str = r"C:\Program Files\Git\usr\bin\msys-2.0.dll";
const SCRIPT: &[u8] = br#"[[ ${BASH_ENV+x}${ENV+x}${USERPROFILE+x}${REVERS_PSE_TEST_HOST_SENTINEL+x} == '' ]] || exit 71
[[ $HOME == */control/temp ]] || exit 71
[[ $# == 1 && $1 == 'fixture argument' ]] || exit 72
IFS= read -r input < "$REVERS_INPUT/selected.txt" || exit 73
[[ $input == 'selected input' ]] || exit 74
printf '%s\n' "$input" > "$REVERS_OUTPUT/bash-result.txt" || exit 75
printf 'guest Bash %s\n' "$BASH_VERSION"
exit 19
"#;

#[test]
#[ignore = "opt-in Windows PSE GNU Bash compatibility"]
fn bash_v8() {
    assert!(std::env::var_os("REVERS_PSE_TEST_HOST_SENTINEL").is_some(), "Set the synthetic host sentinel for this test process");
    let runtime = FixtureRuntime::review(Path::new(BASH), &[Path::new(MSYS)]).expect("Review the approved Bash and MSYS DLL");
    let project = tempfile::Builder::new().prefix("revers-pse-bash-").tempdir().unwrap();
    fs::write(project.path().join("fixture.sh"), SCRIPT).unwrap();
    fs::write(project.path().join("selected.txt"), b"selected input\n").unwrap();

    let (version, version_output) = run_bash(project.path(), FixtureMode::Bash { runtime: runtime.clone(), version: true });
    assert_eq!(version.exit_code, Some(0), "{version:?}");
    let version_line = version_output.lines().next().expect("GNU Bash version line");
    assert!(version_line.starts_with("GNU bash, version "), "{version_line}");
    println!("V8 native version: {version_line}");
    fs::remove_dir(version.results_dir.unwrap()).unwrap();

    let (script, output) = run_bash(project.path(), FixtureMode::Bash { runtime, version: false });
    assert_eq!(script.exit_code, Some(19), "{script:?}");
    assert!(output.starts_with("guest Bash "), "{output}");
    let result = script.results_dir.unwrap();
    assert_eq!(fs::read(result.join("bash-result.txt")).unwrap(), b"selected input\n");
    fs::remove_file(result.join("bash-result.txt")).unwrap();
    fs::remove_dir(result).unwrap();
    println!("V8: Bash ran the staged script, checked one argument and clean environment, and returned exit 19");
}

fn run_bash(project: &Path, mode: FixtureMode) -> (ExitReport, String) {
    let session = start_fixture(mode, LaunchRequest {
        kind: LaunchKind::Run,
        gui: false,
        root: project.to_owned(),
        files: vec!["fixture.sh".into(), "selected.txt".into()],
        target: Target::BashScript { path: "fixture.sh".into() },
        cwd: PathBuf::new(),
        args: vec!["fixture argument".into()],
    });
    let Ready::Run(RunReady { stdin, output }) = receive_ready(&session) else { panic!("Expected Bash Run readiness") };
    drop(stdin.expect("Fixture stdin"));
    let output = output.expect("Fixture stdout and stderr");
    let stdout = read_pipe(output.stdout);
    let stderr = read_pipe(output.stderr);
    let report = finished(&session, WINDOWS_PSE_POLICY.stop_timeout);
    let stdout = stdout.recv_timeout(WINDOWS_PSE_POLICY.stop_timeout).unwrap().unwrap();
    let stderr = stderr.recv_timeout(WINDOWS_PSE_POLICY.stop_timeout).unwrap().unwrap();
    assert!(matches!(report.cause, ExitCause::Exited), "{report:?}");
    assert!(stderr.is_empty(), "Bash stderr: {}", String::from_utf8_lossy(&stderr));
    (report, String::from_utf8(stdout).unwrap())
}

fn start_fixture(mode: FixtureMode, request: LaunchRequest) -> Session {
    let profile = ProfileReview::for_windows_pse_fixture(WINDOWS_PSE_POLICY, mode).unwrap();
    prepare(&profile, request).expect("Prepare the approved PSE fixture inputs").approve()
        .start().expect("Start the approved Windows PSE fixture")
}

fn receive_ready(session: &Session) -> Ready {
    let policy = WINDOWS_PSE_POLICY;
    session.ready.recv_timeout(policy.startup_timeout + policy.stop_timeout).expect("Wait for PSE fixture readiness")
        .unwrap_or_else(|error| panic!("PSE fixture refused at startup: {error}"))
}

fn read_pipe(mut pipe: Reader) -> Receiver<io::Result<Vec<u8>>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = send.send(pipe.read_to_end(&mut bytes).map(|_| bytes));
    });
    receive
}

fn finished(session: &Session, timeout: Duration) -> ExitReport {
    let deadline = Instant::now() + timeout;
    loop {
        match session.control.status() {
            SessionStatus::Finished(report) => {
                assert!(matches!(report.cleanup, Cleanup::Confirmed), "{report:?}");
                return report;
            }
            SessionStatus::Unconfirmed(report) => panic!("Fixture cleanup remains unconfirmed: {report:?}"),
            _ if Instant::now() < deadline => thread::sleep(OBSERVE_INTERVAL),
            _ => panic!("The PSE fixture did not finish within {timeout:?}"),
        }
    }
}
