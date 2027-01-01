use std::{path::PathBuf, time::Duration};

use gpui_kit::base::Root;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, AssetSource, ClipboardItem, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    WindowHandle, px, rgba, size,
};
use revers_api::{Change, Document, Source, SourceLocation};
use revers_views::AnalysisAction;

use super::{Bottom, Mode, Right, Workspace};
use crate::editor::FileAction;
use crate::shell;

pub(crate) fn open(cx: &mut TestAppContext, root: PathBuf) -> (WindowHandle<Root>, Entity<Workspace>) {
    cx.update(crate::init);
    let mut workspace = None;
    let window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| Workspace::new(root, window, cx));
        workspace = Some(view.clone());
        Root::new(view, window, cx)
    });
    VisualTestContext::from_window(window.into(), cx).simulate_resize(size(px(1500.), px(900.)));
    cx.run_until_parked();
    (window, workspace.unwrap())
}

pub(crate) fn frame(visual: &mut VisualTestContext) {
    for _ in 0..2 {
        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
    }
}

pub(crate) fn click(visual: &mut VisualTestContext, id: impl Into<gpui_kit::ElementId>) {
    visual.update(|window, cx| window.click(id, cx));
    frame(visual);
}

pub(crate) fn bash_panel(workspace: &Entity<Workspace>, cx: &TestAppContext) -> Entity<shell::BashPanel> {
    workspace.read_with(cx, |workspace, _| workspace.bash.clone())
}

pub(crate) fn run_panel(workspace: &Entity<Workspace>, cx: &TestAppContext) -> Entity<shell::ScriptOutput> {
    workspace.read_with(cx, |workspace, _| workspace.script.clone())
}

pub(crate) fn command(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("secondary-shift-p");
    frame(visual);
    visual.simulate_input(text);
    visual.simulate_keystrokes("enter");
    frame(visual);
}

fn wait_for_image(analysis: &Entity<revers_views::AnalysisPanel>, image: &std::path::Path, visual: &mut VisualTestContext) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while visual.update(|_, cx| analysis.read(cx).path()).as_deref() != Some(image) {
        frame(visual);
        assert!(std::time::Instant::now() < deadline, "No opened binary at {}", image.display());
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(visual);
}

#[gpui_kit::test]
fn starts_with_the_bundled_espresso_theme_and_collapsed_lower_dock(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    cx.update(|cx| {
        let theme = Theme::global(cx);
        assert_eq!(theme.theme_name().as_ref(), "Espresso (Blur)");
        assert_eq!(theme.mode, ThemeMode::Dark);
        assert_eq!(theme.mono_font_size, px(16.));
        assert_eq!(theme.background, rgba(0x000000d7).into());
        assert_eq!(theme.selection, rgba(0x939ab740).into());
        assert_eq!(boltz_terminal::TerminalSettings::get_global(cx).font_size, px(15.5));
    });
    assert!(workspace.read_with(cx, |workspace, cx| {
        let area = workspace.layout().area.read(cx);
        workspace.layout().visible("Source", cx) && !area.is_dock_open(Bottom)
            && area.dock_size(Right) == Some(px(300.))
            && workspace.sources.read(cx).text(cx).is_some_and(|text| text.is_empty())
    }));
    for (name, expected) in [(".gitignore", "./icons/git.svg"), ("foo.rs", "./icons/rust.svg")] {
        let path = crate::assets::file_icon(std::path::Path::new(name));
        assert_eq!(path, expected);
        assert!(crate::assets::Assets.load(path).unwrap().is_some());
    }
    let icon = crate::assets::folder_icon(std::path::Path::new("src"), true);
    assert_eq!(icon, "./icons/folder_src_open.svg");
    assert!(crate::assets::Assets.load(icon).unwrap().is_some());
    click(&mut visual, "show-analysis");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.layout().visible("Analysis", cx)));
    let tab = visual.update(|window, _| window.find_by_label("untitled").bounds().center());
    visual.simulate_click(tab, Modifiers::none());
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, cx| workspace.layout().visible("Source", cx)));
}

#[gpui_kit::test]
fn threads_search_moves_between_title_and_dock_without_touching_the_editor(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    visual.simulate_input("unsaved source");
    let search = |visual: &mut VisualTestContext| visual.update(|window, _| {
        assert_eq!(window.find_all_by_label("Search threads").len(), 1);
        window.find_by_label("Search threads").bounds().center()
    });
    let at = search(&mut visual);
    assert!(at.y < px(34.));
    #[cfg(windows)]
    visual.update(|window, _| {
        let search = window.find_by_label("Search threads").bounds();
        let toolbar = window.find("title-threads-toolbar").bounds();
        let dock_left = window.viewport_size().width - px(300.);
        assert_eq!(toolbar.left(), dock_left);
        assert!(search.left() >= toolbar.left() && search.right() <= toolbar.right());
        assert!(search.size.width >= px(110.));
    });
    visual.simulate_click(at, Modifiers::none());
    visual.simulate_input("missing-thread");
    frame(&mut visual);
    click(&mut visual, "right-dock");
    assert!(visual.update(|window, _| window.find_all_by_label("Search threads").is_empty()));
    visual.simulate_resize(size(px(800.), px(750.)));
    frame(&mut visual);
    click(&mut visual, "right-dock");
    let at = search(&mut visual);
    assert!(at.y > px(34.));
    assert!(visual.update(|window, _| window.find_by_label("Search threads").value() == Some("missing-thread")));
    visual.simulate_click(at, Modifiers::none());
    visual.simulate_keystrokes("secondary-a backspace");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("Search threads").value() == Some("")));
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.mode == Mode::Ide && workspace.sources.read(cx).dirty()
            && workspace.sources.read(cx).text(cx).is_some_and(|text| text == "unsaved source")
    }));
}

#[gpui_kit::test]
fn narrow_ade_keeps_the_agent_reachable_and_restores_analysis_to_the_right(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, "add-harness");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.mode == Mode::Ade && workspace.layout().visible("Agent", cx)
    }));
    visual.simulate_resize(size(px(680.), px(750.)));
    frame(&mut visual);
    command(&mut visual, "show analysis");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.layout().visible("Analysis", cx) && !workspace.layout().visible("Agent", cx)
    }));
    click(&mut visual, "status-agent");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.layout().visible("Agent", cx)));
    command(&mut visual, "show analysis");
    visual.simulate_resize(size(px(1500.), px(900.)));
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.layout().visible("Analysis", cx) && workspace.layout().visible("Agent", cx)
    }));
}

#[gpui_kit::test]
#[ignore = "runs the saved local Bash fixture from the real command palette"]
fn run_command_only_executes_the_visible_script_and_stays_in_ade(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("скрипт с пробелами.sh");
    let result = folder.path().join("run-result");
    std::fs::write(&source, "printf 'visible source' > run-result\n").unwrap();
    cx.background_executor.allow_parking();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, ("file", 0usize));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).path()).is_none() {
        assert!(std::time::Instant::now() < deadline, "No opened Bash script");
        frame(&mut visual);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    command(&mut visual, "show ade");
    command(&mut visual, "run bash script");
    assert!(workspace.read_with(cx, |workspace, cx| {
        !workspace.layout().visible("Source", cx) && !workspace.script.read(cx).running()
    }));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    command(&mut visual, "show source");
    command(&mut visual, "run bash script");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !std::fs::read_to_string(&result).is_ok_and(|text| text == "visible source") {
        assert!(std::time::Instant::now() < deadline, "Run command did not start the visible ADE script");
        frame(&mut visual);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(std::fs::read_to_string(result).unwrap(), "visible source");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.mode == Mode::Ade && workspace.layout().visible("Run", cx)
            && workspace.layout().visible("Source", cx)
    }));
}

#[gpui_kit::test]
#[ignore = "opens a local ACP fixture via installed GNU Bash"]
fn switching_mode_keeps_the_acp_prompt_and_its_pending_decision(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let fixture = include_str!("../../../agents/tests/fixtures/acp.bash");
    std::fs::write(folder.path().join("acp.bash"), fixture).unwrap();
    let log = folder.path().join("local.log");
    let bash = revers_bash::resolve().unwrap();
    cx.background_executor.allow_parking();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, "status-terminal");
    click(&mut visual, "start-bash");
    let panel = bash_panel(&workspace, cx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let terminal = loop {
        if let Some(terminal) = panel.read_with(cx, |panel, cx| panel.terminal_for_test(cx)) {
            break terminal;
        }
        frame(&mut visual);
        assert!(std::time::Instant::now() < deadline, "No user PTY");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    terminal.update(cx, |terminal, _| terminal.input(b"printf '%s%s\\n' REVERS_ PTY\r".as_slice()));
    command(&mut visual, "ade");
    click(&mut visual, "add-harness");
    click(&mut visual, "agent-executable-picker");
    cx.simulate_path_prompt_response(|_| Some(vec![bash]));
    frame(&mut visual);
    for (field, value) in [
        ("Harness name", "Local".to_string()),
        ("Arguments as a JSON array", serde_json::json!([
            "--noprofile", "--norc", "acp.bash", "local.log", ""
        ]).to_string()),
    ] {
        let point = visual.update(|window, _| window.find_by_label(field).bounds().center());
        visual.simulate_click(point, Modifiers::none());
        visual.simulate_keystrokes("secondary-a");
        visual.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(value)));
        visual.simulate_keystrokes("secondary-v");
    }
    click(&mut visual, "agent-form-save");
    click(&mut visual, "open-thread");
    assert_eq!(cx.pending_prompt().unwrap().0, "Start ACP harness?");
    cx.simulate_prompt_answer("Start");
    let wait = |visual: &mut VisualTestContext, wire: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while !std::fs::read_to_string(&log).is_ok_and(|text| text.contains(wire)) {
            frame(visual);
            assert!(std::time::Instant::now() < deadline, "No {wire} in ACP log");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        frame(visual);
    };
    wait(&mut visual, "\"method\":\"session/new\"");
    let point = visual.update(|window, _| window.find_by_label("Agent message").bounds().center());
    visual.simulate_click(point, Modifiers::none());
    visual.simulate_input("decide");
    click(&mut visual, "agent-send");
    wait(&mut visual, "\"method\":\"session/prompt\"");
    visual.simulate_keystrokes("secondary-shift-1");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |ws, cx| ws.mode == Mode::Ide && ws.agents.read(cx).running()));
    assert!(!visual.simulate_close());
    cx.simulate_prompt_answer("Cancel");
    frame(&mut visual);
    visual.simulate_keystrokes("secondary-shift-2");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find("agent-cancel").visible()));
    click(&mut visual, "agent-cancel");
    wait(&mut visual, "\"method\":\"session/cancel\"");
    let wire = std::fs::read_to_string(&log).unwrap();
    assert_eq!(wire.matches("\"method\":\"session/prompt\"").count(), 1);
    assert!(!wire.contains("REVERS_PTY"));
    let screen = terminal.read_with(cx, |terminal, _| terminal.get_content());
    assert!(screen.contains("REVERS_PTY") && !screen.contains("decide"), "{screen}");
    assert!(terminal.read_with(cx, |terminal, _| terminal.has_active_pty_resources()));
    assert!(panel.read_with(cx, |panel, _| panel.running()));
    click(&mut visual, "agent-session-menu");
    let disconnect = visual.update(|window, _| window.find_by_label("Disconnect").bounds().center());
    visual.simulate_click(disconnect, Modifiers::none());
    frame(&mut visual);
    command(&mut visual, "bash");
    click(&mut visual, "stop-bash");
}

#[gpui_kit::test]
#[ignore = "requires REVERS_ACCEPTANCE_EXE from cargo test -p revers --test worker"]
fn shared_document_tabs_keep_text_order_selection_and_the_open_image(cx: &mut TestAppContext) {
    let executable = PathBuf::from(std::env::var_os("REVERS_ACCEPTANCE_EXE").unwrap());
    assert!(executable.is_absolute() && executable.is_file());
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("first.txt");
    let second = folder.path().join("второй файл.rs");
    let image = folder.path().join("image.bin");
    std::fs::write(&first, "text on disk").unwrap();
    std::fs::write(&second, "let other = 1;\n").unwrap();
    std::fs::write(&image, [0x90, 0xc3]).unwrap();
    let mut document = Document::open(&image, Some(Source::Raw {
        language: "x86:LE:64:default:gcc".into(), base: 0x1000,
    })).unwrap();
    document.apply(uuid::Uuid::new_v4(), document.version(), Change::Save).unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    workspace.read_with(cx, |workspace, _| workspace.analysis.clone())
        .update(cx, |analysis, _| analysis.set_worker_executable_for_test(executable));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    for source in [&first, &second] {
        visual.update(|window, cx| workspace.update(cx, |workspace, cx| {
            workspace.file(&FileAction::Source(source.clone()), window, cx);
        }));
        frame(&mut visual);
        assert_eq!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).path()),
            Some(source.canonicalize().unwrap()));
    }
    click(&mut visual, "files-dock");
    let select_tab = |visual: &mut VisualTestContext, name: &str| {
        let point = visual.update(|window, _| window.find_by_label(name).bounds().center());
        visual.simulate_click(point, Modifiers::none());
        frame(visual);
    };
    let assert_tab_order = |visual: &mut VisualTestContext| visual.update(|window, _| {
        let labels = ["first.txt", "второй файл.rs", "image.bin"];
        let xs = labels.map(|label| window.find_by_label(label).bounds().center().x);
        assert!(xs[0] < xs[1] && xs[1] < xs[2], "Document tabs lost their order");
    });

    select_tab(&mut visual, "first.txt");
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("local draft");
    visual.simulate_keystrokes("secondary-a");
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| {
        workspace.file(&FileAction::Binary(image.clone()), window, cx);
    }));
    let image = image.canonicalize().unwrap();
    let analysis = workspace.read_with(cx, |workspace, _| workspace.analysis.clone());
    wait_for_image(&analysis, &image, &mut visual);
    assert_tab_order(&mut visual);
    select_tab(&mut visual, "first.txt");
    assert_tab_order(&mut visual);
    assert!(workspace.read_with(cx, |workspace, cx| workspace.layout().visible("Source", cx)
        && workspace.sources.read(cx).dirty()
        && workspace.sources.read(cx).text(cx).is_some_and(|text| text == "local draft")));
    visual.simulate_input("replacement");
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "text on disk");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.sources.read(cx).text(cx).is_some_and(|text| text == "replacement")
    }));
    select_tab(&mut visual, "image.bin");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.layout().visible("Analysis", cx) && workspace.analysis.read(cx).path() == Some(image.clone())
    }));
    click(&mut visual, "new-source");
    visual.simulate_input("new buffer");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.layout().visible("Source", cx) && workspace.sources.read(cx).path().is_none()
            && workspace.sources.read(cx).text(cx).is_some_and(|text| text == "new buffer")
    }));
    assert_tab_order(&mut visual);
}

#[gpui_kit::test]
#[ignore = "requires REVERS_ACCEPTANCE_EXE from cargo test -p revers --test worker"]
fn analysis_actions_share_one_snapshot_and_missing_adapter_does_not_replace_it(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt;
    use crate::keymaps::{catalog::{ProfileChoice, ZedBase}, install, inventory::Inventory, source::SourceBundle};

    let executable = PathBuf::from(std::env::var_os("REVERS_ACCEPTANCE_EXE").unwrap());
    assert!(executable.is_absolute() && executable.is_file());
    let folder = tempfile::tempdir().unwrap();
    let image = folder.path().join("image.bin");
    let source = folder.path().join("тест с пробелами.rs");
    std::fs::write(&image, [0x90, 0xc3]).unwrap();
    std::fs::write(&source, "first\nsecond\n").unwrap();
    let mut document = Document::open(&image, Some(Source::Raw {
        language: "x86:LE:64:default:gcc".into(), base: 0x1000,
    })).unwrap();
    document.apply(uuid::Uuid::new_v4(), document.version(), Change::Save).unwrap();
    let image = image.canonicalize().unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let analysis = workspace.read_with(cx, |ws, _| ws.analysis.clone());
    analysis.update(cx, |analysis, _| analysis.set_worker_executable_for_test(executable));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    let binary = visual.update(|window, _| window.find_by_label("image.bin").bounds().center());
    visual.simulate_mouse_down(binary, MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(binary, MouseButton::Right, Modifiers::none());
    frame(&mut visual);
    let open_hex = visual.update(|window, _| window.find_by_label("Open in Hex").bounds().center());
    visual.simulate_click(open_hex, Modifiers::none());
    wait_for_image(&analysis, &image, &mut visual);
    let profile = Inventory::build(&SourceBundle {
        user_keymap: Some(r#"[
            {"context":"Hex", "bindings":{"left":null,"right":"revers_keymap::HexLeft","f6":"revers_keymap::HexGoToOffset"}},
            {"context":"HexOffsetInput", "bindings":{"f7":"revers_keymap::HexSubmitOffset"}},
            {"context":"NavigatePanel", "bindings":{"f8":"revers_keymap::AnalysisBack"}},
            {"context":"AnalysisPanel", "bindings":{"f10":"revers_keymap::AnalysisExportOriginal"}}
        ]"#.into()),
        ..SourceBundle::default()
    }, ProfileChoice { base: ZedBase::None, ..ProfileChoice::default() });
    visual.update(|window, cx| {
        let mut prepared = install::prepare(&profile.candidates(), true, cx).unwrap();
        assert!(prepared.outcomes().iter().all(|row| matches!(row.outcome,
            install::BindingDisposition::Bound { .. } | install::BindingDisposition::Null)));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), install::ApplyState::Applied);
    });
    let selected = |visual: &mut VisualTestContext| visual.update(|window, _| {
        window.find_all_by_role(gpui_kit::Role::GridCell).into_iter().find(|cell| cell.selected() == Some(true))
            .and_then(|cell| cell.label().map(str::to_owned))
    });
    click(&mut visual, ("hex-byte", 1_usize));
    let second = selected(&mut visual).unwrap();
    visual.simulate_keystrokes("left");
    frame(&mut visual);
    assert_eq!(selected(&mut visual), Some(second.clone()));
    visual.simulate_keystrokes("right");
    frame(&mut visual);
    let first = selected(&mut visual).unwrap();
    assert_ne!(first, second);
    visual.simulate_keystrokes("f6");
    frame(&mut visual);
    visual.simulate_input("1");
    assert_eq!(visual.update(|window, _| window.find("hex-offset-input").value().map(str::to_owned)), Some("1".into()));
    visual.simulate_keystrokes("f7");
    frame(&mut visual);
    assert_eq!(selected(&mut visual), Some(second));
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.layout().show("Navigate", window, cx)));
    frame(&mut visual);
    visual.simulate_keystrokes("f8");
    frame(&mut visual);
    assert_eq!(selected(&mut visual), Some(first));
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.show_analysis(window, cx)));
    frame(&mut visual);
    visual.simulate_keystrokes("f10");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| None);
    frame(&mut visual);
    assert_eq!(std::fs::read(&image).unwrap(), [0x90, 0xc3]);

    let copy = folder.path().join("exported.bin");
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let checked = closed.clone();
    visual.update(|window, cx| workspace.update(cx, |_, cx| {
        cx.observe_in(&analysis, window, move |workspace, analysis, window, cx| {
            if analysis.read(cx).saving_or_exporting() && !checked.replace(true) {
                assert!(!workspace.request_close(window, cx));
            }
        }).detach();
    }));
    click(&mut visual, "analysis-export");
    let point = visual.update(|window, _| window.find_by_label("Original Binary Copy").bounds().center());
    visual.simulate_click(point, Modifiers::none());
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(copy.clone()));
    frame(&mut visual);
    assert!(closed.get());
    assert_eq!(cx.pending_prompt().unwrap().0, "Save in progress");
    cx.simulate_prompt_answer("OK");
    frame(&mut visual);
    assert_eq!(std::fs::read(&copy).unwrap(), [0x90, 0xc3]);
    assert!(!analysis.read_with(cx, |analysis, _| analysis.saving_or_exporting()));
    command(&mut visual, "open binary");
    cx.simulate_path_prompt_response(|_| None);
    frame(&mut visual);
    click(&mut visual, "attach-analysis");
    assert!(workspace.read_with(cx, |ws, cx| ws.mode == Mode::Ade && ws.agents.read(cx).dirty(cx)));
    assert!(visual.update(|window, cx| {
        window.context_stack().iter().any(|context| context.contains("AgentCompose"))
            && window.focused_input(cx).is_some_and(|input| input.as_textarea().is_some())
            && window.active_dialog(cx).is_none()
    }));
    visual.simulate_keystrokes("secondary-shift-p");
    frame(&mut visual);
    visual.update(|window, cx| {
        assert!(window.active_dialog(cx).is_none());
        let focus = workspace.read(cx).focus.clone();
        focus.focus(window, cx);
    });
    frame(&mut visual);
    command(&mut visual, "show analysis");
    assert!(visual.update(|window, _| window.find("attach-analysis").visible()));
    analysis.update(cx, |_, cx| cx.emit(AnalysisAction::OpenSource(SourceLocation {
        path: source.clone(), line: 2,
    })));
    frame(&mut visual);
    assert_eq!(workspace.read_with(cx, |ws, cx| ws.sources.read(cx).path()), Some(source.canonicalize().unwrap()));
    command(&mut visual, "use analysis program in debug");
    visual.update(|window, cx| {
        let area = workspace.read(cx).layout().area.clone();
        area.update(cx, |area, cx| area.set_dock_size(super::Bottom, px(330.), window, cx));
    });
    frame(&mut visual);
    click(&mut visual, "pick-adapter");
    cx.simulate_path_prompt_response(|_| Some(vec![folder.path().join("missing-dap.exe")]));
    frame(&mut visual);
    visual.update(|window, cx| {
        window.click("launch", cx);
        assert!(workspace.read(cx).debug.read(cx).running());
    });
    frame(&mut visual);
    assert!(workspace.read_with(cx, |ws, cx| !ws.debug.read(cx).running()));
    assert_eq!(analysis.read_with(cx, |analysis, _| analysis.path()), Some(image));
    visual.update(|window, cx| {
        assert!(window.active_dialog(cx).is_none());
        if window.context_stack().iter().any(|context| context.contains("DebugPanel"))
            && window.focused_input(cx).is_some()
        {
            let focus = workspace.read(cx).focus.clone();
            focus.focus(window, cx);
        }
    });
    frame(&mut visual);
    command(&mut visual, "show analysis");
    assert!(visual.update(|window, _| window.find("attach-analysis").visible()));
}

#[gpui_kit::test]
fn keyboard_save_and_mode_switch_share_editor_and_preserve_layout(cx: &mut TestAppContext) {
    use crate::keymaps::{catalog::{ProfileChoice, ZedBase}, install, inventory::Inventory, source::SourceBundle};

    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("исходник с пробелами.rs");
    std::fs::write(&source, "let first = 1;\n").unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    handle.update(cx, |_, window, cx| workspace.update(cx, |workspace, cx| {
        workspace.file(&FileAction::Source(source.clone()), window, cx);
        workspace.toggle_dock(Right, window, cx);
    })).unwrap();
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("different");
    visual.simulate_keystrokes("secondary-s");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "different");
    visual.simulate_input("x");
    let edited = workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).text(cx).unwrap());
    visual.simulate_keystrokes("secondary-shift-2");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.mode == Mode::Ade && workspace.layout().area.read(cx).is_dock_open(Right)
    }));
    visual.simulate_keystrokes("secondary-shift-1");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.mode == Mode::Ide && !workspace.layout().area.read(cx).is_dock_open(Right)
            && workspace.sources.read(cx).text(cx).as_ref() == Some(&edited)
    }));
    let profile = Inventory::build(&SourceBundle {
        user_keymap: Some(r#"[{"context":"Workspace","bindings":{"f8":"workspace::SaveWithoutFormat"}}]"#.into()),
        ..SourceBundle::default()
    }, ProfileChoice { base: ZedBase::None, ..ProfileChoice::default() });
    visual.update(|window, cx| {
        let mut prepared = install::prepare(&profile.candidates(), true, cx).unwrap();
        assert!(matches!(prepared.outcomes()[0].outcome, install::BindingDisposition::Bound { .. }));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), install::ApplyState::Applied);
    });
    frame(&mut visual);
    visual.simulate_keystrokes("f8");
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(source).unwrap(), edited.as_str());
}

#[gpui_kit::test]
fn conflicts_keep_the_buffer_until_the_shown_disk_version_is_explicitly_replaced(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("файл с пробелами.txt");
    std::fs::write(&source, "base").unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, ("file", 0usize));
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("draft");
    visual.simulate_keystrokes("secondary-o");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    frame(&mut visual);
    assert_eq!(workspace.read_with(cx, |ws, cx| ws.sources.read(cx).text(cx).unwrap()).as_str(), "draft");
    std::fs::write(&source, "external").unwrap();
    visual.simulate_keystrokes("secondary-s");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find("mine").visible()));
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "external");
    std::fs::write(&source, "newer").unwrap();
    click(&mut visual, "mine");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "newer");
    click(&mut visual, "mine");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "draft");
}

#[gpui_kit::test]
fn attachment_preserves_selection_and_command_close_protects_the_agent_draft(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("текст с пробелами.txt");
    std::fs::write(&source, "selected text").unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, ("file", 0usize));
    visual.simulate_keystrokes("secondary-a");
    click(&mut visual, "attach-selection");
    assert!(workspace.read_with(cx, |ws, cx| ws.mode == Mode::Ade && ws.agents.read(cx).dirty(cx)));
    command(&mut visual, "close workspace");
    assert_eq!(cx.pending_prompt().unwrap().0, "Close workspace?");
    cx.simulate_prompt_answer("Cancel");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |ws, cx| ws.agents.read(cx).dirty(cx)));
    visual.simulate_keystrokes("secondary-shift-1");
    frame(&mut visual);
    assert!(visual.update(|window, cx| {
        let ws = workspace.read(cx);
        assert!(ws.mode == Mode::Ide);
        gpui_kit::Focusable::focus_handle(ws.sources.read(cx), cx).is_focused(window)
    }), "returning from the attachment must restore editor focus");
    visual.simulate_input("replacement");
    assert_eq!(workspace.read_with(cx, |ws, cx| ws.sources.read(cx).text(cx).unwrap()).as_str(), "replacement");
}

#[gpui_kit::test]
fn command_filter_uses_original_item_index_and_system_close_can_be_cancelled(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("a.txt");
    std::fs::write(&source, "original").unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    handle.update(cx, |_, window, cx| workspace.update(cx, |workspace, cx| {
        workspace.file(&FileAction::Source(source), window, cx);
    })).unwrap();
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    visual.simulate_input("edit");
    visual.simulate_keystrokes("secondary-shift-p");
    frame(&mut visual);
    visual.simulate_input("ade");
    visual.simulate_keystrokes("enter");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, _| workspace.mode == Mode::Ade));
    assert!(!visual.simulate_close());
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, cx| {
        !workspace.closing && workspace.sources.read(cx).dirty()
    }));
}

#[gpui_kit::test]
fn close_waits_for_an_in_flight_save_and_then_closes_the_clean_workspace(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("save.txt");
    std::fs::write(&source, "old").unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, ("file", 0usize));
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("saved");
    visual.update(|window, cx| {
        let sources = workspace.read(cx).sources.clone();
        sources.update(cx, |sources, cx| sources.save(false, window, cx));
        assert!(sources.read(cx).saving());
        assert!(!workspace.update(cx, |ws, cx| ws.request_close(window, cx)));
    });
    assert_eq!(cx.pending_prompt().unwrap().0, "Save in progress");
    cx.simulate_prompt_answer("OK");
    frame(&mut visual);
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "saved");
    assert!(!workspace.read_with(cx, |ws, cx| ws.sources.read(cx).saving()));
    assert!(visual.simulate_close());
}
