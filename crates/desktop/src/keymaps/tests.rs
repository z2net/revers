use std::{fs, path::Path};

use gpui_kit::{App, IntoElement, KeyContext, Keystroke, Render, TestAppContext, Window, div};

use super::catalog::{ASSETS, ProfileChoice, TargetOs, ZedBase};
use super::install::{self, ApplyState, BindingDisposition, PreparedBindings};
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
    cx.update(crate::init);
    let window = cx.add_window(|_, _| TestView);
    window.update(cx, |_, window, cx| {
        for os in TargetOs::ALL {
            for base in ZedBase::ALL {
                let choice = ProfileChoice { os, base, ..ProfileChoice::default() };
                let inventory = Inventory::build(&cached, choice);
                let prepared = install::prepare(&inventory.candidates(), choice.include_revers_defaults, cx).unwrap();
                report(&inventory, &prepared, choice);
            }
        }
        for (vim, helix) in [(true, false), (true, true)] {
            let choice = ProfileChoice { os: TargetOs::Windows, vim, helix, ..ProfileChoice::default() };
            let inventory = Inventory::build(&cached, choice);
            assert_eq!(inventory.sources.iter().filter(|source| source.id.path() == "vim.json" && source.active).count(), 1);
            let prepared = install::prepare(&inventory.candidates(), choice.include_revers_defaults, cx).unwrap();
            report(&inventory, &prepared, choice);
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
}
