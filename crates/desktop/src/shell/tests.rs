use std::time::{Duration, Instant};

use gpui_kit::{Entity, Focusable, TestAppContext, VisualTestContext, px, size};

use super::{BashPanel, State};
use crate::workspace::tests::{bash_panel, click, frame, open};

fn wait_for(
    app: &TestAppContext, panel: &Entity<BashPanel>, condition: impl Fn(&BashPanel, &gpui_kit::App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        app.background_executor.advance_clock(Duration::from_millis(100));
        app.run_until_parked();
        if panel.read_with(app, |panel, cx| condition(panel, cx)) {
            return;
        }
        assert!(Instant::now() < deadline, "{}", panel.read_with(app, |panel, cx| {
            let screen = panel.view.as_ref().map(|view| view.read(cx).terminal().read(cx).get_content());
            format!("{} · {:?}", panel.status, screen)
        }));
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ends_at_bash_prompt(screen: &str) -> bool {
    screen.lines().map(str::trim).rfind(|line| !line.is_empty()).is_some_and(|line| {
        line == "#" || line.starts_with("bash-") && (line.ends_with('$') || line.ends_with('#'))
    })
}

#[gpui_kit::test]
#[ignore = "opens a real installed GNU Bash through the native PTY"]
fn bash_pty_preserves_unicode_cwd_and_reports_natural_and_forced_exit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("каталог с пробелами");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("revers-bash-fixture"), "").unwrap();
    let root = root.canonicalize().unwrap();
    cx.background_executor.allow_parking();
    let (window, workspace) = open(cx, root);
    let panel = bash_panel(&workspace, cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    frame(&mut visual);
    visual.simulate_keystrokes("secondary-shift-p");
    frame(&mut visual);
    visual.simulate_input("bash");
    visual.simulate_keystrokes("enter");
    frame(&mut visual);
    window.update(cx, |_, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.start(window, cx);
            panel.start(window, cx);
        });
    }).unwrap();
    wait_for(cx, &panel, |panel, _| panel.state == State::Running);
    frame(&mut visual);
    let terminal = panel.read_with(cx, |panel, cx| panel.view.as_ref().unwrap().read(cx).terminal().clone());
    let width = terminal.read_with(cx, |terminal, _| terminal.last_content().terminal_bounds.num_columns());
    cx.simulate_window_resize(window.into(), size(px(880.), px(600.)));
    frame(&mut visual);
    wait_for(cx, &panel, |panel, cx| {
        panel.view.as_ref().unwrap().read(cx).terminal().read(cx).last_content().terminal_bounds.num_columns() != width
    });
    visual.simulate_keystrokes("secondary-shift-2");
    frame(&mut visual);
    visual.simulate_keystrokes("secondary-shift-1");
    frame(&mut visual);
    assert_eq!(terminal, panel.read_with(cx, |panel, cx| panel.view.as_ref().unwrap().read(cx).terminal().clone()));
    assert!(!visual.simulate_close());
    assert!(cx.pending_prompt().unwrap().1.contains("Running processes"));
    cx.simulate_prompt_answer("Cancel");
    frame(&mut visual);
    assert!(panel.read_with(cx, |panel, _| panel.running()));
    // The terminal view can be running before Bash is ready to read its first command.
    wait_for(cx, &panel, |panel, cx| {
        let view = panel.view.as_ref().unwrap().read(cx);
        ends_at_bash_prompt(&view.terminal().read(cx).get_content())
    });
    panel.update(cx, |panel, cx| {
        let terminal = panel.view.as_ref().unwrap().read(cx).terminal().clone();
        terminal.update(cx, |terminal, _| terminal.input(
            b"if test -f revers-bash-fixture; then printf '%s%s\\n' REVERS_ CWD; else printf 'missing\\n'; fi\r".as_slice(),
        ));
    });
    wait_for(cx, &panel, |panel, cx| {
        panel.view.as_ref().unwrap().read(cx).terminal().read(cx).get_content().contains("REVERS_CWD")
    });
    visual.update(|window, cx| panel.read(cx).focus_handle(cx).focus(window, cx));
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        terminal.update(cx, |terminal, _| terminal.input(
            concat!(
                "(trap 'printf \"%s%s\\n\" REVERS_ INTERRUPT; exit 130' INT; ",
                "printf '%s%s\\n' REVERS_ WAIT; read -r -t 12 answer); ",
                "printf '%s%s %s\\n' REVERS_ RETURN \"$?\"\r",
            ).as_bytes(),
        ));
        wait_for(cx, &panel, |panel, cx| {
            let view = panel.view.as_ref().unwrap().read(cx);
            view.terminal().read(cx).get_content().lines().any(|line| line.trim() == "REVERS_WAIT")
        });
        frame(&mut visual);
        visual.simulate_keystrokes("ctrl-c");
        wait_for(cx, &panel, |panel, cx| {
            let view = panel.view.as_ref().unwrap().read(cx);
            let screen = view.terminal().read(cx).get_content();
            screen.lines().any(|line| line.trim() == "REVERS_INTERRUPT")
                && screen.lines().any(|line| line.trim() == "REVERS_RETURN 130")
                && ends_at_bash_prompt(&screen)
        });
    }
    terminal.update(cx, |terminal, cx| {
        terminal.select_all();
        cx.notify();
    });
    frame(&mut visual);
    wait_for(cx, &panel, |panel, _| panel.terminal_selected);
    visual.simulate_keystrokes("secondary-c");
    frame(&mut visual);
    assert!(visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())
        .is_some_and(|text| text.contains("REVERS_CWD"))));
    panel.update(cx, |panel, cx| {
        let terminal = panel.view.as_ref().unwrap().read(cx).terminal().clone();
        terminal.update(cx, |terminal, _| terminal.input(b"exit 23\r".as_slice()));
    });
    wait_for(cx, &panel, |panel, _| panel.state == State::Idle && panel.status.contains("23"));
    click(&mut visual, "start-bash");
    wait_for(cx, &panel, |panel, _| panel.state == State::Running);
    click(&mut visual, "stop-bash");
    wait_for(cx, &panel, |panel, _| panel.state == State::Idle && panel.status == "Bash stopped");
}

#[gpui_kit::test]
#[ignore = "starts real GNU Bash in separate Run and PTY processes"]
fn script_stop_button_does_not_stop_the_interactive_bash(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let ready = root.join("run-ready");
    std::fs::write(root.join("остановка & дочерний.sh"), concat!(
        "(while [[ ! -e run-release ]]; do :; done; printf survived > run-survived) &\n",
        "printf ready > run-ready\nwait\n",
    )).unwrap();
    cx.background_executor.allow_parking();
    let (window, workspace) = open(cx, root.clone());
    let panel = bash_panel(&workspace, cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    frame(&mut visual);
    window.update(cx, |_, window, cx| panel.update(cx, |panel, cx| panel.start(window, cx))).unwrap();
    wait_for(cx, &panel, |panel, _| panel.state == State::Running);

    click(&mut visual, ("file", 0usize));
    click(&mut visual, "run-source");
    let deadline = Instant::now() + Duration::from_secs(12);
    while !ready.exists() {
        frame(&mut visual);
        assert!(Instant::now() < deadline, "Script Run did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    click(&mut visual, "stop-script");

    let deadline = Instant::now() + Duration::from_secs(12);
    while visual.update(|window, _| window.try_find("stop-script").is_some()) {
        frame(&mut visual);
        assert!(Instant::now() < deadline, "Script Run did not stop");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(panel.read_with(cx, |panel, _| panel.state == State::Running));
    std::fs::write(root.join("run-release"), "").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!root.join("run-survived").exists(), "Run left its background child alive");
    window.update(cx, |_, window, cx| panel.update(cx, |panel, cx| panel.stop(window, cx))).unwrap();
    wait_for(cx, &panel, |panel, _| panel.state == State::Idle);
}
