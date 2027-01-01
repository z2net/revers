use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use gpui_kit::base::Root;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use revers_environments::{Cleanup, ExitCause, SessionControl, SessionStatus, WINDOWS_PSE_POLICY};
use serde_json::{Value, json};

use crate::settings::load_at;
use crate::workspace::{Workspace, tests::{click, frame, run_panel}};

fn mount(root: &Path, settings: &Path, cx: &mut TestAppContext) -> VisualTestContext {
    mount_workspace(root, settings, cx).1
}

fn mount_workspace(root: &Path, settings: &Path, cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
    let settings = load_at(settings.to_owned());
    let mut entity = None;
    let handle = cx.add_window(|window, cx| {
        let workspace = cx.new(|cx| Workspace::with_settings(root.to_owned(), settings, window, cx));
        entity = Some(workspace.clone());
        Root::new(workspace, window, cx)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(900.), px(750.)));
    frame(&mut visual);
    (entity.unwrap(), visual)
}

fn wait(visual: &mut VisualTestContext, message: &str, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        frame(visual);
        if ready(visual) {
            return;
        }
        assert!(Instant::now() < deadline, "Timed out waiting for {message}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn environments(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("secondary-shift-x");
    frame(visual);
    click(visual, "Environments");
    assert!(visual.update(|window, _| window.find("check-windows-pse").visible()));
}

fn displays(visual: &mut VisualTestContext, text: &str) -> bool {
    visual.update(|window, _| window.elements().iter().any(|element| {
        element.value() == Some(text) && element.visible()
    }))
}

fn enable_and_select(visual: &mut VisualTestContext) {
    click(visual, "enable-windows-pse");
    click(visual, "confirm-environment-review");
    wait(visual, "saved Windows PSE opt-in", |visual| visual.update(|window, _| {
        window.try_find("disable-windows-pse").is_some()
    }));
    click(visual, "Run destination");
    let point = visual.update(|window, _| window.within("popup-menu").find_by_label("Windows PSE").bounds().center());
    visual.simulate_click(point, Modifiers::none());
    wait(visual, "saved Run destination", |visual| visual.update(|window, _| {
        window.find("Run destination").label() == Some("Windows PSE")
    }));
}

fn show_run(visual: &mut VisualTestContext) {
    click(visual, "workspace-page-back");
    visual.simulate_keystrokes("secondary-shift-p");
    frame(visual);
    visual.simulate_input("show run output");
    visual.simulate_keystrokes("enter");
    frame(visual);
}

fn choose_program(visual: &mut VisualTestContext, program: &Path, cx: &mut TestAppContext) {
    click(visual, "choose-run-program");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![program.to_owned()]));
    frame(visual);
}

#[gpui_kit::test]
fn windows_pse_opt_in_keeps_the_selected_run_when_disabled(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let source = root.path().join("unsupported.txt");
    fs::write(&source, "owned fixture\n").unwrap();
    cx.update(crate::init);
    cx.background_executor.allow_parking();
    let mut visual = mount(root.path(), &path, cx);
    environments(&mut visual);
    assert!(displays(&mut visual, "Not checked"));
    click(&mut visual, "enable-windows-pse");
    click(&mut visual, "cancel-environment-review");
    assert!(!path.exists());
    click(&mut visual, "enable-windows-pse");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.try_find("confirm-environment-review").is_none()));
    assert!(!path.exists());
    enable_and_select(&mut visual);

    let settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(settings.pointer("/environments/run/kind").unwrap(), "windows_pse");
    assert_eq!(settings.pointer("/environments/debug/kind").unwrap(), "local");
    assert!(settings.pointer("/environments/windows_pse").is_some());

    let mut visual = mount(root.path(), &path, cx);
    environments(&mut visual);
    assert!(visual.update(|window, _| window.find("Run destination").label() == Some("Windows PSE")));
    assert!(displays(&mut visual, "Not checked"));
    click(&mut visual, "Debug destination");
    assert!(visual.update(|window, _| window.within("popup-menu").try_find_by_label("Windows PSE").is_none()));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    show_run(&mut visual);

    choose_program(&mut visual, &source, cx);
    click(&mut visual, "review-isolated-run");
    wait(&mut visual, "unsupported program refusal", |visual| visual.update(|window, _| {
        window.try_find("run-review-error").is_some() && window.try_find("approve-isolated-run").is_none()
    }));
    click(&mut visual, "cancel-run-review");
    click(&mut visual, "bottom-dock");
    environments(&mut visual);
    click(&mut visual, "disable-windows-pse");
    wait(&mut visual, "disabled Windows PSE destination", |visual| visual.update(|window, _| {
        window.find("Run destination").label() == Some("Windows PSE (Unavailable)")
    }));
    show_run(&mut visual);
    assert!(displays(&mut visual, "Run destination: Windows PSE · Windows PSE is disabled in Extensions → Environments."));
    assert!(visual.update(|window, _| window.try_find("choose-run-program").is_none()));
    let settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(settings.pointer("/environments/run/kind").unwrap(), "windows_pse");
    assert!(settings.pointer("/environments/windows_pse").is_none());
}

#[gpui_kit::test]
#[ignore = "requires a PSE-capable Windows host and REVERS_TEST_WINDOWS_PSE_EXE pointing to the owned Win32 fixture"]
fn windows_pse_checks_availability_and_cancels_the_real_review(cx: &mut TestAppContext) {
    let fixture = PathBuf::from(std::env::var_os("REVERS_TEST_WINDOWS_PSE_EXE").unwrap());
    assert!(fixture.is_absolute());
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let program = root.path().join("owned fixture.exe");
    fs::copy(fixture, &program).unwrap();
    cx.update(crate::init);
    cx.background_executor.allow_parking();
    let mut visual = mount(root.path(), &path, cx);
    environments(&mut visual);
    click(&mut visual, "check-windows-pse");
    wait(&mut visual, "Windows PSE host capability", |visual| {
        assert!(visual.update(|window, _| window.try_find("windows-pse-availability-error").is_none()),
            "Native PSE host check refused");
        displays(visual, "Available for console Run")
    });
    assert!(!path.exists());
    enable_and_select(&mut visual);
    show_run(&mut visual);
    choose_program(&mut visual, &program, cx);
    click(&mut visual, "review-isolated-run");
    wait(&mut visual, "Windows PSE launch preview", |visual| visual.update(|window, _| {
        assert!(window.try_find("run-review-error").is_none(), "Native PSE preparation refused");
        window.try_find("approve-isolated-run").is_some()
    }));
    click(&mut visual, "cancel-run-review");
    assert!(visual.update(|window, _| {
        window.try_find("approve-isolated-run").is_none() && window.try_find("stop-script").is_none()
            && window.find("choose-run-program").visible()
    }));
    let settings: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(settings.pointer("/environments/run/kind").unwrap(), "windows_pse");
    assert_eq!(settings.pointer("/environments/debug/kind").unwrap(), "local");
}

#[gpui_kit::test]
#[ignore = "requires REVERS_TEST_WINDOWS_PSE_EXE pointing to the rebuilt owned canary fixture"]
fn installed_environment_import_is_passive_and_changed_trust_blocks_run(cx: &mut TestAppContext) {
    const PROFILE: &str = "Owned bridge fixture";

    let fixture = PathBuf::from(std::env::var_os("REVERS_TEST_WINDOWS_PSE_EXE").unwrap());
    assert!(fixture.is_absolute());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("project");
    let provider_folder = folder.path().join("provider");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&provider_folder).unwrap();
    let provider = provider_folder.join("profile-import-canary.exe");
    fs::copy(fixture, &provider).unwrap();
    fs::write(provider.with_extension("canary"), b"owned test fixture").unwrap();
    let marker = provider.with_extension("started");
    assert!(Command::new(&provider).current_dir(&provider_folder).status().unwrap().success());
    assert_eq!(fs::read(&marker).unwrap(), b"profile canary started");
    fs::remove_file(&marker).unwrap();

    let path = folder.path().join("settings.json");
    let declaration = folder.path().join("external-profile.json");
    let format = json!({
        "schema": 1,
        "name": PROFILE,
        "isolation": "strict_offline",
        "policy": {"startup_timeout_ms": 30_000, "stop_timeout_ms": 30_000, "bridge_max_frame_bytes": 1},
        "backend": {"kind": "bridge", "executable": provider, "protocol": 1, "target_id": "fixture", "guest": "windows"},
    });
    let original = serde_json::to_vec_pretty(&format).unwrap();
    fs::write(&declaration, &original).unwrap();
    cx.update(crate::init);
    cx.background_executor.allow_parking();
    let mut visual = mount(&root, &path, cx);
    environments(&mut visual);

    for action in ["cancel-environment-review", "confirm-environment-review"] {
        click(&mut visual, "add-environment-profile");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![declaration.clone()]));
        wait(&mut visual, "external profile review", |visual| visual.update(|window, _| {
            window.try_find("confirm-environment-review").is_some()
        }));
        assert!(!marker.exists());
        assert!(!path.exists());
        click(&mut visual, action);
    }
    let entry = gpui_kit::SharedString::from(format!("review-environment-profile-{PROFILE}"));
    wait(&mut visual, "saved external profile", |visual| visual.update(|window, _| {
        window.try_find(entry.clone()).is_some()
    }));
    click(&mut visual, "Run destination");
    let point = visual.update(|window, _| window.within("popup-menu").find_by_label(PROFILE).bounds().center());
    visual.simulate_click(point, Modifiers::none());
    wait(&mut visual, "saved external Run destination", |visual| visual.update(|window, _| {
        window.find("Run destination").label() == Some(PROFILE)
    }));
    let saved = fs::read(&path).unwrap();
    let settings: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(settings.pointer("/environments/run/name").unwrap(), PROFILE);
    assert_eq!(settings.pointer("/environments/debug/kind").unwrap(), "local");

    let mut restored = mount(&root, &path, cx);
    environments(&mut restored);
    show_run(&mut restored);
    wait(&mut restored, "passively restored profile", |visual| displays(visual, "Run destination: Isolated · Owned bridge fixture"));
    assert!(!marker.exists());

    let mut changed = fs::read(&provider).unwrap();
    changed.extend_from_slice(b"owned fixture with changed trust");
    fs::write(&provider, changed).unwrap();
    let mut expired = mount(&root, &path, cx);
    environments(&mut expired);
    show_run(&mut expired);
    wait(&mut expired, "changed external profile refusal", |visual| visual.update(|window, _| {
        window.try_find("choose-run-program").is_none() && window.elements().iter().any(|element| {
            element.value().is_some_and(|text| text.starts_with("Run destination: Owned bridge fixture · ")
                && text.contains("The saved environment profile or its tools changed"))
        })
    }));
    assert!(!marker.exists());
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(fs::read(declaration).unwrap(), original);
}

#[gpui_kit::test]
#[ignore = "requires a PSE-capable Windows host and REVERS_TEST_WINDOWS_PSE_EXE pointing to the rebuilt owned Win32 fixture"]
fn windows_pse_run_reports_console_exit_and_stops_the_owned_tree(cx: &mut TestAppContext) {
    let fixture = PathBuf::from(std::env::var_os("REVERS_TEST_WINDOWS_PSE_EXE").unwrap());
    assert!(fixture.is_absolute());
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let program = root.path().join("owned program.exe");
    fs::copy(fixture, &program).unwrap();
    cx.update(crate::init);
    cx.background_executor.allow_parking();
    let (workspace, mut visual) = mount_workspace(root.path(), &path, cx);
    let run = run_panel(&workspace, cx);
    environments(&mut visual);
    enable_and_select(&mut visual);
    show_run(&mut visual);

    let policy = WINDOWS_PSE_POLICY;
    let mut previous_session = None;
    for mode in ["exit", "tree"] {
        choose_program(&mut visual, &program, cx);
        let arguments = "Arguments (JSON array)";
        let input = visual.update(|window, _| {
            let field = window.find_by_label(arguments);
            let bounds = field.bounds();
            let dock = window.find("resize-handle-bottom").bounds();
            let review = window.find("review-isolated-run");
            assert!(field.visible() && bounds.top() >= dock.top() && bounds.bottom() <= review.bounds().top(),
                "{mode}: the Arguments input is clipped or overlaps Review Launch: {bounds:?}");
            assert_eq!(field.focused(), Some(false), "{mode}: Arguments took focus before the click");
            bounds.center()
        });
        visual.simulate_click(input, Modifiers::none());
        frame(&mut visual);
        assert!(visual.update(|window, _| window.find_by_label(arguments).focused() == Some(true)),
            "{mode}: the Arguments input did not receive focus");
        let argv = json!([mode]).to_string();
        visual.simulate_input(&argv);
        frame(&mut visual);
        assert!(visual.update(|window, _| window.find_by_label(arguments).value() == Some(argv.as_str())),
            "{mode}: staged arguments differ from the input");
        click(&mut visual, "review-isolated-run");
        wait(&mut visual, "approved Windows PSE proposal", |visual| visual.update(|window, _| {
            assert!(window.try_find("run-review-error").is_none(), "Windows PSE preparation refused");
            window.try_find("approve-isolated-run").is_some_and(|button| button.visible())
        }));
        let reviewed_argv = format!("Arguments: {argv}");
        assert!(visual.update(|window, _| window.elements().iter().any(|element| {
            element.value() == Some(reviewed_argv.as_str())
        })), "{mode}: launch review omitted the fixture arguments");
        click(&mut visual, "approve-isolated-run");
        let control = run.read_with(cx, |run, cx| run.environment_session().unwrap_or_else(|| {
            panic!("{mode}: Approve did not start a controlled launch: {:?}", run.test_run_output(cx))
        }));
        assert_ne!(previous_session.as_deref(), Some(control.id()), "{mode}: Approve reused the previous session");
        previous_session = Some(control.id().to_owned());

        if mode == "exit" {
            wait_for_pse_session(&mut visual, &run, &control, "natural console exit", policy.startup_timeout,
                |state, status, output, stop| {
                    match state {
                        SessionStatus::Finished(report) => {
                            assert!(matches!(report.cause, ExitCause::Exited) && report.exit_code == Some(0)
                                && matches!(report.cleanup, Cleanup::Confirmed), "Unexpected console result {report:?}: {output}");
                            status == "Exited (code 0)" && !stop
                        }
                        _ => false,
                    }
                });
            wait_for_pse_session(&mut visual, &run, &control, "natural console stdout", policy.stop_timeout,
                |_, _, output, _| output.contains("console fixture completed"));
        } else {
            wait_for_pse_session(&mut visual, &run, &control, "owned descendant ready", policy.startup_timeout,
                |state, _, output, stop| {
                    assert!(!matches!(state, SessionStatus::Finished(_)), "Tree finished before Stop: {state:?}: {output}");
                    matches!(state, SessionStatus::Running) && output.contains("descendant ready") && stop
                });
            click(&mut visual, "stop-script");
            wait_for_pse_session(&mut visual, &run, &control, "confirmed Windows PSE stop", policy.stop_timeout,
                |state, status, output, stop| {
                    match state {
                        SessionStatus::Finished(report) => {
                            assert!(matches!(report.cause, ExitCause::Stopped) && matches!(report.cleanup, Cleanup::Confirmed),
                                "Unexpected Stop result {report:?}: {output}");
                            status.starts_with("Stopped") && !stop
                        }
                        _ => false,
                    }
                });
        }
        assert!(!run.read_with(cx, |run, _| run.running()));
        assert!(visual.update(|window, _| window.find("choose-run-program").visible()));
        let settings: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(settings.pointer("/environments/run/kind").unwrap(), "windows_pse");
        assert_eq!(settings.pointer("/environments/debug/kind").unwrap(), "local");
    }
}

fn wait_for_pse_session(
    visual: &mut VisualTestContext, run: &Entity<crate::shell::ScriptOutput>, control: &SessionControl,
    phase: &str, timeout: Duration, mut ready: impl FnMut(&SessionStatus, &str, &str, bool) -> bool,
) {
    let deadline = Instant::now() + timeout;
    loop {
        frame(visual);
        let finished = visual.update(|window, cx| {
            let run = run.read(cx);
            let current = run.environment_session();
            let (status, output) = run.test_run_output(cx);
            let state = control.status();
            assert_eq!(current.as_ref().map(SessionControl::id), Some(control.id()), "{phase}: changed session");
            assert!(!matches!(state, SessionStatus::Unconfirmed(_)), "{phase}: {state:?}; {status}; output: {output}");
            let stop = window.try_find("stop-script").is_some_and(|button| button.visible());
            let finished = ready(&state, status, &output, stop);
            assert!(finished || Instant::now() < deadline,
                "Timed out waiting for {phase}: {state:?}; {status}; output: {output}");
            finished
        });
        if finished {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
