use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

use crate::workspace::tests::{click, frame, open};

#[gpui_kit::test]
fn modal_insert_exits_on_normal_before_and_keeps_native_undo(cx: &mut TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Focusable, KeyBinding};

    use super::{Sources, keymap};

    cx.update(gpui_kit::init);
    for (profile, begin, normal) in [
        (keymap::EditorModeProfile::Vim, "vim::InsertBefore", "normal"),
        (keymap::EditorModeProfile::Helix, "vim::HelixInsert", "helix_normal"),
    ] {
        cx.update(|cx| {
            keymap::activate_editor_profile(profile, keymap::ClipboardPolicy::Never, cx);
            let binding = |name| keymap::resolve_editor_action(name, None).unwrap().unwrap();
            let normal = format!("(SourceBuffer && vim_mode == {normal}) > (Input && mode == editor)");
            cx.bind_keys([
                KeyBinding::new("i", binding(begin), Some(&normal)),
                KeyBinding::new("escape", binding("vim::NormalBefore"),
                    Some("(SourceBuffer && vim_mode == insert) > (Input && mode == editor)")),
                KeyBinding::new("u", binding("vim::Undo"), Some(&normal)),
            ]);
        });
        let folder = tempfile::tempdir().unwrap();
        let mut sources = None;
        let handle = cx.add_window(|window, cx| {
            let view = cx.new(|cx| Sources::new(folder.path().to_owned(), window, cx));
            sources = Some(view.clone());
            Root::new(view, window, cx)
        });
        let sources = sources.unwrap();
        let (editor, platform_input) = sources.read_with(cx, |source, _| {
            (source.tabs[0].code.clone(), source.tabs[0].block_platform_input.clone())
        });
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        frame(&mut visual);
        visual.update(|window, cx| editor.read(cx).focus_handle(cx).focus(window, cx));
        visual.simulate_keystrokes("i");
        visual.simulate_input("e\u{301}🌿");
        frame(&mut visual);
        visual.simulate_keystrokes("escape");
        frame(&mut visual);
        assert!(editor.read_with(cx, |state, _| state.value() == "e\u{301}🌿"));
        let expected = if profile == keymap::EditorModeProfile::Vim { "e\u{301}".len() } else { "e\u{301}🌿".len() };
        assert_eq!(editor.read_with(cx, |state, _| state.selected_range()), expected..expected);
        visual.update(|window, cx| keymap::simulate_platform_edit(editor.clone(), platform_input.clone(), window, cx));
        visual.simulate_keystrokes("z backspace enter");
        frame(&mut visual);
        assert!(editor.read_with(cx, |state, _| state.value() == "e\u{301}🌿"));
        visual.simulate_keystrokes("u");
        frame(&mut visual);
        assert!(editor.read_with(cx, |state, _| state.value().is_empty()));
    }
}

#[gpui_kit::test]
fn modal_source_ranges_and_emacs_region_preserve_undo(cx: &mut TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Focusable};
    use super::{Sources, keymap};

    cx.update(|cx| {
        gpui_kit::init(cx);
        keymap::activate_editor_profile(keymap::EditorModeProfile::Vim, keymap::ClipboardPolicy::Never, cx);
    });
    let folder = tempfile::tempdir().unwrap();
    let mut sources = None;
    let handle = cx.add_window(|window, cx| {
        let view = cx.new(|cx| Sources::new(folder.path().to_owned(), window, cx));
        sources = Some(view.clone());
        Root::new(view, window, cx)
    });
    let sources = sources.unwrap();
    let editor = sources.read_with(cx, |source, _| source.tabs[0].code.clone());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    const TEXT: &str = "e\u{301}🌿\nq\u{301}ζ\nlast";
    visual.update(|window, cx| editor.update(cx, |state, cx| {
        state.set_value(TEXT, window, cx);
        state.set_selected_range(0..0, cx);
        state.focus(window, cx);
    }));
    frame(&mut visual);

    let dispatch = |visual: &mut VisualTestContext, name| {
        let action = keymap::resolve_editor_action(name, None).unwrap().unwrap().into_action();
        visual.update(|window, cx| {
            let focus = editor.read(cx).focus_handle(cx);
            focus.dispatch_action(action.as_ref(), window, cx);
        });
        frame(visual);
    };
    dispatch(&mut visual, "vim::ToggleVisualLine");
    dispatch(&mut visual, "vim::SwitchToNormalMode");
    visual.update(|_, cx| editor.update(cx, |state, cx| state.set_selected_range(0..0, cx)));
    dispatch(&mut visual, "vim::ToggleVisualBlock");
    dispatch(&mut visual, "vim::Down");
    dispatch(&mut visual, "vim::VisualYank");
    assert!(editor.read_with(cx, |state, _| state.value() == TEXT && state.selections().len() == 1));
    dispatch(&mut visual, "vim::Paste");
    assert!(editor.read_with(cx, |state, _| state.value() == "e\u{301}e\u{301}🌿\nq\u{301}q\u{301}ζ\nlast"));
    dispatch(&mut visual, "vim::Undo");
    assert!(editor.read_with(cx, |state, _| state.value() == TEXT));

    visual.update(|_, cx| editor.update(cx, |state, cx| state.set_selected_range(0..0, cx)));
    dispatch(&mut visual, "vim::ToggleVisualBlock");
    dispatch(&mut visual, "vim::Down");
    dispatch(&mut visual, "vim::VisualDelete");
    assert!(editor.read_with(cx, |state, _| state.value() == "🌿\nζ\nlast"));
    dispatch(&mut visual, "vim::Undo");
    assert!(editor.read_with(cx, |state, _| state.value() == TEXT));

    let second = "e\u{301}🌿\n".len();
    let last = "e\u{301}🌿\nq\u{301}ζ\n".len();
    visual.update(|_, cx| editor.update(cx, |state, cx| {
        state.set_selections(vec![(second..second, false), (last..last, false)], cx);
    }));
    dispatch(&mut visual, "vim::PushDelete");
    dispatch(&mut visual, "vim::CurrentLine");
    assert!(editor.read_with(cx, |state, _| state.value() == "e\u{301}🌿"));
    dispatch(&mut visual, "vim::Undo");
    assert!(editor.read_with(cx, |state, _| state.value() == TEXT));

    visual.update(|window, cx| {
        keymap::activate_editor_profile(keymap::EditorModeProfile::Emacs, keymap::ClipboardPolicy::Never, cx);
        editor.update(cx, |state, cx| {
            state.set_selected_range(0..0, cx);
            state.focus(window, cx);
        });
    });
    frame(&mut visual);
    dispatch(&mut visual, "editor::SetMark");
    dispatch(&mut visual, "editor::MoveRight");
    assert_eq!(editor.read_with(cx, |state, _| state.selected_range()), 0.."e\u{301}".len());
    dispatch(&mut visual, "editor::SwapSelectionEnds");
    assert!(editor.read_with(cx, |state, _| state.is_selection_reversed()));
    dispatch(&mut visual, "editor::KillRingCut");
    assert!(editor.read_with(cx, |state, _| state.value() == "🌿\nq\u{301}ζ\nlast"));
    dispatch(&mut visual, "editor::KillRingYank");
    assert!(editor.read_with(cx, |state, _| state.value() == TEXT));

    visual.update(|window, cx| {
        keymap::activate_editor_profile(keymap::EditorModeProfile::Helix, keymap::ClipboardPolicy::Never, cx);
        editor.update(cx, |state, cx| {
            state.set_selected_range(0..0, cx);
            state.focus(window, cx);
        });
    });
    frame(&mut visual);
    dispatch(&mut visual, "vim::HelixGotoLine");
    assert_eq!(editor.read_with(cx, |state, _| state.cursor_position().line), 0);
    visual.update(|window, cx| {
        let count = keymap::resolve_editor_action("vim::Number", Some(&serde_json::json!(2))).unwrap().unwrap().into_action();
        editor.read(cx).focus_handle(cx).dispatch_action(count.as_ref(), window, cx);
    });
    dispatch(&mut visual, "vim::HelixGotoLine");
    assert_eq!(editor.read_with(cx, |state, _| state.cursor_position().line), 1);
    assert!(editor.read_with(cx, |state, _| state.value() == TEXT));
}

#[gpui_kit::test]
fn source_line_shortcuts_preserve_directed_selections_and_local_wrap(cx: &mut TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Focusable};
    use serde_json::{Value, json};
    use crate::workspace::keymap_actions::BindingReason;
    use super::{Sources, keymap};

    cx.update(gpui_kit::init);
    let folder = tempfile::tempdir().unwrap();
    let mut sources = None;
    let handle = cx.add_window(|window, cx| {
        let view = cx.new(|cx| Sources::new(folder.path().to_owned(), window, cx));
        sources = Some(view.clone());
        Root::new(view, window, cx)
    });
    let sources = sources.unwrap();
    let editor = sources.read_with(cx, |source, _| source.tabs[0].code.clone());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, cx| editor.update(cx, |state, cx| {
        state.set_value("  abc\nde\nxyz", window, cx);
        state.set_selections(vec![(3..9, true)], cx);
        state.focus(window, cx);
    }));
    frame(&mut visual);
    let dispatch = |visual: &mut VisualTestContext, name, argument: Option<Value>| {
        let action = keymap::resolve_editor_action(name, argument.as_ref()).unwrap().unwrap().into_action();
        visual.update(|window, cx| editor.read(cx).focus_handle(cx).dispatch_action(action.as_ref(), window, cx));
        frame(visual);
    };
    dispatch(&mut visual, "editor::SplitSelectionIntoLines", None);
    assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(5..5, false), (8..8, false)]);
    visual.update(|_, cx| editor.update(cx, |state, cx| state.set_selections(vec![(3..10, true)], cx)));
    dispatch(&mut visual, "editor::SplitSelectionIntoLines", Some(serde_json::json!({"keep_selections":true})));
    assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(3..5, false), (6..8, false), (9..10, false)]);
    visual.update(|_, cx| editor.update(cx, |state, cx| state.set_selections(vec![(4..7, true)], cx)));
    dispatch(&mut visual, "editor::NewlineBelow", None);
    assert_eq!(editor.read_with(cx, |state, _| state.value()), "  abc\n  \nde\nxyz");
    assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(8..8, false)]);
    let initial = sources.read_with(cx, |source, _| source.preferences.soft_wrap);
    dispatch(&mut visual, "editor::ToggleSoftWrap", None);
    assert_eq!(sources.read_with(cx, |source, _| source.tabs[0].wrap_override), Some(!initial));
    dispatch(&mut visual, "editor::ToggleSoftWrap", None);
    assert_eq!(sources.read_with(cx, |source, _| source.tabs[0].wrap_override), None);

    visual.update(|window, cx| editor.update(cx, |state, cx| {
        state.set_highlighter("rust", cx);
        state.set_folding(true, window, cx);
        state.set_value("fn outer() {\n    if true {\n        let n = 1;\n    }\n}\n", window, cx);
        state.set_selected_range(0..0, cx);
    }));
    frame(&mut visual);
    let folded = |cx: &TestAppContext| editor.read_with(cx, |state, _| {
        state.display_map().folded_ranges().iter().map(|fold| fold.start_line).collect::<Vec<_>>()
    });
    for (name, expected) in [("editor::FoldAtLevel_1", vec![0]), ("editor::FoldAtLevel_2", vec![0, 1])] {
        let action = keymap::resolve_editor_action(name, None).unwrap().unwrap();
        assert_eq!(action.canonical_id(), name);
        dispatch(&mut visual, name, None);
        assert_eq!(folded(cx), expected);
    }
    dispatch(&mut visual, "editor::UnfoldAll", None);
    visual.update(|_, cx| editor.update(cx, |state, cx| state.set_selected_range(34..34, cx)));
    dispatch(&mut visual, "editor::FoldAtLevel_1", None);
    assert!(folded(cx).is_empty());

    let word_delete = "editor::DeleteToPreviousWordStart";
    let defaults = keymap::resolve_editor_action(word_delete, None).unwrap().unwrap();
    let explicit = json!({"ignore_newlines": false, "ignore_brackets": false});
    for argument in [json!({}), json!({"ignore_brackets": false}), explicit.clone()] {
        assert_eq!(keymap::resolve_editor_action(word_delete, Some(&argument)).unwrap(), Ok(defaults));
    }
    assert!(matches!(keymap::resolve_editor_action(word_delete, Some(&json!({"ignore_newlines": true}))),
        Some(Err(BindingReason::Unsupported(reason))) if reason.contains("ignore_newlines")));
    assert!(matches!(keymap::resolve_editor_action(word_delete, Some(&json!({"ignore_brackets": true}))),
        Some(Err(BindingReason::Unsupported(reason))) if reason.contains("ignore_brackets")));
    assert!(matches!(keymap::resolve_editor_action(word_delete, Some(&json!({"ignore_brackets": 0}))),
        Some(Err(BindingReason::InvalidArgument(_)))));

    for (input, point, expected, caret, argument) in [
        ("keep\nnext", 5, "keepnext", 4, None),
        ("keep\r\nnext", 6, "keepnext", 4, Some(explicit.clone())),
        ("keep  next", 6, "keepnext", 4, Some(explicit.clone())),
        ("(x) next", 4, "(x)next", 3, None),
        ("fn(x)];", 7, "fn(x)]", 6, None),
    ] {
        visual.update(|window, cx| editor.update(cx, |state, cx| {
            state.set_value(input, window, cx);
            state.set_selected_range(point..point, cx);
        }));
        dispatch(&mut visual, word_delete, argument);
        assert_eq!(editor.read_with(cx, |state, _| state.value()), expected);
        assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(caret..caret, false)]);
    }

    visual.update(|window, cx| editor.update(cx, |state, cx| {
        state.set_value("abcdef\none two", window, cx);
        state.set_selections(vec![(2..4, true), (14..14, false)], cx);
    }));
    dispatch(&mut visual, word_delete, Some(explicit));
    assert_eq!(editor.read_with(cx, |state, _| state.value()), "abef\none ");
    assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(2..2, false), (9..9, false)]);
    dispatch(&mut visual, "editor::Undo", None);
    assert_eq!(editor.read_with(cx, |state, _| state.value()), "abcdef\none two");
    assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(2..4, true), (14..14, false)]);
}

#[gpui_kit::test]
fn settings_update_preserves_editing_identity_text_and_history(cx: &mut TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Focusable};

    use super::Sources;
    use crate::settings::{EditorPreferences, LanguagePolicy};

    cx.update(gpui_kit::init);
    let folder = tempfile::tempdir().unwrap();
    let mut sources = None;
    let handle = cx.add_window(|window, cx| {
        let view = cx.new(|cx| Sources::new(folder.path().to_owned(), window, cx));
        sources = Some(view.clone());
        Root::new(view, window, cx)
    });
    let sources = sources.unwrap();
    let editor = sources.read_with(cx, |source, _| source.tabs[0].code.clone());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    visual.update(|window, cx| editor.read(cx).focus_handle(cx).focus(window, cx));
    visual.simulate_input("draft");
    let selection = editor.read_with(cx, |state, _| state.selected_range());
    visual.update(|window, cx| sources.update(cx, |source, cx| {
        source.apply_settings(&EditorPreferences { font_size_px: 22., tab_columns: 4, soft_wrap: false,
            line_numbers: false }, &LanguagePolicy::default(), window, cx);
    }));
    frame(&mut visual);
    assert!(sources.read_with(cx, |source, _| source.tabs[0].code == editor && source.dirty()));
    assert!(editor.read_with(cx, |state, _| {
        state.value() == "draft" && state.indent_tab_size().tab_size == 4 && state.selected_range() == selection
    }));
    visual.simulate_keystrokes("secondary-z");
    frame(&mut visual);
    assert!(editor.read_with(cx, |state, _| state.value().is_empty()));
}

#[gpui_kit::test]
fn narrow_document_strip_reveals_the_selected_tab_once_per_selection_or_resize(cx: &mut TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled, Window, div, point, px};

    use super::{Sources, file_tabs};

    struct Strip {
        sources: Entity<Sources>,
        width: Pixels,
        analysis: bool,
    }

    impl Render for Strip {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().w(self.width).child(file_tabs(&self.sources, self.analysis, cx))
        }
    }

    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().unwrap();
    let image = temp.path().join("a-very-long-image-name-that-cannot-fit-unabridged-in-a-narrow-document-tab.exe");
    let mut strip = None;
    let handle = cx.add_window(|window, cx| {
        let sources = cx.new(|cx| Sources::new(temp.path().to_owned(), window, cx));
        sources.update(cx, |sources, cx| {
            sources.new_source(window, cx);
            sources.new_source(window, cx);
            sources.select(0, None, false, window, cx);
        });
        let view = cx.new(|_| Strip { sources, width: px(700.), analysis: false });
        strip = Some(view.clone());
        Root::new(view, window, cx)
    });
    let strip = strip.unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    strip.update(cx, |strip, cx| {
        strip.sources.update(cx, |sources, cx| {
            sources.set_analysis_path(image.clone());
            cx.notify();
        });
        strip.width = px(300.);
        strip.analysis = true;
        cx.notify();
    });
    frame(&mut visual);

    let geometry = |cx: &TestAppContext, index| strip.read_with(cx, |strip, cx| {
        let scroll = &strip.sources.read(cx).tab_scroll;
        (scroll.bounds(), scroll.bounds_for_item(index).unwrap(), scroll.offset().x)
    });
    let (viewport, tab, offset) = geometry(cx, 3);
    assert!(viewport.size.width < px(300.));
    assert!(offset < px(0.));
    assert!(tab.left() + offset >= viewport.left() && tab.right() + offset <= viewport.right());
    assert!(visual.update(|window, _| window.find("more").visible()));

    strip.update(cx, |strip, cx| {
        strip.sources.read(cx).tab_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    frame(&mut visual);
    assert_eq!(geometry(cx, 3).2, px(0.), "ordinary redraw reset a manual scroll");

    strip.update(cx, |strip, cx| {
        strip.sources.update(cx, |sources, cx| {
            sources.set_analysis_path(image);
            cx.notify();
        });
    });
    frame(&mut visual);
    let (viewport, tab, offset) = geometry(cx, 3);
    assert!(tab.left() + offset >= viewport.left() && tab.right() + offset <= viewport.right());

    strip.update(cx, |strip, cx| {
        strip.sources.read(cx).tab_scroll.set_offset(point(px(0.), px(0.)));
        strip.width = px(295.);
        cx.notify();
    });
    frame(&mut visual);
    let (viewport, tab, offset) = geometry(cx, 3);
    assert!(tab.left() + offset >= viewport.left() && tab.right() + offset <= viewport.right());
}

#[gpui_kit::test]
fn document_arrows_stop_at_boundaries_and_tab_menu_targets_the_clicked_draft(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.txt");
    let second = temp.path().join("second.txt");
    std::fs::write(&first, "first").unwrap();
    std::fs::write(&second, "second").unwrap();
    let (handle, _workspace) = open(cx, temp.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    assert_eq!(visual.update(|window, _| window.find("previous-file-tab").disabled()), Some(true));
    assert_eq!(visual.update(|window, _| window.find("next-file-tab").disabled()), Some(true));
    click(&mut visual, ("file", 0usize));
    click(&mut visual, ("file", 1usize));
    click(&mut visual, "files-dock");
    let selected = |visual: &mut VisualTestContext, label: &str| {
        visual.update(|window, _| assert_eq!(window.find_by_label(label).selected(), Some(true)));
    };
    assert_eq!(visual.update(|window, _| window.find("next-file-tab").disabled()), Some(true));
    click(&mut visual, "previous-file-tab");
    selected(&mut visual, "first.txt");
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("draft");
    click(&mut visual, "next-file-tab");
    selected(&mut visual, "second.txt");

    let context = |visual: &mut VisualTestContext, item: &str| {
        let point = visual.update(|window, _| window.find_by_label("first.txt").bounds().center());
        visual.simulate_mouse_down(point, MouseButton::Right, Modifiers::none());
        visual.simulate_mouse_up(point, MouseButton::Right, Modifiers::none());
        frame(visual);
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "second");
        let point = visual.update(|window, _| window.find_by_label(item).bounds().center());
        visual.simulate_click(point, Modifiers::none());
        frame(visual);
    };
    context(&mut visual, "Close Tab");
    assert_eq!(cx.pending_prompt().unwrap().0, "Discard edits?");
    cx.simulate_prompt_answer("Cancel");
    frame(&mut visual);
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "first");
    selected(&mut visual, "second.txt");

    context(&mut visual, "Save");
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "draft");
    selected(&mut visual, "second.txt");
    context(&mut visual, "Close Tab");
    assert!(cx.pending_prompt().is_none());
    selected(&mut visual, "second.txt");
    click(&mut visual, "previous-file-tab");
    assert_eq!(visual.update(|window, _| window.find("previous-file-tab").disabled()), Some(true));
}

#[gpui_kit::test]
fn binary_tree_context_leaves_the_script_runnable_but_a_failed_text_open_blocks_it(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("check.sh"), "exit 23\n").unwrap();
    std::fs::write(temp.path().join("payload.exe"), [0x00, 0xff]).unwrap();
    let (handle, _workspace) = open(cx, temp.path().to_owned());
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    click(&mut visual, ("file", 0usize));
    let assert_run = |visual: &mut VisualTestContext| visual.update(|window, _| {
        assert!(window.find_by_label("Run. Run saved Bash script").visible());
        assert!(window.try_find("source-open-hex").is_none());
    });
    assert_run(&mut visual);

    let binary = visual.update(|window, _| window.find(("file", 1usize)).bounds().center());
    visual.simulate_mouse_down(binary, MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(binary, MouseButton::Right, Modifiers::none());
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("Open in Hex").visible()));
    assert_run(&mut visual);
    visual.simulate_keystrokes("escape");
    frame(&mut visual);

    click(&mut visual, ("file", 1usize));
    visual.update(|window, _| {
        assert!(window.find_by_label("Could not open payload.exe as text. This file is binary or is not UTF-8.")
            .visible());
        assert!(window.find("source-open-hex").visible());
    });
    click(&mut visual, "run-source");
    visual.update(|window, _| {
        assert!(window.find("source-run-blocked").visible());
        assert!(window.find("source-open-hex").visible());
        assert!(window.try_find("stop-script").is_none());
    });
    click(&mut visual, ("file", 0usize));
    assert_run(&mut visual);
    assert!(visual.update(|window, _| window.try_find("source-run-blocked").is_none()));
}
