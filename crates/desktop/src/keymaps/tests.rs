use std::{collections::BTreeMap, fs, io::{BufWriter, Write}, path::Path};

use gpui_kit::{App, IntoElement, KeyContext, Keystroke, Render, TestAppContext, Window, div};
use serde_json::{Value, json};

use super::catalog::{ASSETS, BindingIntent, ProfileChoice, SourceId, TargetOs, ZedBase};
use super::install::{self, ApplyState, BindingDisposition, CoverageMap, PreparedBindings};
use super::inventory::{Inventory, RowDisposition};
use super::source::{SourceBundle, read_keyboard_settings, read_user_keymap};
use super::store::{KeymapStore, OfficialCache, SavedProfile, SavedProfiles};
use super::command_digest;

struct TestView;

impl Render for TestView {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement { div() }
}

fn fixture() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
    tempfile::Builder::new().prefix("revers-keymaps-").tempdir_in(target).unwrap()
}

fn effective(cx: &App, keys: &[Keystroke], stack: &[KeyContext]) -> Option<&'static str> {
    let map = cx.key_bindings();
    let (bindings, _) = map.borrow().bindings_for_input(keys, stack);
    bindings.first().map(|binding| binding.action().name())
}

#[gpui_kit::test]
fn keyboard_profile_local_roundtrip(cx: &mut TestAppContext) {
    let root = fixture();
    let settings = root.path().join("settings.json");
    let keymap = root.path().join("keymap.json");
    let settings_text = r#"{"base_keymap":"None", "vim_mode":true, "helix_mode":true,
        "vim":{"use_system_clipboard":"on_yank","other":"unrelated-fixture-data"}}"#;
    let keymap_text = concat!("\u{feff}", r#"[
        // Explicit null, targeted unbind and a duplicate after decoding JSON escapes.
        {"context":"Workspace", "unbind":{"ctrl-f8":"zed::OpenKeymap"},
         "bindings":{"ctrl-f8":"zed::OpenKeymap","ctrl-f9":null,"f7":"zed::OpenKeymap","\u00667":null}},
        {"context":"!!Workspace","bindings":{"ctrl-f10":"zed::OpenKeymap"}},
        {"context":"!!!Workspace","bindings":{"ctrl-f11":"zed::OpenKeymap"}},
    ]"#);
    fs::write(&settings, settings_text).unwrap();
    fs::write(&keymap, keymap_text).unwrap();
    let store = KeymapStore::new(root.path()).unwrap();
    let saved_path = root.path().join("keymaps/profiles.json");
    let local_settings = read_keyboard_settings(&settings).unwrap();
    let mut choice = ProfileChoice::default();
    local_settings.apply(&mut choice);
    assert_eq!(choice.base, ZedBase::None);
    assert!(choice.helix && choice.vim);
    let user_keymap = read_user_keymap(&keymap, 4096).unwrap();
    let bundle = SourceBundle { user_keymap: Some(user_keymap), settings: Some(local_settings), ..SourceBundle::default() };
    assert!(matches!(bundle.editor_clipboard(), crate::editor::keymap::ClipboardPolicy::OnYank));
    let incomplete = Inventory::build(&bundle, ProfileChoice::default());
    assert!(incomplete.blocking_source().is_some(), "missing required assets cannot be confirmed");
    let inventory = Inventory::build(&bundle, choice);
    assert!(inventory.blocking_source().is_none() && inventory.is_incomplete());
    assert_eq!(inventory.rows.len(), 7);
    assert_eq!(inventory.rows.iter().filter(|row| matches!(row.disposition, RowDisposition::Invalid(_))).count(), 3);
    assert_eq!(inventory.rows[0].line, 3);

    cx.update(crate::init);
    let window = cx.add_window(|_, _| TestView);
    window.update(cx, |_, window, cx| {
        let stack = [KeyContext::parse("Workbench").unwrap()];
        let keys = [Keystroke::parse("ctrl-f8").unwrap()];
        let canonical = crate::workspace::keymap_actions::resolve("zed::OpenKeymap", None).unwrap().action.name();
        let mut prepared = install::prepare(&inventory.candidates(), choice.include_revers_defaults, cx).unwrap();
        assert!(prepared.outcomes().iter().any(|row| matches!(row.outcome, BindingDisposition::Null)));
        assert!(prepared.outcomes().iter().any(|row| matches!(row.outcome, BindingDisposition::Unbind)));
        assert_eq!(effective(cx, &keys, &stack), None);
        let profile = SavedProfile::new(choice, bundle, true, command_digest(&prepared)).unwrap();
        let current = SavedProfiles::default().activate(Some(profile.clone()));
        let write = store.prepare(None, &current).unwrap();
        assert_eq!(install::apply(&mut prepared, window, cx, move || write.commit()).unwrap(), ApplyState::Applied);
        assert_eq!(effective(cx, &keys, &stack), Some(canonical));
        assert_eq!(store.read().unwrap().as_ref(), Some(&current));
        let bytes = fs::read(&saved_path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("unrelated-fixture-data"));
        let defaults = current.activate(None);
        assert!(store.prepare(None, &defaults).is_err(), "another writer changed the expected selector");
        let mut baseline = install::prepare_default(cx).unwrap();
        let failed = install::apply(&mut baseline, window, cx, || anyhow::bail!("fixture cannot publish"));
        assert!(failed.is_err());
        assert_eq!(effective(cx, &keys, &stack), Some(canonical));
        assert_eq!(fs::read(&saved_path).unwrap(), bytes);
        let write = store.prepare(Some(&current), &defaults).unwrap();
        assert_eq!(install::apply(&mut baseline, window, cx, move || write.commit()).unwrap(), ApplyState::Applied);
        assert_eq!(effective(cx, &keys, &stack), None);
        let restored = store.read().unwrap().unwrap().previous.unwrap();
        assert_eq!(restored, profile);
        let restored_inventory = Inventory::build(&restored.bundle, restored.choice);
        let mut previous = install::prepare(&restored_inventory.candidates(), restored.choice.include_revers_defaults, cx).unwrap();
        assert_eq!(command_digest(&previous), restored.commands);
        let next = defaults.activate(Some(restored));
        let write = store.prepare(Some(&defaults), &next).unwrap();
        assert_eq!(install::apply(&mut previous, window, cx, move || write.commit()).unwrap(), ApplyState::Applied);
        assert_eq!(effective(cx, &keys, &stack), Some(canonical));
        assert_eq!(store.read().unwrap().as_ref(), Some(&next));
    }).unwrap();
    assert_eq!(fs::read_to_string(settings).unwrap(), settings_text);
    assert_eq!(fs::read_to_string(keymap).unwrap(), keymap_text);
    let cache = root.path().join("keymaps/official.json");
    fs::write(cache, "{invalid").unwrap();
    assert!(matches!(store.official().unwrap(), OfficialCache::Damaged(_)));
}

fn report(inventory: &Inventory, prepared: &PreparedBindings, choice: ProfileChoice) {
    let (mut bound, mut null, mut unbind, mut unsupported) = (0, 0, 0, 0);
    for row in prepared.outcomes() {
        match row.outcome {
            BindingDisposition::Bound { .. } => bound += 1,
            BindingDisposition::Null => null += 1,
            BindingDisposition::Unbind => unbind += 1,
            BindingDisposition::Unsupported(_) => unsupported += 1,
        }
    }
    let inactive = inventory.rows.iter().filter(|row| matches!(row.disposition, RowDisposition::Inactive(_))).count();
    let invalid = inventory.rows.iter().filter(|row| matches!(row.disposition, RowDisposition::Invalid(_))).count();
    let total = inventory.rows.len();
    assert_eq!(total, bound + null + unbind + unsupported + inactive + invalid);
    assert_eq!(total, inventory.sources.iter().map(|source| source.entries).sum::<usize>());
    assert_eq!(inventory.sources.len(), ASSETS.len());
    assert!(inventory.blocking_source().is_none(), "{choice:?} contains a missing or unusable required asset");
    println!("{choice:?} host={:?} rows={total} bound={bound} null={null} unbind={unbind} unsupported={unsupported} inactive={inactive} invalid={invalid}",
        TargetOs::host());
}

fn write_json_line(writer: &mut impl Write, record: &Value) {
    serde_json::to_writer(&mut *writer, record).unwrap();
    writeln!(writer).unwrap();
}

#[gpui_kit::test]
fn generated_user_keymap_rows_keep_origin_and_reject_nested_sequence_atomically(cx: &mut TestAppContext) {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};
    use crate::workspace::keymap_actions::BindingReason;

    cx.update(crate::init);
    cx.update(|cx| {
        let mut runner = TestRunner::new(Config {
            failure_persistence: None, rng_seed: RngSeed::Fixed(u64::from_le_bytes(*b"reverskm")),
            ..Config::default()
        });
        runner.run(&prop::collection::vec(any::<char>(), 0..=48), |characters| {
            let payload = format!("{} 🌿 \" \\ // /*", characters.into_iter().collect::<String>());
            let literal = serde_json::to_string(&payload).unwrap();
            let bom = '\u{feff}';
            let text = format!(r#"{bom}[
                /* personal source */ {{"context":"Editor && mode == full", "bindings":{{
                    "f8":"editor::MoveRight",
                    "f9":["action::Sequence", ["editor::SelectAll", ["action::Sequence",
                        [null, ["user_generated::Absent", {literal}]]]]],
                    "g":null, "\u0067":"editor::Copy",
                }}}},
                {{"context":"os == linux", "bindings":{{"f8":"editor::MoveLeft"}}}},
            ]"#);
            let bundle = SourceBundle { user_keymap: Some(text.clone()), ..SourceBundle::default() };
            let choice = ProfileChoice { os: TargetOs::Windows, base: ZedBase::None, ..ProfileChoice::default() };
            let inventory = Inventory::build(&bundle, choice);
            prop_assert_eq!(inventory.rows.len(), 5);
            for (index, row) in inventory.rows.iter().enumerate() {
                prop_assert_eq!(row.origin.source, SourceId::UserKeymap);
                prop_assert_eq!((row.origin.section, row.origin.order), (if index == 4 { 1 } else { 0 }, index % 4));
                prop_assert!(text.get(row.origin.span.clone()).is_some_and(|span| span.contains(':')));
                prop_assert!(row.line >= 2 && row.column > 1);
            }
            prop_assert_eq!(inventory.rows[2].keys.as_str(), "g");
            prop_assert_eq!(inventory.rows[3].keys.as_str(), "g");
            prop_assert!(matches!(inventory.rows[2].disposition, RowDisposition::Invalid(_)));
            prop_assert!(matches!(inventory.rows[3].disposition, RowDisposition::Invalid(_)));
            prop_assert!(matches!(inventory.rows[4].disposition, RowDisposition::Inactive(_)));
            let candidates = inventory.candidates();
            prop_assert_eq!(candidates.len(), 2);
            let BindingIntent::Bind(sequence) = &candidates[1].intent else {
                return Err(TestCaseError::fail("sequence row lost its typed action"));
            };
            prop_assert_eq!(sequence.argument.as_ref().and_then(|value| value[1][1][1][1].as_str()),
                Some(payload.as_str()));
            let prepared = install::prepare(&candidates, false, cx).unwrap();
            prop_assert_eq!(prepared.outcomes()[0].canonical, Some("editor::MoveRight"));
            prop_assert!(matches!(prepared.outcomes()[1].outcome, BindingDisposition::Unsupported(BindingReason::UnknownAction)));
            prop_assert!(prepared.keystrokes(&prepared.outcomes()[1]).is_none());
            Ok(())
        }).unwrap();
    });
}

#[gpui_kit::test]
fn task_family_unbind_removes_both_native_forms_at_one_context(cx: &mut TestAppContext) {
    let bundle = SourceBundle {
        user_keymap: Some(r#"[
            {"context":"Workspace","bindings":{
                "f6":"task::Spawn","f7":["task::Spawn",{"task_name":"fixture"}],
                "f8":"task::Rerun","f9":["task::Rerun",{"reevaluate_context":true}],
                "f10":"command_palette::Toggle"
            }},
            {"context":"Workspace","unbind":{
                "f6":["task::Spawn",{"task_name":"other label"}],"f7":"task::Spawn",
                "f8":["task::Rerun",{"reevaluate_context":true}],"f9":"task::Rerun","f10":"task::Spawn"
            }},
            {"context":"Workspace","bindings":{"ctrl-p":"file_finder::Toggle","ctrl-n":"workspace::NewFile"}},
            {"context":"Editor","bindings":{
                "ctrl-p":["zed::Unbind","file_finder::Toggle"], "ctrl-n":["zed::Unbind","workspace::NewFile"],
                "f11":["zed::Unbind",["zed::Unbind","workspace::NewFile"]],
                "f12":["zed::Unbind","zed::Unbind"], "alt-f11":["zed::Unbind",5]
            }},
            {"context":"Editor","bindings":{"ctrl-p":"editor::MoveUp","ctrl-n":"editor::MoveDown",
                "alt-f12":["action::Sequence",[["zed::Unbind","workspace::NewFile"]]],
                "alt-f6":"editor::FutureFixtureUnknown"}}
        ]"#.into()),
        ..SourceBundle::default()
    };
    let choice = ProfileChoice { base: ZedBase::None, ..ProfileChoice::default() };
    let inventory = Inventory::build(&bundle, choice);
    let candidates = inventory.candidates();
    let original = bundle.user_keymap.as_ref().unwrap();
    assert_eq!(inventory.rows.iter().filter(|row| matches!(row.disposition, RowDisposition::Invalid(_))).count(), 3);
    for row in &inventory.rows[12..14] {
        assert_eq!(row.origin.source, SourceId::UserKeymap);
        assert!(original[row.origin.span.clone()].contains("\"zed::Unbind\""));
        assert!(matches!(row.candidate.as_ref().map(|candidate| &candidate.intent), Some(BindingIntent::Unbind(_))));
    }
    cx.update(crate::init);
    let window = cx.add_window(|_, _| TestView);
    window.update(cx, |_, window, cx| {
        let stack = [KeyContext::parse("Workbench").unwrap()];
        let bound = |cx: &App, key| effective(cx, &[Keystroke::parse(key).unwrap()], &stack);
        let mut base = install::prepare(&candidates[..5], false, cx).unwrap();
        assert_eq!(install::apply(&mut base, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
        let keys = ["f6", "f7", "f8", "f9"];
        assert!(keys.into_iter().all(|key| bound(cx, key).is_some()));
        let palette = bound(cx, "f10").unwrap();

        let mut overridden = install::prepare(&candidates, false, cx).unwrap();
        assert!(overridden.outcomes()[5..10].iter().all(|row| matches!(row.outcome, BindingDisposition::Unbind)
            && row.alternate_target.is_some_and(|alias| Some(alias) != row.canonical)));
        assert!(matches!(overridden.outcomes()[16].outcome, BindingDisposition::Unsupported(_)));
        assert!(matches!(overridden.outcomes()[17].outcome,
            BindingDisposition::Unsupported(crate::workspace::keymap_actions::BindingReason::UnknownAction)));
        assert_eq!(install::apply(&mut overridden, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
        assert!(keys.into_iter().all(|key| bound(cx, key).is_none()));
        assert_eq!(bound(cx, "f10"), Some(palette));
        let editor = ["Workbench", "SourcePane", "SourceBuffer mode=full", "Input mode=editor"]
            .map(|context| KeyContext::parse(context).unwrap());
        for (key, movement) in [("ctrl-p", "editor::MoveUp"), ("ctrl-n", "editor::MoveDown")] {
            let keys = [Keystroke::parse(key).unwrap()];
            let target = effective(cx, &keys, &stack).unwrap();
            let map = cx.key_bindings();
            let actions = map.borrow().bindings_for_input(&keys, &editor).0;
            assert!(actions.iter().any(|binding| binding.action().name() == movement));
            assert!(actions.iter().all(|binding| binding.action().name() != target));
        }
    }).unwrap();
}

fn write_catalog(writer: &mut impl Write, inventory: &Inventory) {
    for (index, row) in inventory.rows.iter().enumerate() {
        let intent = match row.candidate.as_ref().map(|candidate| &candidate.intent) {
            Some(BindingIntent::Bind(action)) => json!(["bind", action.name, action.argument]),
            Some(BindingIntent::Unbind(action)) => json!(["unbind", action.name, action.argument]),
            Some(BindingIntent::Null) => json!(["null"]),
            None => Value::Null,
        };
        write_json_line(writer, &json!({
            "type": "source_row", "index": index, "source": row.origin.source.path(), "line": row.line, "column": row.column,
            "section": row.origin.section, "order": row.origin.order, "key": row.keys, "context": row.context.as_deref(),
            "intent": intent,
        }));
    }
}

fn write_profile(writer: &mut impl Write, inventory: &Inventory, prepared: &PreparedBindings, choice: ProfileChoice, cx: &App) {
    let map = CoverageMap::new(prepared, cx);
    let os = match choice.os { TargetOs::Windows => "windows", TargetOs::Linux => "linux", TargetOs::MacOs => "macos" };
    let root = format!("Workbench os={os}");
    let source = if choice.helix { format!("SourceBuffer os={os} mode=full VimControl SourceCommandMode helix_mode vim_mode=helix_normal") }
        else if choice.vim { format!("SourceBuffer os={os} mode=full VimControl SourceCommandMode vim_mode=normal") }
        else { format!("SourceBuffer os={os} mode=full") };
    let selection = if choice.helix {
        format!("SourceBuffer os={os} mode=full VimControl SourceCommandMode helix_mode vim_mode=helix_select")
    } else if choice.vim {
        format!("SourceBuffer os={os} mode=full VimControl SourceCommandMode vim_mode=visual")
    } else {
        format!("SourceBuffer os={os} mode=full selection_mode")
    };
    let completion = format!("SourceBuffer os={os} mode=full menu showing_completions");
    let vim_insert = format!("SourceBuffer os={os} mode=full vim_mode=insert");
    let source_search = format!("{source} KeymapSearchFocus KeymapSearchNext KeymapSearchPrevious KeymapSearchAll");
    let stopped = format!("{root} debugger_session debugger_stopped");
    let running = format!("{root} debugger_session debugger_running");
    let scopes: &[(&str, &[&str])] = &[
        ("workbench", &[]),
        ("source", &["SourcePane", "SourceEditor", &source, "Input mode=editor"]),
        ("source selection", &["SourcePane", "SourceEditor", &selection, "Input mode=editor"]),
        ("source completion", &["SourcePane", "SourceEditor", &completion, "Input mode=editor"]),
        ("source Vim Insert", &["SourcePane", "SourceEditor", &vim_insert, "Input mode=editor"]),
        ("comparison", &["SourcePane", "SourceComparison", "Input mode=editor"]),
        ("source search", &["SourcePane", &source_search, "SearchPanel", "Input"]),
        ("project search", &["KeymapSearchFocus", "ProjectSearchBar KeymapSearchNext KeymapSearchPrevious KeymapMenuConfirm KeymapMenuNext KeymapMenuPrevious", "Input"]),
        ("project search results", &["KeymapSearchFocus", "ProjectSearchResults", "List"]),
        ("files", &["ProjectFiles not_editing KeymapMenuConfirm KeymapMenuNext KeymapMenuPrevious KeymapMenuFirst KeymapMenuLast KeymapMenuParent KeymapMenuChild"]),
        ("git empty", &["GitPanel"]),
        ("git selected source", &["GitPanel ChangesList KeymapMenuNext KeymapMenuPrevious KeymapMenuFirst KeymapMenuLast KeymapMenuConfirm KeymapMenuCancel"]),
        ("debug idle", &["DebugPanel"]),
        ("debug running", &[&running, "DebugPanel"]),
        ("debug stopped", &[&stopped, "DebugPanel"]),
        ("debug stopped input", &[&stopped, "DebugPanel", "Input"]),
        ("run", &["Run"]),
        ("run input", &["Run", "Input"]),
        ("task picker", &["Run", "ProjectTaskPicker KeymapMenuConfirm KeymapMenuCancel KeymapMenuNext KeymapMenuPrevious", "List", "Input"]),
        ("bash stopped", &["BashPanel"]),
        ("terminal", &["BashPanel", "Terminal", "Terminal"]),
        ("terminal selection", &["BashPanel", "Terminal selection", "Terminal"]),
        ("agent composer", &["AgentPanel", "AgentCompose use_modifier_to_send", "Input"]),
        ("agent threads", &["AgentThreads"]),
        ("agent thread filter", &["AgentThreads", "Input"]),
        ("hex", &["AnalysisPanel", "Hex"]),
        ("hex find", &["AnalysisPanel", "HexFieldOpen", "HexFindInput", "Input"]),
        ("hex offset", &["AnalysisPanel", "HexFieldOpen", "HexOffsetInput", "Input"]),
        ("hex edit", &["AnalysisPanel", "HexFieldOpen", "HexEditInput", "Input"]),
        ("analysis", &["AnalysisPanel"]),
        ("analysis address", &["AnalysisPanel", "AnalysisAddress", "Input"]),
        ("analysis filter", &["AnalysisPanel", "AnalysisFilter", "Input"]),
        ("analysis navigate", &["NavigatePanel"]),
        ("analysis changes", &["ChangesPanel"]),
        ("settings", &["WorkbenchPages SettingsPage", "KeymapSettings KeymapSearchFocus"]),
        ("command palette", &["CommandPalette KeymapMenuConfirm KeymapMenuCancel KeymapMenuNext KeymapMenuPrevious", "List", "Input"]),
        ("file finder", &["FileFinder KeymapSearchFocus", "PickerQuery KeymapMenuConfirm KeymapMenuCancel KeymapMenuNext KeymapMenuPrevious KeymapMenuFirst KeymapMenuLast", "Input"]),
        ("recent tabs", &["RecentSourceTabs KeymapMenuConfirm KeymapMenuCancel KeymapMenuNext KeymapMenuPrevious", "List", "Input"]),
        ("language results", &["LspResults KeymapMenuConfirm KeymapMenuCancel KeymapMenuNext KeymapMenuPrevious KeymapMenuFirst KeymapMenuLast", "List"]),
    ];
    let scopes = scopes.iter().filter(|(name, _)| *name != "source Vim Insert" || (choice.vim && !choice.helix))
        .map(|(name, tail)| {
            let has_root = tail.first().is_some_and(|node| node.starts_with("Workbench "));
            let stack = std::iter::once(root.as_str()).filter(|_| !has_root).chain(tail.iter().copied())
                .map(|context| KeyContext::parse(context).unwrap()).collect::<Vec<_>>();
            (*name, stack)
        }).collect::<Vec<_>>();
    let outcomes: BTreeMap<_, _> = prepared.outcomes().iter()
        .map(|outcome| ((outcome.origin.source, outcome.origin.section, outcome.origin.order), outcome)).collect();
    write_json_line(writer, &json!({ "type": "profile", "profile": choice, "observed_host": TargetOs::host(),
        "focus_evidence": "synthetic GPUI resolver stacks" }));
    for (index, row) in inventory.rows.iter().enumerate() {
        let outcome = outcomes.get(&(row.origin.source, row.origin.section, row.origin.order));
        let (status, reason) = match (&row.disposition, outcome.map(|row| &row.outcome)) {
            (RowDisposition::Invalid(reason), _) => ("invalid", Some(reason.to_string())),
            (RowDisposition::Inactive(reason), _) => ("inactive", Some((*reason).into())),
            (RowDisposition::Ready, Some(BindingDisposition::Bound { .. })) => ("prepared", None),
            (RowDisposition::Ready, Some(BindingDisposition::Null)) => ("null", None),
            (RowDisposition::Ready, Some(BindingDisposition::Unbind)) => ("unbind", None),
            (RowDisposition::Ready, Some(BindingDisposition::Unsupported(reason))) => ("unsupported", Some(reason.to_string())),
            (RowDisposition::Ready, None) => panic!("missing resolution for source row {index}"),
        };
        let observations = outcome.into_iter().flat_map(|outcome| scopes.iter().filter_map(|(name, stack)| {
            map.observe(outcome, stack).map(|(result, winner)| json!([name, result, winner]))
        })).collect::<Vec<_>>();
        write_json_line(writer, &json!({ "index": index, "status": status, "reason": reason, "layer": row.layer,
            "canonical": outcome.and_then(|outcome| outcome.canonical), "scope": outcome.and_then(|outcome| outcome.scope).map(|scope| scope.label()),
            "alternate_target": outcome.and_then(|outcome| outcome.alternate_target),
            "focus_samples": observations,
        }));
    }
}

#[gpui_kit::test]
#[ignore = "fetches the 19 fixed Zed 1.33.0 URLs into an owned temporary directory under target"]
fn keyboard_profiles_pinned_zed_acceptance(cx: &mut TestAppContext) {
    let root = fixture();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let bundle = runtime.block_on(SourceBundle::download()).unwrap();
    let store = KeymapStore::new(root.path()).unwrap();
    store.cache_official(&bundle).unwrap();
    let OfficialCache::Ready(cached) = store.official().unwrap() else { panic!("expected the complete local cache") };
    assert_eq!(cached, bundle);
    assert_eq!(bundle.assets.len(), ASSETS.len());
    let target = root.path().parent().unwrap();
    let mut ledger = tempfile::Builder::new().prefix("revers-keymap-coverage-").suffix(".jsonl").tempfile_in(target).unwrap();
    let mut writer = BufWriter::new(ledger.as_file_mut());
    let catalog = Inventory::build(&cached, ProfileChoice::default());
    assert_eq!(catalog.rows.len(), 4748);
    write_catalog(&mut writer, &catalog);
    cx.update(crate::init);
    let window = cx.add_window(|_, _| TestView);
    window.update(cx, |_, window, cx| {
        for os in TargetOs::ALL {
            for base in ZedBase::ALL {
                let choice = ProfileChoice { os, base, ..ProfileChoice::default() };
                let inventory = Inventory::build(&cached, choice);
                let prepared = install::prepare(&inventory.candidates(), choice.include_revers_defaults, cx).unwrap();
                if os == TargetOs::Windows && base == ZedBase::Emacs {
                    for (key, name) in [("ctrl-p", "file_finder::Toggle"), ("ctrl-n", "workspace::NewFile")] {
                        let row = inventory.rows.iter().find(|row| row.origin.source == SourceId::Asset("linux/emacs.json")
                            && row.keys == key && matches!(row.candidate.as_ref().map(|candidate| &candidate.intent),
                                Some(BindingIntent::Unbind(action)) if action.name == name)).unwrap();
                        assert!(prepared.outcomes().iter().any(|outcome| outcome.origin == row.origin
                            && matches!(outcome.outcome, BindingDisposition::Unbind) && outcome.canonical.is_some()));
                    }
                    let transpose = inventory.rows.iter().find(|row| row.origin.source == SourceId::Asset("linux/emacs.json")
                        && row.keys == "ctrl-t" && matches!(row.candidate.as_ref().map(|candidate| &candidate.intent),
                            Some(BindingIntent::Bind(action)) if action.name == "editor::Transpose")).unwrap();
                    assert!(prepared.outcomes().iter().any(|outcome| outcome.origin == transpose.origin
                        && matches!(outcome.outcome, BindingDisposition::Unsupported(
                            crate::workspace::keymap_actions::BindingReason::Unsupported(_)))));
                }
                report(&inventory, &prepared, choice);
                write_profile(&mut writer, &inventory, &prepared, choice, cx);
            }
        }
        for os in TargetOs::ALL {
            for (vim, helix, disable_ai) in [(true, false, false), (false, true, false), (true, true, false), (false, false, true)] {
                let choice = ProfileChoice { os, vim, helix, disable_ai, ..ProfileChoice::default() };
                let inventory = Inventory::build(&cached, choice);
                assert_eq!(
                    inventory.sources.iter().filter(|source| source.id.path() == "vim.json" && source.active).count(),
                    if vim || helix { 1 } else { 0 },
                );
                let prepared = install::prepare(&inventory.candidates(), choice.include_revers_defaults, cx).unwrap();
                report(&inventory, &prepared, choice);
                write_profile(&mut writer, &inventory, &prepared, choice, cx);
            }
        }
        if TargetOs::host() != TargetOs::Windows { return }
        let choice = ProfileChoice::default();
        let inventory = Inventory::build(&cached, choice);
        let candidates = inventory.candidates();
        let mut prepared = install::prepare(&candidates, choice.include_revers_defaults, cx).unwrap();
        let canonical = crate::workspace::keymap_actions::resolve("zed::OpenKeymap", None).unwrap().action.name();
        let picked = prepared.outcomes().iter().zip(&candidates).find(|(row, candidate)| {
            matches!(row.outcome, BindingDisposition::Bound { .. }) && row.canonical == Some(canonical)
                && candidate.keys.replace("secondary-", "ctrl-") == "ctrl-k ctrl-s"
        }).expect("active Windows / VS Code sources must supply the documented Ctrl+K Ctrl+S action");
        println!("Windows / VS Code Ctrl+K Ctrl+S prepared from {}", picked.0.origin.source.path());
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
        let stack = ["Workbench os=windows", "SourcePane", "SourceEditor", "SourceBuffer", "Input mode=editor"]
            .map(|context| KeyContext::parse(context).unwrap());
        let keys = [Keystroke::parse("ctrl-k").unwrap(), Keystroke::parse("ctrl-s").unwrap()];
        assert_eq!(effective(cx, &keys, &stack), Some(canonical), "GPUI resolver with the explicit fixture focus stack");
    }).unwrap();
    writer.flush().unwrap();
    drop(writer);
    let (_, path) = ledger.keep().unwrap();
    println!("Local pinned keymap coverage: {}", path.display());
}
