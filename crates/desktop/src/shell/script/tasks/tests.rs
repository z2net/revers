use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{Entity, KeyBindingContextPredicate, TestAppContext, VisualTestContext, px, size};
use serde_json::{Value, json};

use crate::workspace::tests::{click, frame, open, run_panel};
use crate::keymaps::{
    catalog::{ActionSpec, BindingCandidate, BindingIntent, BindingOrigin, SourceId},
    install::{self, ApplyState, BindingDisposition},
};
use super::{ScriptOutput, Stage, TASK_FILE};

fn wait(visual: &mut VisualTestContext, label: &str, mut check: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !check(visual) {
        assert!(Instant::now() < deadline, "Project task fixture did not reach {label}");
        frame(visual);
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(visual);
}

fn select_command(visual: &mut VisualTestContext, phase: &str, query: &str, label: &str) {
    visual.simulate_keystrokes("secondary-shift-p");
    wait(visual, &format!("{phase}: focused command palette"), |visual| visual.update(|window, _| {
        window.try_find_by_label("Command palette").is_some_and(|field| field.visible() && field.focused() == Some(true))
    }));
    visual.simulate_input(query);
    select_row(visual, phase, label);
    wait(visual, &format!("{phase}: command palette closed"), |visual| visual.update(|window, _| {
        window.try_find_by_label("Command palette").is_none_or(|field| !field.visible())
    }));
}

fn select_row(visual: &mut VisualTestContext, phase: &str, label: &str) {
    wait(visual, &format!("{phase}: selected row {label}"), |visual| visual.update(|window, _| {
        window.find_all_by_label(label).iter().any(|row| row.visible() && row.selected() == Some(true)
            && row.disabled() != Some(true))
    }));
    visual.simulate_keystrokes("enter");
}

fn open_task(visual: &mut VisualTestContext, run: &Entity<ScriptOutput>, phase: &str, label: &str) {
    select_command(visual, phase, "run project task", "Run Project Task…");
    wait(visual, &format!("{phase}: focused task catalogue"), |visual| visual.update(|window, cx| {
        match &run.read(cx).project_tasks.stage {
            Stage::Catalog { .. } => window.try_find_by_label("Project tasks")
                .is_some_and(|field| field.visible() && field.focused() == Some(true)),
            Stage::Message(message) => panic!("{phase}: task catalogue refused: {message}"),
            _ => false,
        }
    }));
    visual.simulate_input(label);
    select_row(visual, phase, label);
    wait(visual, &format!("{phase}: selected task review"), |visual| visual.update(|window, cx| {
        match &run.read(cx).project_tasks.stage {
            Stage::Review(review) => review.definition.label == label && ["confirm-project-task", "cancel-project-task"]
                .iter().all(|id| window.try_find(*id).is_some_and(|button| button.visible())),
            Stage::Message(message) => panic!("{phase}: task review refused: {message}"),
            _ => false,
        }
    }));
}

fn write_tasks(path: &Path, task: &Value, stop: &Value) {
    fs::write(path, format!("[\n  // Project task fixture\n  {task},\n  {stop},\n]\n")).unwrap();
}

#[gpui_kit::test]
#[ignore = "executes only the owned project task fixture via the installed GNU Bash"]
fn project_tasks_local_postlogic(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
    let fixture = tempfile::Builder::new().prefix("project-task-").tempdir_in(target).unwrap();
    let root = fixture.path();
    let work = root.join("working folder");
    fs::create_dir(root.join(".zed")).unwrap();
    fs::create_dir(&work).unwrap();
    let source = work.join("file with 'spaces'.txt");
    fs::write(&source, "selected fixture text").unwrap();
    fs::write(work.join("nearby.txt"), "fixture cwd").unwrap();
    let path = root.join(TASK_FILE);
    let (window, workspace) = open(cx, root.to_owned());
    let run = run_panel(&workspace, cx);
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    visual.simulate_resize(size(px(900.), px(480.)));
    frame(&mut visual);
    visual.update(|window, cx| {
        let candidate = |keys: &str, action: &str, context: &str, argument: Option<Value>, order| {
            let origin = BindingOrigin { source: SourceId::UserKeymap, section: 0, order, span: 0..0 };
            BindingCandidate {
                origin: origin.clone(), keys: keys.into(), context: Some(Arc::from(context)),
                predicate: Some(Arc::new(KeyBindingContextPredicate::parse(context).unwrap())),
                use_key_equivalents: false, source_rank: Some(0),
                intent: BindingIntent::Bind(ActionSpec { name: action.into(), argument, origin }),
            }
        };
        let candidates = [
            candidate("alt-f6", "task::Spawn", "Workspace", Some(json!({ "task_name": "Fixture arguments" })), 0),
            candidate("alt-f7", "task::Rerun", "Workspace", Some(json!({ "reevaluate_context": true })), 1),
            candidate("alt-f8", "revers_keymap::StopRun", "Workspace", None, 2),
            candidate("alt-f9", "menu::Cancel", "ProjectTaskPicker", None, 3),
            candidate("alt-f10", "menu::Confirm", "ProjectTaskPicker", None, 4),
            candidate("alt-f11", "task::Rerun", "Workspace", None, 5),
            candidate("alt-f12", "task::Rerun", "Workspace", Some(json!({ "reevaluate_context": false })), 6),
        ];
        let mut prepared = install::prepare(&candidates, true, cx).unwrap();
        assert!(prepared.outcomes().iter().all(|outcome| matches!(outcome.outcome, BindingDisposition::Bound { .. })));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
    });
    frame(&mut visual);
    select_command(&mut visual, "missing tasks", "run project task", "Run Project Task…");
    wait(&mut visual, "missing tasks", |visual| visual.update(|_, cx| matches!(
        &run.read(cx).project_tasks.stage, Stage::Message(message) if message.contains("has no .zed/tasks.json")
    )));
    click(&mut visual, "cancel-project-task");
    select_command(&mut visual, "fixture Source", "open source", "Open Source");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![source]));
    wait(&mut visual, "the Source tab", |visual| visual.update(|window, _| {
        !window.find_all_by_label("file with 'spaces'.txt").is_empty()
    }));
    visual.simulate_keystrokes("secondary-a");
    let source_editor = visual.update(|window, cx| {
        let editor = window.focused_input(cx).and_then(|input| input.as_editor().cloned())
            .expect("the Source editor has focus before running a task");
        assert_eq!(editor.read(cx).selected_text().to_string(), "selected fixture text");
        editor
    });

    let literal = "' & $(printf wrong > argv-was-evaluated)";
    let long = "long fixture argument ".repeat(64);
    let task = json!({
        "label": "Fixture arguments",
        "command": "test -f nearby.txt || exit 29; printf 'ENV=<%s>\\nSOURCE=<%s>\\n' \"$TASK_FIXTURE\" \"$ZED_RELATIVE_FILE\"; printf 'stderr fixture\\n' >&2; report() { printf 'ARG=<%s>\\n' \"$@\"; exit 23; }; report",
        "args": [literal, "$ZED_SELECTED_TEXT", long],
        "cwd": "working folder",
        "env": {"TASK_FIXTURE": "value ' & $literal"},
    });
    let stop = json!({
        "label": "Fixture child process",
        "command": "(printf ready > child-started; /usr/bin/sleep 3; printf escaped > child-escaped) & wait",
        "cwd": "working folder",
    });
    write_tasks(&path, &task, &stop);
    visual.simulate_keystrokes("alt-f6");
    wait(&mut visual, "imported named task review", |visual| visual.update(|_, cx| matches!(
        &run.read(cx).project_tasks.stage, Stage::Review(review) if review.definition.label == "Fixture arguments"
    )));
    visual.simulate_keystrokes("alt-f10");
    assert!(!run.read_with(cx, |run, _| run.running()), "Picker confirmation must not approve Run");
    click(&mut visual, "cancel-project-task");
    assert!(!run.read_with(cx, |run, _| run.running()));
    assert!(visual.update(|window, cx| {
        window.focused_input(cx).and_then(|input| input.as_editor().cloned()).as_ref() == Some(&source_editor)
            && source_editor.read(cx).selected_text().to_string() == "selected fixture text"
    }), "Cancel should restore the Source editor and its selection");
    open_task(&mut visual, &run, "review after Cancel", "Fixture arguments");
    let replacement = json!({"label": "Fixture arguments", "command": "printf stale > stale-task-ran"});
    write_tasks(&path, &replacement, &stop);
    click(&mut visual, "confirm-project-task");
    wait(&mut visual, "rejected stale review", |visual| visual.update(|_, cx| matches!(
        &run.read(cx).project_tasks.stage, Stage::Message(message) if message.contains("Project tasks changed")
    )));
    assert!(!root.join("stale-task-ran").exists());
    assert!(!run.read_with(cx, |run, _| run.running()));

    write_tasks(&path, &task, &stop);
    open_task(&mut visual, &run, "review after stale definition", "Fixture arguments");
    click(&mut visual, "confirm-project-task");
    wait(&mut visual, "fixture exit code", |visual| visual.update(|_, cx| run.read(cx).status == "Exited (code 23)"));
    let output = run.read_with(cx, |run, cx| run.editor.as_ref().unwrap().read(cx).text().to_string());
    assert!(output.contains("ENV=<value ' & $literal>"));
    assert!(output.contains("SOURCE=<working folder/file with 'spaces'.txt>"));
    assert!(output.contains("stderr fixture"));
    assert!(output.contains(&format!("ARG=<{literal}>")));
    assert!(output.contains("ARG=<selected fixture text>"));
    assert!(!work.join("argv-was-evaluated").exists());

    visual.simulate_keystrokes("alt-f11");
    wait(&mut visual, "unchanged rerun review", |visual| visual.update(|_, cx| matches!(
        &run.read(cx).project_tasks.stage, Stage::Review(review) if review.definition.label == "Fixture arguments"
    )));
    assert!(!run.read_with(cx, |run, _| run.running()));
    click(&mut visual, "cancel-project-task");

    let updated = json!({"label": "Fixture arguments", "command": "printf 'fresh repeat'", "cwd": "working folder"});
    write_tasks(&path, &updated, &stop);
    visual.simulate_keystrokes("alt-f12");
    wait(&mut visual, "refused rerun after effective command changed", |visual| visual.update(|_, cx| matches!(
        &run.read(cx).project_tasks.stage, Stage::Message(message) if message.contains("previous launch")
    )));
    assert!(!run.read_with(cx, |run, _| run.running()));
    visual.simulate_keystrokes("alt-f7");
    wait(&mut visual, "updated repeat review", |visual| visual.update(|_, cx| matches!(
        &run.read(cx).project_tasks.stage, Stage::Review(review) if review.definition.command == "printf 'fresh repeat'"
    )));
    assert!(!run.read_with(cx, |run, _| run.running()));
    click(&mut visual, "confirm-project-task");
    wait(&mut visual, "confirmed repeat output", |visual| visual.update(|_, cx| {
        let run = run.read(cx);
        !run.running() && run.editor.as_ref().is_some_and(|editor| editor.read(cx).text() == "fresh repeat")
    }));

    open_task(&mut visual, &run, "review of second task", "Fixture child process");
    click(&mut visual, "confirm-project-task");
    wait(&mut visual, "owned child startup and visible Stop", |visual| work.join("child-started").is_file()
        && visual.update(|window, _| window.try_find("stop-script").is_some_and(|button| button.visible())));
    visual.simulate_keystrokes("alt-f8");
    wait(&mut visual, "owned tree stop", |visual| visual.update(|_, cx| {
        let run = run.read(cx);
        !run.running() && run.status.starts_with("Stopped")
    }));
    std::thread::sleep(Duration::from_secs(3));
    assert!(!work.join("child-escaped").exists());
    select_command(&mut visual, "after Stop", "run project task", "Run Project Task…");
    wait(&mut visual, "task catalogue after Stop", |visual| visual.update(|window, _| {
        window.try_find_by_label("Project tasks").is_some_and(|field| field.visible() && field.focused() == Some(true))
    }));
    visual.simulate_keystrokes("alt-f9");
    wait(&mut visual, "imported picker cancel", |visual| visual.update(|_, cx| matches!(
        &run.read(cx).project_tasks.stage, Stage::Idle
    )));
}
