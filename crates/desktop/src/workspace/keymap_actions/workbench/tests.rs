use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::test::TestQueryExt;
use gpui_kit::{ElementId, KeyBindingContextPredicate, Modifiers, Role, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use crate::keymaps::{
    catalog::{ActionSpec, BindingCandidate, BindingIntent, BindingOrigin, SourceId},
    install::{self, ApplyState, BindingDisposition},
};
use crate::workspace::{palette::WorkbenchCommand, tests::{frame, open}};

#[gpui_kit::test]
fn imported_workbench_tabs_and_picker_actions_use_the_live_owner(cx: &mut TestAppContext) {
    let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
    let folder = tempfile::Builder::new().prefix("workbench-bindings-").tempdir_in(target).unwrap();
    std::fs::write(folder.path().join("first.txt"), "needle").unwrap();
    std::fs::write(folder.path().join("second.txt"), "second file").unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    let bind = |keys: &str, action: &str, argument: Option<Value>, context: &str, order| {
        let origin = BindingOrigin { source: SourceId::UserKeymap, section: 0, order, span: 0..0 };
        BindingCandidate {
            origin: origin.clone(), keys: keys.into(), context: Some(Arc::from(context)),
            predicate: Some(Arc::new(KeyBindingContextPredicate::parse(context).unwrap())),
            use_key_equivalents: false, source_rank: Some(0),
            intent: BindingIntent::Bind(ActionSpec { name: action.into(), argument, origin }),
        }
    };
    let bindings = [
        bind("alt-f8", "pane::ActivateItem", Some(json!(0)), "Pane", 0),
        bind("alt-f9", "pane::ActivateItem", Some(json!(99)), "Pane", 1),
        bind("alt-f10", "pane::AlternateFile", None, "Pane", 2),
        bind("f8", "menu::Cancel", None, "CommandPalette", 3),
        bind("ctrl-f8", "menu::Cancel", None, "Picker > Editor", 4),
        bind("alt-f11", "search::ReplaceNext", None, "BufferSearchBar", 5),
        bind("alt-f12", "search::ReplaceAll", None, "BufferSearchBar", 6),
        bind("alt-o", "workspace::Open", Some(json!({"create_new_window": false})), "Workspace", 7),
        bind("alt-shift-o", "workspace::Open", Some(json!({"create_new_window": true})), "Workspace", 8),
        bind("j", "vim::MenuSelectNext", None, "ProjectPanel && not_editing", 9),
        bind("k", "vim::MenuSelectPrevious", None, "ProjectPanel && not_editing", 10),
        bind("-", "project_panel::SelectParent", None, "ProjectPanel && not_editing", 11),
        bind("escape", "vim::ToggleProjectPanelFocus", None, "ProjectPanel && not_editing", 12),
        bind("ctrl-h", "editor::Backspace", None, "Picker > Editor", 13),
        bind("ctrl-u", "editor::DeleteToBeginningOfLine", None, "Picker > Editor", 14),
        bind("ctrl-w", "editor::DeleteToPreviousWordStart", None, "Picker > Editor", 15),
        bind("alt-f7", "project_search::ToggleFocus", None, "ProjectSearchBar && !in_replace", 16),
        bind("alt-f7", "project_search::ToggleFocus", None, "ProjectSearchView", 17),
        bind("alt-e", "buffer_search::UseSelectionForFind", None, "Editor", 18),
        bind("enter", "project_panel::OpenPermanent", None, "ProjectPanel && not_editing", 19),
        bind("t", "project_panel::OpenPermanent", None, "ProjectPanel && not_editing", 20),
        bind("alt-f6", "project_panel::OpenContextMenu", None, "ProjectPanel", 21),
        bind("ctrl-p", "file_finder::Toggle", None, "FileFinder || (FileFinder > Picker > Editor)", 22),
        bind("ctrl-shift-p", "file_finder::SelectPrevious", None,
            "FileFinder || (FileFinder > Picker > Editor) || (FileFinder > Picker > menu)", 23),
        bind("alt-j", "menu::SelectNext", None, "Picker > Editor", 24),
        bind("alt-k", "menu::SelectPrevious", None, "Picker > Editor", 25),
    ];
    visual.update(|window, cx| {
        let mut prepared = install::prepare(&bindings, true, cx).unwrap();
        assert!(prepared.outcomes()[..7].iter().all(|row| matches!(row.outcome, BindingDisposition::Bound { .. })));
        if cfg!(any(target_os = "windows", target_os = "linux", target_os = "macos")) {
            assert!(matches!(prepared.outcomes()[7].outcome, BindingDisposition::Bound { .. }));
        }
        assert!(matches!(prepared.outcomes()[8].outcome, BindingDisposition::Unsupported(_)));
        assert!(prepared.outcomes()[9..18].iter().all(|row| matches!(row.outcome, BindingDisposition::Bound { .. })));
        assert!(matches!(prepared.outcomes()[18].outcome, BindingDisposition::Unsupported(_)));
        assert!(prepared.outcomes()[19..].iter().all(|row| matches!(row.outcome, BindingDisposition::Bound { .. })));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
    });
    frame(&mut visual);
    let execute = |visual: &mut VisualTestContext, command| {
        visual.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.execute(command, window, cx)));
        frame(visual);
    };
    let text = |cx: &TestAppContext| workspace.read_with(cx, |workspace, cx| {
        workspace.sources.read(cx).text(cx).unwrap().to_string()
    });
    let search_input_value = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            let field = window.focused_input(cx).expect("the search panel has a focused input");
            field.as_input().expect("the focus is on a single-line search field").read(cx).value().to_string()
        })
    };
    // Reveal the existing index-zero tab regardless of the configured startup page.
    execute(&mut visual, WorkbenchCommand::Source);
    assert_eq!(text(cx), "");
    visual.simulate_input("first dirty source");
    assert_eq!(text(cx), "first dirty source");
    execute(&mut visual, WorkbenchCommand::NewSource);
    visual.simulate_input("second dirty dirty source");
    assert_eq!(text(cx), "second dirty dirty source");
    visual.simulate_keystrokes("alt-f8");
    frame(&mut visual);
    assert_eq!(text(cx), "first dirty source");
    visual.simulate_keystrokes("alt-f9");
    assert_eq!(text(cx), "first dirty source");
    visual.simulate_keystrokes("alt-f10");
    frame(&mut visual);
    assert_eq!(text(cx), "second dirty dirty source");

    execute(&mut visual, WorkbenchCommand::Palette);
    visual.simulate_input("find");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("Command palette").value() == Some("find")));
    visual.simulate_keystrokes("f8");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("Command palette").value() == Some("")));
    visual.simulate_keystrokes("f8");
    frame(&mut visual);
    assert!(visual.update(|window, cx| window.active_dialog(cx).is_none()));
    execute(&mut visual, WorkbenchCommand::FindFile);
    assert!(visual.update(|window, cx| window.active_dialog(cx).is_some()));
    visual.simulate_input("alpha beta");
    frame(&mut visual);
    visual.simulate_keystrokes("ctrl-w");
    assert_eq!(search_input_value(&mut visual), "alpha ");
    visual.simulate_keystrokes("ctrl-h");
    assert_eq!(search_input_value(&mut visual), "alpha");
    visual.simulate_keystrokes("ctrl-u");
    assert_eq!(search_input_value(&mut visual), "");

    visual.update(|window, _| window.activate_window());
    frame(&mut visual);
    visual.simulate_input("txt");
    frame(&mut visual);
    let selected = |visual: &mut VisualTestContext, label: &str| {
        visual.update(|window, cx| {
            assert!(window.is_window_active() && window.active_dialog(cx).is_some());
            let stack = window.context_stack();
            assert!(stack.iter().any(|context| context.contains("FileFinder")));
            assert!(stack.iter().any(|context| context.contains("PickerQuery")));

            let query = window.find_by_label("Project search query");
            assert!(query.visible() && query.focused() == Some(true));
            let dialog = query.path().iter().rposition(|id| {
                matches!(id, ElementId::NamedInteger(name, _) if name.as_ref() == "dialog-instance")
            }).expect("the focused File Finder query belongs to a dialog");
            let scope = &query.path()[..=dialog];

            let mut matches = window.find_all_by_label(label).into_iter()
                .filter(|item| item.visible() && item.path().starts_with(scope));
            let item = matches.next().expect("the named result is visible in File Finder");
            assert!(matches.next().is_none(), "duplicate File Finder result label {label}");
            let row = window.find_all_by_role(Role::ListItem).into_iter()
                .filter(|row| row.path().starts_with(scope) && item.path().starts_with(row.path())
                    && row.path().len() < item.path().len())
                .max_by_key(|row| row.path().len())
                .expect("Kit puts the label inside the File Finder result row");
            row.visible() && row.selected() == Some(true)
        })
    };
    assert!(selected(&mut visual, "first.txt"));
    visual.simulate_keystrokes("alt-j");
    frame(&mut visual);
    assert!(selected(&mut visual, "second.txt"));
    visual.simulate_keystrokes("alt-k");
    frame(&mut visual);
    assert!(selected(&mut visual, "first.txt"));
    assert_eq!(search_input_value(&mut visual), "txt");
    visual.simulate_modifiers_change(Modifiers::control());
    visual.simulate_keystrokes("ctrl-p");
    frame(&mut visual);
    assert!(selected(&mut visual, "second.txt"));
    visual.simulate_keystrokes("ctrl-p");
    frame(&mut visual);
    assert!(selected(&mut visual, "first.txt"));
    visual.simulate_keystrokes("ctrl-f8");
    frame(&mut visual);
    assert!(visual.update(|window, cx| window.active_dialog(cx).is_none()));
    visual.simulate_modifiers_change(Modifiers::none());
    frame(&mut visual);
    assert!(visual.update(|window, cx| window.active_dialog(cx).is_none()));
    assert_eq!(text(cx), "second dirty dirty source");

    execute(&mut visual, WorkbenchCommand::FindProjectText);
    visual.simulate_keystrokes("alt-f7");
    assert_eq!(search_input_value(&mut visual), "");
    visual.simulate_input("needle");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("1 matches").visible()));
    visual.simulate_keystrokes("alt-f7");
    frame(&mut visual);
    assert!(visual.update(|window, cx| window.focused_input(cx).is_none()
        && window.context_stack().iter().any(|context| context.contains("ProjectSearchResults"))));
    visual.simulate_keystrokes("alt-f7");
    frame(&mut visual);
    assert_eq!(search_input_value(&mut visual), "needle");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert!(visual.update(|window, cx| window.active_dialog(cx).is_none()));

    use crate::editor::EditorCommand;
    execute(&mut visual, WorkbenchCommand::EditSource(EditorCommand::Find));
    visual.simulate_input("dirty");
    frame(&mut visual);
    assert_eq!(search_input_value(&mut visual), "dirty");
    visual.simulate_keystrokes("alt-f11");
    assert_eq!(text(cx), "second dirty dirty source");
    execute(&mut visual, WorkbenchCommand::EditSource(EditorCommand::Replace));
    assert_eq!(search_input_value(&mut visual), "dirty");
    visual.simulate_keystrokes("tab");
    frame(&mut visual);
    assert_eq!(search_input_value(&mut visual), "");
    visual.simulate_input("clean");
    frame(&mut visual);
    assert_eq!(search_input_value(&mut visual), "clean");
    visual.simulate_keystrokes("alt-f11");
    frame(&mut visual);
    let replaced = text(cx);
    assert_eq!(replaced.matches("clean").count(), 1);
    assert_eq!(replaced.matches("dirty").count(), 1);
    visual.simulate_keystrokes("alt-f12");
    frame(&mut visual);
    assert_eq!(text(cx), "second clean clean source");

    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    execute(&mut visual, WorkbenchCommand::ToggleFilesFocus);
    visual.simulate_keystrokes("j j j k - alt-f6");
    frame(&mut visual);
    visual.update(|window, _| {
        assert!(window.context_stack().iter().any(|context| context.contains("PopupMenu")));
        assert!(window.find_all_by_label("Open Folder…").iter().any(|node| node.visible()));
        assert!(window.find_all_by_label("Open in Hex").iter().all(|node| !node.visible()));
    });
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    visual.simulate_keystrokes("j alt-f6");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("Open in Hex").visible()));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    visual.simulate_keystrokes("t");
    frame(&mut visual);
    assert_eq!(text(cx), "needle");
    execute(&mut visual, WorkbenchCommand::ToggleFilesFocus);
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert!(visual.update(|window, cx| window.focused_input(cx).is_some_and(|field| field.as_editor().is_some())));

    execute(&mut visual, WorkbenchCommand::FindFile);
    visual.simulate_input("txt");
    frame(&mut visual);
    assert!(selected(&mut visual, "first.txt"));
    visual.simulate_modifiers_change(Modifiers::control() | Modifiers::shift());
    visual.simulate_keystrokes("ctrl-shift-p");
    frame(&mut visual);
    assert!(selected(&mut visual, "second.txt"));
    assert_eq!(text(cx), "needle");
    visual.simulate_modifiers_change(Modifiers::none());
    frame(&mut visual);
    assert!(visual.update(|window, cx| window.active_dialog(cx).is_none()));
    assert_eq!(text(cx), "second file");
}
