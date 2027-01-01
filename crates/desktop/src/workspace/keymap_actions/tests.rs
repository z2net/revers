use std::{cell::Cell, sync::Arc, time::{Duration, Instant}};

use gpui_kit::base::Root;
use gpui_kit::component::WindowExt;
use gpui_kit::test::TestQueryExt;
use gpui_kit::{AppContext, KeyBindingContextPredicate, KeyContext, Keystroke, Modifiers, TestAppContext, VisualTestContext};
use serde_json::Value;

use crate::editor::keymap::{ClipboardPolicy, EditorModeProfile, activate_editor_profile};
use crate::keymaps::{
    catalog::{ActionSpec, BindingCandidate, BindingIntent, BindingOrigin, SourceId},
    install::{self, ApplyState, BindingDisposition},
};
use crate::workspace::{Workspace, tests::{frame, open}};

fn bind(keys: &str, action: &str, argument: Option<Value>, order: usize) -> BindingCandidate {
    let origin = BindingOrigin { source: SourceId::UserKeymap, section: 0, order, span: 0..0 };
    BindingCandidate {
        origin: origin.clone(), keys: keys.into(), context: Some(Arc::from("Workspace")),
        predicate: Some(Arc::new(KeyBindingContextPredicate::parse("Workspace").unwrap())),
        use_key_equivalents: false, source_rank: Some(0),
        intent: BindingIntent::Bind(ActionSpec { name: action.into(), argument, origin }),
    }
}

#[gpui_kit::test]
fn typed_source_sequences_preserve_args_focus_and_validate_before_dispatch(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    let candidates = [
        bind("alt-f8", "action::Sequence", Some(serde_json::json!([
            ["editor::MoveToBeginningOfLine", { "stop_at_indent": true, "stop_at_soft_wraps": false }],
            ["action::Sequence", [null, "editor::SelectRight", "editor::Cut"]]
        ])), 0),
        bind("alt-f9", "action::Sequence", Some(serde_json::json!(["editor::SelectAll", "editor::GoToDefinition"])), 1),
        bind("alt-f10", "action::Sequence", Some(serde_json::json!([null, ["action::Sequence", []]])), 2),
    ];
    visual.update(|window, cx| {
        let mut prepared = install::prepare(&candidates, false, cx).unwrap();
        assert!(matches!(prepared.outcomes()[0].outcome, BindingDisposition::Bound { .. }));
        assert!(matches!(prepared.outcomes()[1].outcome, BindingDisposition::Unsupported(_)));
        assert!(matches!(prepared.outcomes()[2].outcome, BindingDisposition::Unsupported(_)));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
        let comparison = ["Workbench", "SourcePane", "SourceComparison", "Input mode=editor"]
            .map(|context| KeyContext::parse(context).unwrap());
        let keys = [Keystroke::parse("alt-f8").unwrap()];
        let keymap = cx.key_bindings();
        let (actions, _) = keymap.borrow().bindings_for_input(&keys, &comparison);
        assert!(actions.iter().all(|binding| binding.action().name() != "action::Sequence"));
    });
    frame(&mut visual);
    let read = |cx: &TestAppContext| workspace.read_with(cx, |workspace, cx| {
        let sources = workspace.sources.read(cx);
        (sources.text(cx).unwrap().to_string(), sources.editor_status(cx).unwrap().column)
    });
    visual.simulate_input("  abc");
    let original = read(cx);
    visual.simulate_keystrokes("alt-f9 alt-f10");
    assert_eq!(read(cx), original);
    visual.simulate_keystrokes("alt-f8");
    assert_eq!(read(cx), ("  bc".to_owned(), 3));
}

#[gpui_kit::test]
fn keymap_context_keeps_known_absence_and_exact_menu_ownership(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (handle, _) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    let candidate = |keys, context: &str, order| {
        let mut candidate = bind(keys, "menu::SelectNext", None, order);
        candidate.context = Some(Arc::from(context));
        candidate.predicate = Some(Arc::new(KeyBindingContextPredicate::parse(context).unwrap()));
        candidate
    };
    let mut files = candidate("space", "ProjectPanel && not_editing", 3);
    if let BindingIntent::Bind(action) = &mut files.intent {
        action.name = "project_panel::Open".into();
    }
    let search = |keys, context, order| {
        let mut row = candidate(keys, context, order);
        if let BindingIntent::Bind(action) = &mut row.intent {
            action.name = "project_search::ToggleFocus".into();
        }
        row
    };
    let candidates = [
        candidate("f8", "GitPanel && (ChangesList || HistoryList) && !GitBranchSelector && !GitRepositorySelector", 0),
        candidate("f9", "GitPanel && GitBranchSelector", 1),
        candidate("f10", "GitPanel && !MyUnregisteredContext", 2),
        files,
        search("f11", "ProjectSearchBar && !in_replace", 4),
        search("f12", "ProjectSearchBar && in_replace", 5),
        search("alt-f11", "BufferSearchBar && !in_replace", 6),
        search("alt-f12", "!(ProjectSearchBar && in_replace)", 7),
        search("shift-f11", "ProjectSearchBar || (Editor && !in_replace)", 8),
    ];
    let named = |keys, action: &str, context, order| {
        let mut row = candidate(keys, context, order);
        if let BindingIntent::Bind(spec) = &mut row.intent {
            spec.name = action.into();
        }
        row
    };
    let mut unbind = candidate("alt-f9", "Picker > Editor", 13);
    if let BindingIntent::Bind(spec) = &unbind.intent {
        unbind.intent = BindingIntent::Unbind(spec.clone());
    }
    let mut null = candidate("alt-f10", "Picker > Editor", 14);
    null.intent = BindingIntent::Null;
    let finder_context = "FileFinder || (FileFinder > Picker > Editor)";
    let mut unbind_repeat = named("alt-p", "file_finder::Toggle", finder_context, 23);
    if let BindingIntent::Bind(spec) = &unbind_repeat.intent {
        unbind_repeat.intent = BindingIntent::Unbind(spec.clone());
    }
    let focus_rows = [
        candidate("alt-f6", "Picker > Editor", 9),
        named("alt-f7", "menu::Cancel", "Picker > Editor", 10),
        candidate("alt-f9", "FileFinder || CommandPalette", 11),
        candidate("alt-f10", "FileFinder || CommandPalette", 12),
        unbind,
        null,
        named("alt-f8", "menu::SecondaryConfirm", "Picker > Editor", 15),
        named("alt-f8", "search::ToggleReplace", "ProjectSearchBar", 16),
        named("alt-f8", "search::ToggleRegex", "ProjectSearchView", 17),
        named("alt-f8", "editor::SignatureHelpNext", "Editor && showing_signature_help", 18),
        named("alt-f8", "editor::SignatureHelpPrevious", "Editor && showing_signature_help", 19),
        named("alt-f8", "search::ToggleRegex", "ProjectSearchBar || BufferSearchBar", 20),
        named("alt-p", "file_finder::Toggle", "Workspace", 21),
        named("alt-p", "file_finder::Toggle", finder_context, 22),
        unbind_repeat,
    ];
    visual.update(|window, cx| {
        use super::BindingReason::{UnreachableContext, UnrepresentableContext, Unsupported};
        let mut prepared = install::prepare(&candidates, false, cx).unwrap();
        assert!(matches!(prepared.outcomes()[0].outcome, BindingDisposition::Bound { .. }));
        assert!(matches!(prepared.outcomes()[1].outcome, BindingDisposition::Unsupported(UnreachableContext(_))));
        assert!(matches!(prepared.outcomes()[2].outcome, BindingDisposition::Unsupported(UnrepresentableContext(_))));
        assert!(matches!(prepared.outcomes()[3].outcome, BindingDisposition::Bound { .. }));
        assert!(matches!(prepared.outcomes()[4].outcome, BindingDisposition::Bound { .. }));
        assert!(matches!(prepared.outcomes()[5].outcome, BindingDisposition::Unsupported(UnreachableContext(_))));
        for outcome in &prepared.outcomes()[6..] {
            assert!(matches!(outcome.outcome, BindingDisposition::Unsupported(UnrepresentableContext(_))));
        }
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
        let keys = [Keystroke::parse("f8").unwrap()];
        let map = cx.key_bindings();
        let resolves = |leaf| {
            let stack = ["Workbench", leaf].map(|context| KeyContext::parse(context).unwrap());
            map.borrow().bindings_for_input(&keys, &stack).0.first().map(|binding| binding.action().name())
        };
        assert_eq!(resolves("GitPanel ChangesList KeymapMenuNext"), Some("menu::SelectNext"));
        assert_ne!(resolves("GitPanel ChangesList"), Some("menu::SelectNext"));
        let space = [Keystroke::parse("space").unwrap()];
        let stack = ["Workbench", "ProjectFiles not_editing"].map(|context| KeyContext::parse(context).unwrap());
        assert_eq!(map.borrow().bindings_for_input(&space, &stack).0.first().map(|binding| binding.action().name()),
            Some("project_panel::Open"));
        let editing = ["Workbench", "ProjectFiles", "Input"].map(|context| KeyContext::parse(context).unwrap());
        assert!(!map.borrow().bindings_for_input(&space, &editing).0.iter()
            .any(|binding| binding.action().name() == "project_panel::Open"));
        let project = ["Workbench", "ProjectSearchBar", "Input"].map(|context| KeyContext::parse(context).unwrap());
        let buffer = ["Workbench", "SearchPanel", "Input"].map(|context| KeyContext::parse(context).unwrap());
        let toggle = [Keystroke::parse("f11").unwrap()];
        assert_eq!(map.borrow().bindings_for_input(&toggle, &project).0.first().map(|binding| binding.action().name()),
            Some("project_search::ToggleFocus"));
        assert!(map.borrow().bindings_for_input(&toggle, &buffer).0.is_empty());

        let mut prepared = install::prepare(&focus_rows, false, cx).unwrap();
        let outcomes = prepared.outcomes();
        assert!(outcomes[..4].iter().all(|row| matches!(row.outcome, BindingDisposition::Bound { .. })));
        assert!(matches!(outcomes[4].outcome, BindingDisposition::Unbind));
        assert!(matches!(outcomes[5].outcome, BindingDisposition::Null));
        assert!(outcomes[6..11].iter().all(|row| matches!(row.outcome, BindingDisposition::Unsupported(Unsupported(_)))));
        assert!(matches!(outcomes[11].outcome, BindingDisposition::Bound { .. }));
        assert!(outcomes[12..15].iter().all(|row| row.canonical == Some("revers_keymap::FindFile")));
        assert!(matches!(outcomes[13].outcome, BindingDisposition::Bound { .. }));
        assert!(matches!(outcomes[14].outcome, BindingDisposition::Unbind));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
        let map = cx.key_bindings();
        let match_key = |key: &'static str, contexts: &[&str]| {
            let keys = [Keystroke::parse(key).unwrap()];
            let stack = contexts.iter().map(|node| KeyContext::parse(node).unwrap()).collect::<Vec<_>>();
            map.borrow().bindings_for_input(&keys, &stack).0.first().map(|binding| binding.action().name())
        };
        let finder = ["FileFinder", "PickerQuery KeymapMenuNext KeymapMenuCancel", "Input"];
        let palette = ["CommandPalette KeymapMenuNext KeymapMenuCancel", "Input"];
        assert_eq!(match_key("alt-f6", &finder), Some("menu::SelectNext"));
        assert_eq!(match_key("alt-f7", &finder), Some("menu::Cancel"));
        assert_eq!(match_key("alt-f6", &["FileFinder", "PickerQuery", "Input"]), None);
        for key in ["alt-f6", "alt-f7", "alt-f9", "alt-f10"] {
            assert_eq!(match_key(key, &["PermissionDialog", "Input"]), None);
        }
        for key in ["alt-f9", "alt-f10"] {
            assert_eq!(match_key(key, &finder), None);
            assert_eq!(match_key(key, &palette), Some("menu::SelectNext"));
        }
        assert_eq!(match_key("alt-f8", &["SearchPanel", "Input"]), Some("search::ToggleRegex"));
        assert_eq!(match_key("alt-f8", &["ProjectSearchBar", "Input"]), None);
        assert_eq!(match_key("alt-p", &["Workbench"]), Some("revers_keymap::FindFile"));
        assert_eq!(match_key("alt-p", &finder), None);
    });
}

#[gpui_kit::test]
fn imported_source_keys_match_kit_focus_and_preserve_modal_and_search_input(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    let source_binding = |keys, action, context, order| {
        let mut candidate = bind(keys, action, None, order);
        candidate.context = Some(Arc::from(context));
        candidate.predicate = Some(Arc::new(KeyBindingContextPredicate::parse(context).unwrap()));
        candidate
    };
    let editor = if cfg!(target_os = "windows") { "Editor && mode == full && os == windows" } else { "Editor && mode == full" };
    let mut indented_start = source_binding("secondary-shift-a", "editor::MoveToBeginningOfLine", editor, 7);
    if let BindingIntent::Bind(action) = &mut indented_start.intent {
        action.argument = Some(serde_json::json!({"stop_at_indent": true, "stop_at_soft_wraps": false}));
    }
    let mut bindings = [
        source_binding("secondary-a", "editor::MoveToBeginningOfLine", editor, 0),
        source_binding("secondary-f", "buffer_search::Deploy", "Editor", 1),
        source_binding("backspace", "editor::Backspace", "Editor", 2),
        source_binding("enter", "editor::Newline", "Editor", 3),
        source_binding("h", "vim::Left", "VimControl && !menu", 4),
        source_binding("i", "vim::InsertBefore", "VimControl && !menu && !BufferSearchBar", 5),
        source_binding("escape", "vim::NormalBefore", "Editor && vim_mode == insert && !showing_completions", 6),
        indented_start,
    ];
    for candidate in &mut bindings[2..4] {
        candidate.source_rank = Some(3);
    }
    visual.update(|window, cx| {
        let mut profile = install::prepare(&bindings, false, cx).unwrap();
        assert!(profile.outcomes().iter().all(|row| matches!(row.outcome, BindingDisposition::Bound { .. })));
        assert_eq!(install::apply(&mut profile, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
    });
    frame(&mut visual);
    let text = |cx: &TestAppContext| workspace.read_with(cx, |workspace, cx| {
        workspace.sources.read(cx).text(cx).unwrap().to_string()
    });
    let column = |cx: &TestAppContext| workspace.read_with(cx, |workspace, cx| {
        workspace.sources.read(cx).editor_status(cx).unwrap().column
    });
    visual.simulate_input("abc");
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("Z");
    assert_eq!(text(cx), "Zabc", "imported movement must beat Kit select-all in the source editor");
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("  ");
    visual.simulate_keystrokes("end secondary-shift-a");
    assert_eq!(column(cx), 3, "the imported motion stops at the indentation boundary");
    visual.simulate_keystrokes("secondary-shift-a");
    assert_eq!(column(cx), 1, "repeating the motion reaches the logical line start");
    visual.simulate_keystrokes("delete delete");
    assert_eq!(text(cx), "Zabc");

    visual.simulate_keystrokes("secondary-f");
    frame(&mut visual);
    visual.update(|window, cx| {
        let focus = window.focused(cx).unwrap();
        assert!(window.context_stack().iter().any(|context| context.contains("SearchPanel")));
        assert!(window.highest_precedence_binding_for_action_in(&gpui_kit::component::input::SelectAll, &focus).is_some());
    });
    visual.simulate_input("old");
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("abc");
    assert_eq!(text(cx), "Zabc");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert!(visual.update(|window, _| !window.context_stack().iter().any(|context| context.contains("SearchPanel"))));

    cx.update(|cx| activate_editor_profile(EditorModeProfile::Vim, ClipboardPolicy::Never, cx));
    frame(&mut visual);
    visual.simulate_keystrokes("end");
    let end = column(cx);
    visual.simulate_keystrokes("h");
    assert_eq!(column(cx) + 1, end, "VimControl && !menu must dispatch the upstream left motion");
    visual.simulate_keystrokes("i");
    visual.simulate_input("Q");
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.context_stack().iter().any(|context| context.contains("VimControl"))));
    let normal_text = text(cx);
    assert!(normal_text.contains('Q'), "explicit Insert must allow normal input before Escape");
    visual.simulate_keystrokes("backspace enter");
    assert_eq!(text(cx), normal_text, "Kit fallback changed buffer text in Vim Normal");

    visual.simulate_keystrokes("i");
    visual.simulate_keystrokes("enter");
    assert!(text(cx).contains('\n'), "Enter must continue to work in Vim Insert");
}

#[gpui_kit::test]
fn keyboard_profile_masks_incompatible_fallback_and_waits_for_another_window(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (main, workspace) = open(cx, folder.path().to_owned());
    let root = folder.path().to_owned();
    let other = cx.add_window(|window, cx| {
        let view = cx.new(|cx| Workspace::new(root, window, cx));
        Root::new(view, window, cx)
    });
    let mut visual = VisualTestContext::from_window(main.into(), cx);
    let mut second = VisualTestContext::from_window(other.into(), cx);
    frame(&mut visual);
    frame(&mut second);
    let initial_len = cx.update(|cx| cx.key_bindings().borrow().bindings().count());
    visual.simulate_input("unsaved selection");

    let imported = [
        bind("secondary-w", "vendor::UnavailableClose", None, 0),
        bind("secondary-k secondary-f", "file_finder::Toggle", None, 1),
    ];
    visual.update(|window, cx| {
        let mut prepared = install::prepare(&imported, true, cx).unwrap();
        assert!(matches!(prepared.outcomes()[0].outcome, BindingDisposition::Unsupported(_)));
        assert!(matches!(prepared.outcomes()[1].outcome, BindingDisposition::Bound { .. }));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
    });
    frame(&mut visual);
    frame(&mut second);

    visual.simulate_keystrokes("secondary-w");
    frame(&mut visual);
    assert!(cx.pending_prompt().is_none());
    assert!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).dirty()));

    second.simulate_keystrokes("secondary-k");
    assert!(second.update(|window, _| window.has_pending_keystrokes()));
    let persist = Cell::new(0);
    let mut reset = visual.update(|_, cx| install::prepare_default(cx).unwrap());
    visual.update(|window, cx| {
        assert_eq!(install::apply(&mut reset, window, cx, || { persist.set(1); Ok(()) }).unwrap(),
            ApplyState::WaitingForPendingInput);
    });
    assert_eq!(persist.get(), 0);
    second.simulate_keystrokes("secondary-f");
    frame(&mut second);
    assert!(second.update(|window, cx| window.active_dialog(cx).is_some()));
    second.simulate_keystrokes("escape");
    frame(&mut second);

    visual.update(|window, cx| {
        assert_eq!(install::apply(&mut reset, window, cx, || { persist.set(1); Ok(()) }).unwrap(), ApplyState::Applied);
    });
    assert_eq!(persist.get(), 1);
    assert_eq!(cx.update(|cx| cx.key_bindings().borrow().bindings().count()), initial_len);
    frame(&mut visual);
    visual.simulate_keystrokes("secondary-w");
    frame(&mut visual);
    assert_eq!(cx.pending_prompt().unwrap().0, "Discard edits?");
    cx.simulate_prompt_answer("Cancel");
    frame(&mut visual);
    assert!(cx.pending_prompt().is_none());
    workspace.read_with(cx, |workspace, cx| {
        let sources = workspace.sources.read(cx);
        assert!(sources.dirty());
        assert_eq!(sources.text(cx).unwrap().to_string(), "unsaved selection");
    });
}

#[gpui_kit::test]
fn imported_open_files_and_recent_tabs_use_live_source_history(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let paths = ["first.rs", "second.rs", "third.rs"].map(|file| folder.path().join(file));
    for path in &paths { std::fs::write(path, "fn fixture() {}").unwrap(); }
    let (handle, workspace) = open(cx, folder.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let imported = [
        bind("secondary-o", "workspace::OpenFiles", None, 0),
        bind("ctrl-tab", "tab_switcher::Toggle", None, 1),
        bind("ctrl-shift-tab", "tab_switcher::Toggle", Some(serde_json::json!({"select_last": true})), 2),
    ];
    visual.update(|window, cx| {
        let mut prepared = install::prepare(&imported, false, cx).unwrap();
        assert!(prepared.outcomes().iter().all(|row| matches!(row.outcome, BindingDisposition::Bound { .. })));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
    });
    frame(&mut visual);
    visual.simulate_keystrokes("secondary-o");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(paths.to_vec()));

    let current = |cx: &TestAppContext| workspace.read_with(cx, |workspace, cx| {
        workspace.sources.read(cx).path().and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
    });
    let stop = Instant::now() + Duration::from_secs(5);
    while current(cx).as_deref() != Some("third.rs") {
        frame(&mut visual);
        assert!(Instant::now() < stop, "the last selected source did not open");
        std::thread::sleep(Duration::from_millis(5));
    }
    visual.simulate_keystrokes("ctrl-tab");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("Recent source tabs").bounds().size.width > gpui_kit::px(0.)));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert_eq!(current(cx).as_deref(), Some("third.rs"));

    visual.simulate_modifiers_change(Modifiers { control: true, ..Modifiers::none() });
    visual.simulate_keystrokes("ctrl-tab");
    frame(&mut visual);
    visual.simulate_modifiers_change(Modifiers::none());
    frame(&mut visual);
    assert_eq!(current(cx).as_deref(), Some("second.rs"));

    visual.simulate_keystrokes("ctrl-shift-tab");
    frame(&mut visual);
    visual.simulate_keystrokes("enter");
    frame(&mut visual);
    assert_eq!(current(cx), None, "reverse selection should reach the oldest untitled buffer");
}
