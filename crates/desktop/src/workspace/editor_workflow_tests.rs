use std::fs;
use std::io::{BufReader, Cursor};
use std::path::Path;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{Focusable, TestAppContext, VisualTestContext};

use super::{Mode, tests::{click, command, frame, open}};
use crate::editor::FileAction;

fn wait(visual: &mut VisualTestContext, observation: &str, mut check: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !check(visual) {
        assert!(Instant::now() < deadline, "Editor workflow did not reach {observation}");
        frame(visual);
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(visual);
}

fn query(visual: &mut VisualTestContext, text: &str) {
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input(text);
    frame(visual);
}

fn await_label(visual: &mut VisualTestContext, label: &str) {
    wait(visual, label, |visual| visual.update(|window, _| !window.find_all_by_label(label).is_empty()));
}

#[gpui_kit::test]
fn editor_workflow_postlogic(cx: &mut TestAppContext) {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
    let fixture = tempfile::Builder::new().prefix("editor-workflow-").tempdir_in(target).unwrap();
    let root = fixture.path().join("project");
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let nested = root.join("nested");
    let other = root.join("other");
    let new_root = fixture.path().join("different-project");
    for folder in [&nested, &other, &root.join("target"), &new_root] {
        fs::create_dir_all(folder).unwrap();
    }
    let name = "файл с пробелами.rs";
    let relative = format!("nested/{name}");
    let source = nested.join(name);
    let second = other.join(name);
    let original = "\u{feff}let find = 1;\r\n// 🦀find\r\n";
    fs::write(&source, original).unwrap();
    fs::write(&second, "let second = 2;\n").unwrap();
    fs::write(root.join("locked-format.bin"), b"find\0streamneedle").unwrap();
    fs::write(root.join("invalid-utf8.txt"), b"streamneedle\xff").unwrap();
    fs::write(root.join("target/excluded.txt"), "streamneedle").unwrap();
    let chunk = BufReader::new(Cursor::new(&[] as &[u8])).capacity();
    let stream = nested.join("stream boundary.txt");
    fs::write(&stream, format!("{}streamneedle{}", "x".repeat(chunk - 2), "y".repeat(chunk))).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&new_root, nested.join("outside-link")).unwrap();
    fs::write(new_root.join("outside.txt"), "streamneedle").unwrap();
    let (handle, workspace) = open(cx, root.clone());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);

    command(&mut visual, "go to file");
    query(&mut visual, name);
    await_label(&mut visual, &relative);
    await_label(&mut visual, &format!("other/{name}"));
    visual.simulate_keystrokes("enter");
    let first = source.canonicalize().unwrap();
    wait(&mut visual, "the first open source", |visual| visual.update(|_, cx| {
        workspace.read(cx).sources.read(cx).path().as_ref() == Some(&first)
    }));

    command(&mut visual, "search project");
    query(&mut visual, "find");
    await_label(&mut visual, &format!("{relative}:2:5"));
    visual.simulate_keystrokes("down enter");
    frame(&mut visual);
    assert!(visual.update(|window, cx| {
        let sources = workspace.read(cx).sources.read(cx);
        sources.editor_status(cx).is_some_and(|status| status.line == 2 && status.column == 5)
            && sources.focus_handle(cx).contains_focused(window, cx)
    }));

    command(&mut visual, "go to line or column");
    visual.simulate_input("0:2");
    visual.simulate_keystrokes("enter");
    await_label(&mut visual, "Enter a line number starting at 1.");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    command(&mut visual, "go to line or column");
    visual.simulate_input("2:5");
    click(&mut visual, "source-position-go");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).editor_status(cx)
        .is_some_and(|status| status.line == 2 && status.column == 5)));

    command(&mut visual, "replace in source");
    query(&mut visual, "find");
    visual.simulate_keystrokes("tab");
    visual.simulate_input("fresh");
    frame(&mut visual);
    click(&mut visual, "replace-one");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).text(cx)
        .is_some_and(|text| text.matches("fresh").count() == 1 && text.matches("find").count() == 1)));
    click(&mut visual, "replace-all");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    command(&mut visual, "undo source edit");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).text(cx)
        .is_some_and(|text| text.matches("find").count() == 1)));
    command(&mut visual, "redo source edit");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).text(cx)
        .is_some_and(|text| text.matches("fresh").count() == 2)));
    assert_eq!(fs::read(&source).unwrap(), original.as_bytes());

    command(&mut visual, "search project");
    query(&mut visual, "find");
    await_label(&mut visual, "0 matches");
    query(&mut visual, "fresh");
    await_label(&mut visual, "2 matches");
    visual.simulate_keystrokes("enter");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, cx| {
        let sources = workspace.sources.read(cx);
        sources.path().as_ref() == Some(&first) && sources.dirty()
    }));

    let (editor_id, tab_labels) = visual.update(|window, cx| {
        let id = window.focused_input(cx).unwrap().as_editor().unwrap().entity_id();
        (id, window.find_all_by_label(name).len())
    });
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| {
        workspace.file(&FileAction::Source(source.clone()), window, cx);
    }));
    frame(&mut visual);
    wait(&mut visual, "the reopened dirty source", |visual| visual.update(|window, cx| {
        window.try_find("source-status").is_none()
            && window.focused_input(cx).and_then(|input| input.as_editor().cloned())
                .is_some_and(|editor| editor.entity_id() == editor_id)
    }));
    assert_eq!(visual.update(|window, _| window.find_all_by_label(name).len()), tab_labels);
    assert!(workspace.read_with(cx, |workspace, cx| {
        let sources = workspace.sources.read(cx);
        sources.dirty() && sources.text(cx).is_some_and(|text| text == "let fresh = 1;\n// 🦀fresh\n")
    }));
    assert_eq!(fs::read(&source).unwrap(), original.as_bytes());

    command(&mut visual, "go to file");
    query(&mut visual, &format!("other/{name}"));
    await_label(&mut visual, &format!("other/{name}"));
    visual.simulate_keystrokes("enter");
    let second = second.canonicalize().unwrap();
    wait(&mut visual, "the second open source", |visual| visual.update(|_, cx| {
        workspace.read(cx).sources.read(cx).path().as_ref() == Some(&second)
    }));
    command(&mut visual, "previous source tab");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).path().as_ref() == Some(&first)));
    command(&mut visual, "next source tab");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).path().as_ref() == Some(&second)));
    command(&mut visual, "previous source tab");
    command(&mut visual, "duplicate lines down");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).text(cx)
        .is_some_and(|text| text.matches("fresh").count() == 3)));
    command(&mut visual, "undo source edit");
    command(&mut visual, "save source");
    let expected = "\u{feff}let fresh = 1;\r\n// 🦀fresh\r\n";
    wait(&mut visual, "BOM and CRLF on disk", |_| fs::read(&source).is_ok_and(|bytes| bytes == expected.as_bytes()));
    assert!(!workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).dirty()));

    command(&mut visual, "go to file");
    query(&mut visual, "locked-format.bin");
    await_label(&mut visual, "locked-format.bin");
    visual.simulate_keystrokes("enter");
    wait(&mut visual, "binary fallback", |visual| visual.update(|window, _| {
        window.try_find("project-search-open-binary").is_some_and(|button| button.visible())
    }));
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).path().as_ref() == Some(&first)));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);

    command(&mut visual, "search project");
    visual.simulate_input("discarded-request");
    query(&mut visual, "streamneedle");
    await_label(&mut visual, "1 matches");
    await_label(&mut visual, &format!("nested/stream boundary.txt:1:{}", chunk - 1));
    fs::remove_file(&stream).unwrap();
    visual.simulate_keystrokes("enter");
    wait(&mut visual, "the removed hit being rejected", |visual| visual.update(|window, _| {
        window.try_find("project-search-status").is_some_and(|status| status.label()
            .is_some_and(|label| label.starts_with("Could not open result")))
    }));
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).path().as_ref() == Some(&first)));
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| {
        workspace.file(&FileAction::Root(new_root.canonicalize().unwrap()), window, cx);
    }));
    await_label(&mut visual, "The project folder changed. Reopen search.");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    command(&mut visual, "show ade");
    command(&mut visual, "show agent");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.mode == Mode::Ade && workspace.layout().visible("Agent", cx)));
    visual.simulate_input("agent draft");
    command(&mut visual, "show ide");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.mode == Mode::Ide
        && workspace.sources.read(cx).text(cx).is_some_and(|text| text == "let fresh = 1;\n// 🦀fresh\n")));
}
