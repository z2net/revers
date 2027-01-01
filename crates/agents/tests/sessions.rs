use revers_agents::{Connection, Event, Limits, Profile, SessionState};
use std::path::Path;
use std::time::Duration;

const FIXTURE: &str = include_str!("fixtures/acp.bash");

fn profile(root: &Path, name: &str, bash_access: bool, foreign: &str) -> Profile {
    let bash = revers_bash::resolve_with(None).expect("F6/F7/F9 fixture needs the workspace's GNU Bash");
    let mut env = std::collections::BTreeMap::from([("BASH_ENV".into(), "".into()), ("ENV".into(), "".into())]);
    if let Some(path) = bash.bundled_child_path(None).expect("Build the fixture's packaged GNU PATH") {
        env.insert("PATH".into(), path.into_string().expect("The fixture's packaged PATH must be Unicode"));
    }
    let log = root.join(format!("{name}.log"));
    // Both packaged and Unix Bash can open the fixture's log relative to its process working directory.
    Profile {
        name: name.into(),
        executable: bash.path,
        args: vec!["--noprofile".into(), "--norc".into(), "-c".into(), FIXTURE.into(), name.into(),
            log.file_name().unwrap().to_string_lossy().into_owned(), foreign.into()],
        env,
        terminal: bash_access,
        limits: Limits::default(),
    }
}

async fn next(connection: &Connection, predicate: impl Fn(&Event) -> bool) -> Event {
    let events = connection.events();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let event = events.recv().await.expect("ACP event stream ended");
            if predicate(&event) {
                return event;
            }
            assert!(!matches!(event, Event::State(SessionState::Failed(_) | SessionState::Unknown(_))),
                "Unexpected terminal state: {event:?}");
        }
    }).await.expect("Timed out waiting for fixture event")
}

async fn ready(connection: &Connection) {
    next(connection, |event| matches!(event, Event::State(SessionState::Ready))).await;
}

async fn text(connection: &Connection, expected: &str) {
    next(connection, |event| matches!(event, Event::Update(update) if update["content"]["text"] == expected)).await;
}

#[tokio::test]
async fn f6_independent_profiles_and_non_acp_program() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let left = Connection::open(profile(root, "first", false, ""), root.into(), None).unwrap();
    let right = Connection::open(profile(root, "second", false, ""), root.into(), None).unwrap();
    tokio::join!(ready(&left), ready(&right));
    left.prompt("hello first".into()).unwrap();
    right.prompt("hello second".into()).unwrap();
    tokio::join!(text(&left, "first"), text(&right, "second"));
    tokio::join!(ready(&left), ready(&right));
    left.configure("mode".into(), serde_json::json!("edit")).unwrap();
    next(&left, |event| matches!(event, Event::Update(update)
        if update["configOptions"][0]["currentValue"] == "edit")).await;
    left.close().unwrap();
    next(&left, |event| matches!(event, Event::State(SessionState::Closed))).await;
    let restored = Connection::open(profile(root, "first", false, ""), root.into(), Some("shared".into())).unwrap();
    text(&restored, "replay").await;
    ready(&restored).await;
    let no_replay = Connection::open(profile(root, "no-load", false, ""), root.into(), Some("shared".into())).unwrap();
    next(&no_replay, |event| matches!(event, Event::State(SessionState::Failed(message))
        if message.contains("does not support session/load"))).await;
    assert!(!std::fs::read_to_string(root.join("no-load.log")).unwrap().contains("session/load"));
    for name in ["cli", "unsupported"] {
        let invalid = Connection::open(profile(root, name, false, ""), root.into(), None).unwrap();
        next(&invalid, |event| matches!(event, Event::State(SessionState::Failed(_)))).await;
        let log = std::fs::read_to_string(root.join(format!("{name}.log"))).unwrap();
        assert!(log.contains("initialize"));
        assert!(!log.contains("session/new") && !log.contains("session/prompt"));
    }
}

#[tokio::test]
async fn authentication_waits_for_an_explicit_advertised_non_terminal_method() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let connection = Connection::open(profile(root, "auth", false, ""), root.into(), None).unwrap();
    next(&connection, |event| matches!(event, Event::Authenticate(methods) if methods.len() == 2)).await;
    next(&connection, |event| matches!(event, Event::State(SessionState::AuthenticationRequired))).await;
    connection.authenticate("shell".into()).unwrap();
    next(&connection, |event| matches!(event, Event::Error(_))).await;
    connection.authenticate("api".into()).unwrap();
    ready(&connection).await;
    let log = std::fs::read_to_string(root.join("auth.log")).unwrap();
    assert_eq!(log.matches(r#""method":"authenticate""#).count(), 1);
    assert!(log.contains(r#""methodId":"api""#));
    assert!(!log.contains(r#""methodId":"shell""#));
}

#[tokio::test]
async fn f7_cancel_open_permission_and_disconnect_without_replay() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let connection = Connection::open(profile(root, "cancel", false, ""), root.into(), None).unwrap();
    ready(&connection).await;
    connection.prompt("decide".into()).unwrap();
    let Event::Permission { token, .. } = next(&connection, |event| matches!(event, Event::Permission { .. })).await
    else { unreachable!() };
    connection.cancel().unwrap();
    next(&connection, |event| matches!(event, Event::DecisionClosed(closed) if *closed == token)).await;
    connection.decide(token, Some("allow".into())).unwrap();
    text(&connection, "late").await;
    next(&connection, |event| matches!(event, Event::Finished(reason) if reason == "cancelled")).await;
    ready(&connection).await;
    connection.prompt("disconnect".into()).unwrap();
    let Event::Permission { token, .. } = next(&connection, |event| matches!(event, Event::Permission { .. })).await
    else { unreachable!() };
    next(&connection, |event| matches!(event, Event::State(SessionState::Unknown(_)))).await;
    assert!(connection.decide(token, Some("allow".into())).is_err());
    let log = std::fs::read_to_string(root.join("cancel.log")).unwrap();
    assert_eq!(log.matches("session/cancel").count(), 1);
    assert_eq!(log.matches(r#""outcome":"cancelled""#).count(), 1);
    assert_eq!(log.matches(r#""method":"session/prompt""#).count(), 2);
    assert!(!log.contains(r#""optionId":"allow""#));
}

#[tokio::test]
async fn f9_approval_output_kill_release_and_foreign_session() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let connection = Connection::open(profile(root, "bash", true, ""), root.into(), None).unwrap();
    ready(&connection).await;
    connection.prompt("task".into()).unwrap();
    let Event::BashPermission { token, offer } =
        next(&connection, |event| matches!(event, Event::BashPermission { .. })).await else { unreachable!() };
    assert_eq!(offer.script, "printf 路ab; sleep 60");
    assert_eq!(offer.cwd, root.canonicalize().unwrap());
    assert_eq!(offer.output_limit, 3);
    connection.decide(token, Some("run".into())).unwrap();
    let Event::TerminalOutput { id, .. } = next(&connection, |event| {
        matches!(event, Event::TerminalOutput { output, .. } if output["output"] == "ab" && output["truncated"] == true)
    }).await else { unreachable!() };
    let foreign = Connection::open(profile(root, "second", true, &id), root.into(), None).unwrap();
    ready(&foreign).await;
    foreign.prompt("foreign".into()).unwrap();
    text(&foreign, "foreign-denied").await;
    let Event::Permission { token, .. } =
        next(&connection, |event| matches!(event, Event::Permission { .. })).await else { unreachable!() };
    connection.decide(token, Some("allow".into())).unwrap();
    next(&connection, |event| matches!(event, Event::TerminalOutput { output, .. }
        if output["output"] == "ab" && output["exitStatus"].is_object())).await;
    text(&connection, "released").await;
    ready(&connection).await;
    connection.prompt("task".into()).unwrap();
    let Event::BashPermission { token, .. } =
        next(&connection, |event| matches!(event, Event::BashPermission { .. })).await else { unreachable!() };
    connection.decide(token, None).unwrap();
    text(&connection, "denied").await;
    let log = std::fs::read_to_string(root.join("bash.log")).unwrap();
    assert_eq!(log.matches(r#""terminalId":"#).count(), 1);
    assert!(log.contains("Bash execution declined"));
}

#[tokio::test]
async fn oversized_frame_reports_unknown_after_prompt() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let mut profile = profile(root, "budget", false, "");
    profile.limits.frame_bytes = 512;
    let connection = Connection::open(profile, root.into(), None).unwrap();
    ready(&connection).await;
    connection.prompt("too-large".into()).unwrap();
    next(&connection, |event| matches!(event, Event::State(SessionState::Unknown(error))
        if error.contains("512 byte limit"))).await;
}
