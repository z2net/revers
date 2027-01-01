use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    ElementId, KeyBindingContextPredicate, Keystroke, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px,
};

use super::{Bottom, Mode, tests::{click, command, frame, open}};
use crate::editor::FileAction;
use crate::keymaps::{
    catalog::{ActionSpec, BindingCandidate, BindingIntent, BindingOrigin, SourceId},
    install::{self, ApplyState, BindingDisposition},
};

fn wait(visual: &mut VisualTestContext, label: &str, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        frame(visual);
        if ready(visual) {
            return;
        }
        assert!(Instant::now() < deadline, "Timed out waiting for {label}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn reveal(visual: &mut VisualTestContext, id: impl Into<ElementId>) {
    let id = id.into();
    for _ in 0..10 {
        let scroll = visual.update(|window, _| {
            let target = window.find(id.clone());
            let scroll_id = ElementId::from("debug-scroll");
            let viewport = window.find(scroll_id.clone()).bounds();
            let (top, bottom) = if target.path().contains(&scroll_id) {
                (viewport.top(), viewport.bottom())
            } else {
                (window.find("resize-handle-bottom").bounds().top(), window.find("status-debug").bounds().top())
            };
            if target.visible() && target.bounds().top() >= top && target.bounds().bottom() <= bottom {
                return None;
            }
            let position = viewport.center();
            let amount = if target.bounds().center().y < position.y { 120. } else { -120. };
            Some(ScrollEvent {
                position, delta: ScrollDelta::Pixels(point(px(0.), px(amount))), ..Default::default()
            })
        });
        let Some(scroll) = scroll else { return };
        visual.simulate_event(scroll);
        frame(visual);
    }
    panic!("The debug control is unreachable by scrolling: {id:?}");
}

#[gpui_kit::test]
#[ignore = "requires current REVERS_ACCEPTANCE_EXE and trusted LLDB and Python runtime"]
fn own_lldb_breakpoint_routes_va_and_source_through_both_workspace_modes(cx: &mut TestAppContext) {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let fixture = project.join("target/revers-debug-fixture.exe").canonicalize().unwrap();
    assert!(fixture.with_extension("pdb").is_file());
    let source = project.join("crates/debug/tests/fixtures/debug_target.c").canonicalize().unwrap();
    let worker = PathBuf::from(std::env::var_os("REVERS_ACCEPTANCE_EXE").unwrap()).canonicalize().unwrap();
    assert_eq!(worker, project.join("target/debug/revers.exe").canonicalize().unwrap());
    let adapter = PathBuf::from(std::env::var_os("REVERS_TEST_LLDB").unwrap()).canonicalize().unwrap();
    assert_eq!(adapter, Path::new(r"C:\Program Files\LLVM\bin\lldb-dap.exe").canonicalize().unwrap());
    let runtime = PathBuf::from(std::env::var_os("REVERS_DAP_RUNTIME").unwrap()).canonicalize().unwrap();
    assert_eq!(runtime, project.join("target/revers-debug-runtime").canonicalize().unwrap());
    assert!(runtime.join("python311.dll").is_file(), "Cannot launch LLDB without the verified DLL");

    cx.background_executor.allow_parking();
    let (handle, workspace) = open(cx, project);
    let debug = workspace.read_with(cx, |ws, _| ws.debug.clone());
    let analysis = workspace.read_with(cx, |ws, _| ws.analysis.clone());
    analysis.update(cx, |analysis, _| analysis.set_worker_executable_for_test(worker));
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| {
        let candidates: Vec<_> = [
            ("alt-f6", "debugger::Start", "Workspace"),
            ("alt-f7", "debugger::Continue", "debugger_stopped"),
            ("alt-f8", "revers_keymap::ShowMemoryDump", "DebugPanel"),
            ("alt-f9", "revers_keymap::SaveMemoryDump", "DebugPanel"),
        ].into_iter().enumerate().map(|(order, (keys, action, context))| {
            let origin = BindingOrigin { source: SourceId::UserKeymap, section: 0, order, span: 0..0 };
            BindingCandidate {
                origin: origin.clone(), keys: keys.into(), context: Some(Arc::from(context)),
                predicate: Some(Arc::new(KeyBindingContextPredicate::parse(context).unwrap())),
                use_key_equivalents: false, source_rank: Some(0),
                intent: BindingIntent::Bind(ActionSpec { name: action.into(), argument: None, origin }),
            }
        }).collect();
        let mut prepared = install::prepare(&candidates, true, cx).unwrap();
        assert!(prepared.outcomes().iter().all(|outcome| matches!(outcome.outcome, BindingDisposition::Bound { .. })));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
    });
    visual.update(|window, cx| workspace.update(cx, |ws, cx| {
        ws.file(&FileAction::Binary(fixture.clone()), window, cx);
    }));
    frame(&mut visual);
    assert_eq!(analysis.read_with(cx, |analysis, _| analysis.path()), Some(fixture));
    command(&mut visual, "program");
    reveal(&mut visual, "launch");
    assert!(visual.update(|window, _| window.find("launch").visible()));
    assert!(!debug.read_with(cx, |debug, _| debug.running()));
    visual.simulate_keystrokes("alt-f6");
    frame(&mut visual);
    assert!(!debug.read_with(cx, |debug, _| debug.running()), "Imported Start must leave launch for explicit approval");

    visual.update(|window, cx| {
        let area = workspace.read(cx).layout().area.clone();
        area.update(cx, |area, cx| area.set_dock_size(Bottom, px(380.), window, cx));
    });
    frame(&mut visual);
    reveal(&mut visual, "pick-adapter");
    click(&mut visual, "pick-adapter");
    cx.simulate_path_prompt_response(|_| Some(vec![adapter]));
    frame(&mut visual);
    reveal(&mut visual, "pick-runtime");
    click(&mut visual, "pick-runtime");
    cx.simulate_path_prompt_response(|_| Some(vec![runtime]));
    frame(&mut visual);
    reveal(&mut visual, "pick-source");
    click(&mut visual, "pick-source");
    cx.simulate_path_prompt_response(|_| Some(vec![source.clone()]));
    frame(&mut visual);
    let line = visual.update(|window, _| window.find_by_label("Line").bounds().center());
    visual.simulate_click(line, Modifiers::none());
    visual.simulate_input("6");
    click(&mut visual, "add-breakpoint");
    assert!(visual.update(|window, _| window.try_find(("remove-breakpoint", 0usize)).is_some()));
    reveal(&mut visual, "launch");
    click(&mut visual, "launch");
    wait(&mut visual, "entry stop", |visual| visual.update(|window, _| {
        window.try_find(("stop", 0usize)).is_some()
            && window.try_find("Continue").is_some_and(|button| button.disabled() != Some(true))
    }));
    if visual.update(|window, _| window.try_find("show-debug-address").is_none()) {
        reveal(&mut visual, "Continue");
        click(&mut visual, "Continue");
    }
    wait(&mut visual, "bound fixture breakpoint", |visual| visual.update(|window, _| {
        window.try_find("show-debug-address").is_some() && window.try_find("open-debug-source").is_some()
    }));
    assert_eq!(visual.update(|window, _| window.find("show-debug-address").label().unwrap().to_string()),
        "Show VA 0x140001021");

    let dump_directory = tempfile::tempdir().unwrap();
    let dump_path = dump_directory.path().join("memory.bin");
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.layout().show("Debug", window, cx)));
    frame(&mut visual);
    reveal(&mut visual, "memory-dump");
    visual.update(|window, cx| {
        assert!(window.try_find("memory-dump-length").is_none());
        assert!(workspace.read(cx).layout().panel_focused("Debug", window, cx), "Debug must own Alt+F8");
        assert!(window.focused_input(cx).is_none() && window.active_dialog(cx).is_none());
        let stack = window.context_stack();
        assert!(stack.iter().any(|context| context.contains("DebugPanel")));
        let keys = [Keystroke::parse("alt-f8").unwrap()];
        let keymap = cx.key_bindings();
        let (bindings, _) = keymap.borrow().bindings_for_input(&keys, &stack);
        assert_eq!(bindings.first().map(|binding| binding.action().name()), Some("revers_keymap::ShowMemoryDump"));
    });
    visual.simulate_keystrokes("alt-f8");
    wait(&mut visual, "Memory Dump range fields", |visual| {
        visual.update(|window, _| window.try_find("memory-dump-length").is_some())
    });
    reveal(&mut visual, "memory-dump-length");
    click(&mut visual, "memory-dump-length");
    visual.update(|window, cx| {
        window.input("5", cx);
        assert_eq!(window.find("memory-dump-length").value(), Some("5"));
        assert!(window.find_by_label("Runtime address").value().is_some_and(|value| value.starts_with("0x")));
        assert_eq!(window.find_by_label("Byte offset").value(), Some("0"));
    });
    reveal(&mut visual, "save-memory-dump");
    assert!(visual.update(|window, _| window.find("save-memory-dump").disabled() != Some(true)));
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.layout().show("Debug", window, cx)));
    frame(&mut visual);
    visual.simulate_keystrokes("alt-f9");
    assert!(cx.did_prompt_for_new_path(), "{:?}", visual.update(|window, _| {
        window.try_find("memory-dump-result").and_then(|result| result.label().map(str::to_owned))
    }));
    cx.simulate_new_path_selection(|_| None);
    wait(&mut visual, "canceling the memory save dialog", |visual| {
        visual.update(|window, _| window.try_find("memory-dump-result")
            .is_some_and(|result| result.label() == Some("Memory dump canceled"))
            && window.find("save-memory-dump").disabled() != Some(true))
    });
    assert_eq!(std::fs::read_dir(dump_directory.path()).unwrap().count(), 0);
    reveal(&mut visual, "save-memory-dump");
    click(&mut visual, "save-memory-dump");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(dump_path.clone()));
    wait(&mut visual, "publishing the memory dump", |_| dump_path.is_file());
    assert_eq!(std::fs::read(&dump_path).unwrap().len(), 5);
    assert!(debug.read_with(cx, |debug, _| debug.running()), "The debug session closed while saving the dump");
    reveal(&mut visual, "memory-dump");
    click(&mut visual, "memory-dump");
    assert_eq!(visual.update(|window, _| window.find("memory-dump").focused()), Some(true));

    visual.simulate_keystrokes("secondary-shift-2");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |ws, cx| ws.mode == Mode::Ade && ws.debug == debug && ws.debug.read(cx).running()));
    assert!(visual.update(|window, cx| {
        window.context_stack().iter().any(|context| context.contains("AgentCompose"))
            && window.focused_input(cx).is_some_and(|input| input.as_textarea().is_some())
            && window.active_dialog(cx).is_none()
    }));
    visual.simulate_keystrokes("secondary-shift-p");
    frame(&mut visual);
    visual.update(|window, cx| {
        assert!(window.active_dialog(cx).is_none(), "The composer must protect its focus from the palette shortcut");
        let focus = workspace.read(cx).focus.clone();
        focus.focus(window, cx);
    });
    frame(&mut visual);
    command(&mut visual, "debug");
    reveal(&mut visual, "show-debug-address");
    click(&mut visual, "show-debug-address");
    command(&mut visual, "navigation");
    assert_eq!(visual.update(|window, _| window.find_by_label("Address").value().unwrap().to_string()),
        "VA:0x140001021");

    command(&mut visual, "debug");
    reveal(&mut visual, "open-debug-source");
    click(&mut visual, "open-debug-source");
    wait(&mut visual, "opening the fixture in the editor", |visual| {
        visual.update(|_, cx| workspace.read(cx).sources.read(cx).path().as_ref() == Some(&source))
    });
    visual.simulate_input("X");
    let text = workspace.read_with(cx, |ws, cx| ws.sources.read(cx).text(cx).unwrap());
    assert!(text.lines().nth(5).unwrap().starts_with('X'));

    visual.simulate_keystrokes("secondary-shift-1");
    frame(&mut visual);
    command(&mut visual, "debug");
    reveal(&mut visual, "Continue");
    assert!(visual.update(|window, cx| {
        workspace.read(cx).layout().panel_focused("Debug", window, cx)
            && window.context_stack().iter().any(|context| context.contains("debugger_stopped"))
    }), "The imported Continue requires the Debug focus and stopped context");
    visual.simulate_keystrokes("alt-f7");
    wait(&mut visual, "process exit", |visual| visual.update(|_, cx| !debug.read(cx).running()));
    assert!(visual.update(|window, _| window.try_find("show-debug-address").is_none()
        && window.try_find("Continue").is_none()));
    let history = visual.update(|window, _| {
        if window.try_find(("stop", 1usize)).is_some() { 1usize } else { 0usize }
    });
    reveal(&mut visual, ("stop", history));
    click(&mut visual, ("stop", history));
    assert!(visual.update(|window, _| window.try_find("open-debug-source").is_some()
        && window.try_find("show-debug-address").is_none()
        && window.try_find("Continue").is_none()));
}

#[gpui_kit::test]
#[ignore = "requires trusted LLDB and Python runtime plus the locally built REVERS_TEST_LIVE_PROGRAM"]
fn own_lldb_live_memory_browses_and_refines_after_continue(cx: &mut TestAppContext) {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let program = PathBuf::from(std::env::var_os("REVERS_TEST_LIVE_PROGRAM").unwrap()).canonicalize().unwrap();
    assert_eq!(program, project.join("target/revers-live-memory-fixture.exe").canonicalize().unwrap());
    assert!(program.with_extension("pdb").is_file());
    let adapter = PathBuf::from(std::env::var_os("REVERS_TEST_LLDB").unwrap()).canonicalize().unwrap();
    assert_eq!(adapter, Path::new(r"C:\Program Files\LLVM\bin\lldb-dap.exe").canonicalize().unwrap());
    let runtime = PathBuf::from(std::env::var_os("REVERS_DAP_RUNTIME").unwrap()).canonicalize().unwrap();
    assert_eq!(runtime, project.join("target/revers-debug-runtime").canonicalize().unwrap());
    assert!(runtime.join("python311.dll").is_file());
    let source = project.join("crates/debug/tests/fixtures/live_memory_target.c").canonicalize().unwrap();
    cx.background_executor.allow_parking();
    let (handle, workspace) = open(cx, project);
    let debug = workspace.read_with(cx, |ws, _| ws.debug.clone());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    click(&mut visual, "status-debug");
    visual.update(|window, cx| {
        let area = workspace.read(cx).layout().area.clone();
        area.update(cx, |area, cx| area.set_dock_size(Bottom, px(550.), window, cx));
        debug.update(cx, |debug, cx| debug.set_program(program, window, cx));
    });
    frame(&mut visual);
    for (control, path) in [("pick-adapter", adapter), ("pick-runtime", runtime), ("pick-source", source)] {
        reveal(&mut visual, control);
        click(&mut visual, control);
        cx.simulate_path_prompt_response(|_| Some(vec![path]));
        frame(&mut visual);
    }
    for line in ["4", "6"] {
        reveal(&mut visual, "add-breakpoint");
        let input = visual.update(|window, _| window.find_by_label("Line").bounds().center());
        visual.simulate_click(input, Modifiers::none());
        visual.update(|window, cx| {
            window.press("secondary-a", cx);
            window.input(line, cx);
        });
        click(&mut visual, "add-breakpoint");
    }
    reveal(&mut visual, "launch");
    click(&mut visual, "launch");
    wait(&mut visual, "entry stop", |visual| visual.update(|window, _| {
        window.try_find("Continue").is_some_and(|button| button.disabled() != Some(true))
    }));
    let at_line = |visual: &mut VisualTestContext, line: &str| visual.update(|window, _| {
        window.try_find("open-debug-source").is_some_and(|label| label.label().is_some_and(|text| text.ends_with(line)))
    });
    if !at_line(&mut visual, ":4") {
        reveal(&mut visual, "Continue");
        click(&mut visual, "Continue");
    }
    wait(&mut visual, "counters before increment", |visual| at_line(visual, ":4"));
    let mut pointer = None;
    wait(&mut visual, "counter address from the live fixture", |visual| {
        pointer = visual.update(|window, _| window.elements().into_iter()
            .filter_map(|row| row.label().and_then(|label| label.strip_prefix("values = ")).map(str::to_owned))
            .find_map(|value| value.split_whitespace().next().filter(|value| value.starts_with("0x")).map(str::to_owned)));
        pointer.is_some()
    });
    let pointer = pointer.unwrap();
    let address = u64::from_str_radix(pointer.strip_prefix("0x").unwrap(), 16).unwrap();
    assert!(workspace.read_with(cx, |ws, cx| ws.analysis.read(cx).path().is_none()));
    reveal(&mut visual, "live-memory");
    click(&mut visual, "live-memory");
    for (id, value) in [("live-memory-address", pointer.as_str()), ("live-memory-length", "8"), ("live-search-value", "42")] {
        reveal(&mut visual, id);
        click(&mut visual, id);
        visual.update(|window, cx| window.input(value, cx));
    }
    reveal(&mut visual, "live-memory-browse");
    click(&mut visual, "live-memory-browse");
    wait(&mut visual, "live counter bytes", |visual| visual.update(|window, _| {
        window.try_find("live-memory-page-summary").is_some_and(|page| page.label()
            .is_some_and(|summary| summary.starts_with(&format!("{address:#x} · 8 bytes read"))))
    }));
    reveal(&mut visual, ("live-search-format", 4usize));
    click(&mut visual, ("live-search-format", 4usize));
    reveal(&mut visual, "find-live-memory");
    click(&mut visual, "find-live-memory");
    wait(&mut visual, "both counters found", |visual| visual.update(|window, _| {
        window.try_find("live-memory-results").is_some_and(|result| result.label().is_some_and(|label| label.ends_with("2 matches")))
    }));
    reveal(&mut visual, "Continue");
    click(&mut visual, "Continue");
    wait(&mut visual, "counters after increment", |visual| at_line(visual, ":6"));
    reveal(&mut visual, ("live-refine-mode", 1usize));
    click(&mut visual, ("live-refine-mode", 1usize));
    reveal(&mut visual, "refine-live-memory");
    click(&mut visual, "refine-live-memory");
    let hit = ("live-memory-hit", 0usize);
    wait(&mut visual, "refined counter at its original address", |visual| visual.update(|window, _| {
        window.try_find(hit).is_some_and(|button| button.label().is_some_and(|label| {
            label.starts_with(&format!("{address:#x}")) && label.ends_with("42 → 43")
        }))
    }));
    reveal(&mut visual, hit);
    click(&mut visual, hit);
    wait(&mut visual, "opening the matching address", |visual| visual.update(|window, _| {
        window.try_find("live-memory-page-summary").is_some_and(|page| page.label()
            .is_some_and(|summary| summary.starts_with(&format!("{address:#x} · 8 bytes read"))))
    }));
    reveal(&mut visual, "Continue");
    click(&mut visual, "Continue");
    wait(&mut visual, "fixture exit and result cleanup", |visual| visual.update(|window, cx| {
        !debug.read(cx).running() && window.try_find("live-memory-results").is_none()
    }));
}
