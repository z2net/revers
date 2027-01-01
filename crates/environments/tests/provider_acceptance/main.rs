#[cfg(windows)]
mod bridge;
#[cfg(windows)]
mod dap;
#[cfg(windows)]
mod docker;
#[cfg(windows)]
mod profiles;

#[cfg(windows)]
use std::io::{self, Read};
#[cfg(windows)]
use std::sync::mpsc::{self, Receiver};
#[cfg(windows)]
use std::time::{Duration, Instant};
#[cfg(windows)]
use std::{path::Path, thread};

#[cfg(windows)]
use revers_environments::{ExitReport, Ready, Reader, Session, SessionControl, SessionStatus};

#[cfg(windows)]
const STARTUP: Duration = Duration::from_secs(30);
#[cfg(windows)]
const STOP: Duration = Duration::from_secs(30);
#[cfg(windows)]
const OBSERVE: Duration = Duration::from_millis(50);

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        println!("Provider acceptance skipped. Select an explicit fixture mode to run it.");
        return;
    }

    #[cfg(windows)]
    match args.as_slice() {
        [mode] if mode == "--profiles" => {
            require_owned_temp();
            return profiles::verify();
        }
        [mode] if mode == "--bridge" => {
            require_owned_temp();
            return bridge::verify();
        }
        [mode, cli, endpoint, image] if mode == "--docker" => {
            require_owned_temp();
            return docker::verify(Path::new(cli), endpoint.to_str().unwrap(), image.to_str().unwrap());
        }
        [mode, operation] if mode == "--revers-environment-stdio" => {
            return bridge::serve(operation.to_str().unwrap());
        }
        _ => {}
    }

    panic!("Expected an explicit supported provider acceptance mode");
}

#[cfg(windows)]
fn require_owned_temp() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = crate_dir.parent().and_then(Path::parent).unwrap().join("target");
    let target = std::fs::canonicalize(target).expect("Expected the existing Revers target directory");
    let temp = std::fs::canonicalize(std::env::temp_dir()).expect("Expected the fixture temporary directory");
    assert!(temp.starts_with(target), "Provider acceptance TEMP/TMP must be inside the Revers target directory");
}

#[cfg(windows)]
fn ready(session: &Session) -> Ready {
    session.ready.recv_timeout(STARTUP + STOP).expect("Wait for provider fixture readiness")
        .unwrap_or_else(|error| panic!("Provider fixture did not become ready: {error}"))
}

#[cfg(windows)]
fn terminal(control: &SessionControl, limit: Duration) -> (bool, ExitReport) {
    let deadline = Instant::now() + limit;
    loop {
        match control.status() {
            SessionStatus::Finished(report) => return (true, report),
            SessionStatus::Unconfirmed(report) => return (false, report),
            state if Instant::now() >= deadline => panic!("Fixture did not reach a terminal state: {state:?}"),
            _ => thread::sleep(OBSERVE),
        }
    }
}

#[cfg(windows)]
fn read_pipe(mut pipe: Reader) -> Receiver<io::Result<Vec<u8>>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = send.send(pipe.read_to_end(&mut bytes).map(|_| bytes));
    });
    receive
}
