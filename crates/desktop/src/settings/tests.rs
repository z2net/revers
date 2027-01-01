use std::{fs, path::Path, time::{Duration, Instant}};

use anyhow::Result;
use gpui_kit::{AppContext, Modifiers, TestAppContext, VisualTestContext, px, size};

use super::{
    Binding, BindingKind, BuiltinLanguage, EditorPreferences, ExtensionChange, ExtensionManifest, InstallPreview,
    LanguagePolicy, SettingsChange, SettingsFile, SettingsPage, SettingsStatus, StartupView, WorkspaceSettings,
    load_at, read_manifest, storage,
};
use crate::source::is_runnable_bash_path;

fn manifest() -> ExtensionManifest {
    ExtensionManifest {
        schema_version: 1, id: "local-example".into(), name: "Local example".into(),
        bindings: vec![
            Binding { kind: BindingKind::Suffix, value: "task".into(), language: BuiltinLanguage::Bash },
            Binding { kind: BindingKind::Filename, value: "Examplefile".into(), language: BuiltinLanguage::TypeScript },
        ],
    }
}

#[test]
fn language_ids_round_trip_and_aliases_do_not_enable_bash_run() -> Result<()> {
    for language in BuiltinLanguage::ALL {
        let json = serde_json::to_value(language)?;
        assert_eq!(json, language.id());
        assert_eq!(serde_json::from_value::<BuiltinLanguage>(json)?, language);
    }
    let mut policy = LanguagePolicy::default();
    let manifest = manifest();
    assert_eq!(policy.preview_install(&manifest)?, InstallPreview::Ready);
    policy.apply(ExtensionChange::Install(manifest.clone()))?;
    assert_eq!(policy.preview_install(&manifest)?, InstallPreview::AlreadyInstalled);
    let alias = std::path::Path::new("hello.TASK");
    let bash = std::path::Path::new("hello.BASH");
    assert_eq!(policy.language_for(alias), "bash");
    assert!(!is_runnable_bash_path(alias));
    policy.apply(ExtensionChange::SetBuiltinEnabled { language: BuiltinLanguage::Bash, enabled: false })?;
    assert_eq!(policy.language_for(bash), "text");
    assert!(is_runnable_bash_path(bash));
    assert_eq!(policy.language_for(std::path::Path::new("examplefile")), "typescript");
    policy.apply(ExtensionChange::SetInstalledEnabled { id: manifest.id.clone(), enabled: false })?;
    assert_eq!(policy.language_for(std::path::Path::new("examplefile")), "text");
    assert_eq!(policy.installed().len(), 1);
    let overlap = ExtensionManifest { id: "overlap".into(), ..manifest.clone() };
    assert!(policy.preview_install(&overlap).is_err());
    policy.apply(ExtensionChange::Remove { id: manifest.id })?;
    assert_eq!(policy.preview_install(&overlap)?, InstallPreview::Ready);
    Ok(())
}

#[test]
fn settings_commit_preserves_extensions_and_rejects_stale_or_damaged_input() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("settings.json");
    let default = load_at(path.clone());
    assert_eq!(default.file.startup_view, StartupView::Welcome);
    assert_eq!(default.file.editor, EditorPreferences::default());
    assert!(!path.exists());

    let mut installed = SettingsFile::default();
    installed.extensions.apply(ExtensionChange::Install(manifest()))?;
    storage::commit(&path, None, &installed)?;
    let mut configured = installed.clone();
    configured.startup_view = StartupView::Editor;
    configured.editor.font_size_px = 22.;
    storage::commit(&path, Some(&installed), &configured)?;
    assert!(storage::commit(&path, Some(&installed), &SettingsFile::default()).is_err());
    assert_eq!(storage::load(&path)?, Some(configured.clone()));
    let mut reset = configured.clone();
    reset.editor = EditorPreferences::default();
    storage::commit(&path, Some(&configured), &reset)?;
    assert_eq!(load_at(path.clone()).file, reset);
    assert_eq!(reset.extensions, installed.extensions);

    fs::write(&path, b"{ incomplete")?;
    let invalid = load_at(path.clone());
    assert!(matches!(invalid.status, SettingsStatus::Error(_)));
    assert_eq!(invalid.file, SettingsFile::default());
    assert!(storage::commit(&path, None, &SettingsFile::default()).is_err());
    assert_eq!(fs::read(path)?, b"{ incomplete");
    assert!(read_manifest(folder.path()).is_err());
    Ok(())
}

#[gpui_kit::test]
fn narrow_settings_search_and_apply_keep_a_startup_change_from_welcome(cx: &mut TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::test::TestQueryExt;

    use crate::workspace::tests::{click, frame};

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("settings.json");
    cx.update(gpui_kit::init);
    let settings = cx.new(|_| WorkspaceSettings::new(load_at(path.clone())));
    let handle = cx.add_window(|window, cx| {
        let panel = cx.new(|cx| SettingsPage::new(settings.clone(), window, cx));
        Root::new(panel, window, cx)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(360.), px(680.)));
    frame(&mut visual);
    let search = visual.update(|window, _| window.find_by_label("Search settings").bounds().center());
    visual.simulate_click(search, Modifiers::none());
    visual.simulate_input("wrap");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.try_find_by_label("Editor font size").is_none()));
    assert!(visual.update(|window, _| window.find_by_label("Wrap long lines").visible()));
    click(&mut visual, "settings-wrap");
    settings.update(cx, |settings, cx| assert!(settings.submit(SettingsChange::Startup(StartupView::Editor), cx)));
    frame(&mut visual);
    assert_eq!(settings.read_with(cx, |settings, _| settings.startup_view()), StartupView::Editor);
    click(&mut visual, "settings-apply");
    let stored = storage::load(&path).unwrap().unwrap();
    assert_eq!(stored.startup_view, StartupView::Editor);
    assert!(!stored.editor.soft_wrap);
}

#[gpui_kit::test]
fn zed_jsonc_preview_preserves_unmapped_and_unspecified_preferences(cx: &mut TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::test::{TestQueryExt, TestWindowExt};

    use crate::workspace::tests::{click, frame};

    fn wait(visual: &mut VisualTestContext, message: &str, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            frame(visual);
            if ready(visual) {
                return;
            }
            assert!(Instant::now() < deadline, "Timed out waiting for {message}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn pick(visual: &mut VisualTestContext, file: &Path, cx: &mut TestAppContext) {
        click(visual, "settings-import-zed");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![file.to_owned()]));
        wait(visual, "Zed preview", |visual| visual.update(|window, _| {
            window.try_find("use-zed-settings").is_some()
        }));
    }

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("revers-settings.json");
    let zed = folder.path().join("zed-settings.json");
    let update = folder.path().join("zed-update.json");
    let first = concat!(
        "\u{feff}{\r\n",
        "  // Global preferences\r\n",
        "  \"buffer_font_size\": 18.5,\r\n",
        "  \"tab_size\": 8,\r\n",
        "  \"soft_wrap\": \"bounded\",\r\n",
        "  \"gutter\": {\"line_numbers\": false,},\r\n",
        "  \"unrelated_url\": \"https://example.test/keep/*literal*/\",\r\n",
        "  \"base_keymap\": \"VSCode\", \"vim_mode\": true, \"disable_ai\": true,\r\n",
        "}\r\n",
    );
    let second = "{ /* Set only two fields. */ \"tab_size\": 2, \"soft_wrap\": \"editor_width\", }";
    fs::write(&zed, first).unwrap();
    fs::write(&update, second).unwrap();
    let mut previous = SettingsFile { startup_view: StartupView::Editor,
        editor: EditorPreferences { font_size_px: 22., tab_columns: 4, soft_wrap: false, line_numbers: true },
        ..SettingsFile::default() };
    previous.extensions.apply(ExtensionChange::Install(manifest())).unwrap();
    storage::commit(&path, None, &previous).unwrap();
    let original = fs::read(&path).unwrap();
    cx.update(gpui_kit::init);
    cx.background_executor.allow_parking();
    let settings = cx.new(|_| WorkspaceSettings::new(load_at(path.clone())));
    let handle = cx.add_window(|window, cx| {
        let panel = cx.new(|cx| SettingsPage::new(settings.clone(), window, cx));
        Root::new(panel, window, cx)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(680.), px(750.)));
    frame(&mut visual);

    let search = visual.update(|window, _| window.find_by_label("Search settings").bounds().center());
    visual.simulate_click(search, Modifiers::none());
    visual.simulate_input("import from zed");
    frame(&mut visual);
    click(&mut visual, "settings-import-zed");
    cx.simulate_path_prompt_response(|_| None);
    frame(&mut visual);
    assert!(visual.update(|window, _| window.try_find("use-zed-settings").is_none()));
    assert_eq!(fs::read(&path).unwrap(), original);

    pick(&mut visual, &zed, cx);
    let status = |visual: &mut VisualTestContext, text: &str| visual.update(|window, _| {
        window.elements().iter().any(|element| element.value() == Some(text))
    });
    assert!(status(&mut visual, "Zed: 18.5 px · Ready to import"));
    assert!(status(&mut visual, "Zed: Unsupported · Revers supports tab sizes 2 and 4."));
    assert!(status(&mut visual, "Zed: Unsupported · Revers cannot import column-based wrapping."));
    visual.simulate_keystrokes("escape");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.try_find("use-zed-settings").is_none()));
    assert_eq!(fs::read(&path).unwrap(), original);

    pick(&mut visual, &zed, cx);
    click(&mut visual, "use-zed-settings");
    assert_eq!(fs::read(&path).unwrap(), original);
    click(&mut visual, "settings-cancel");
    assert_eq!(fs::read(&path).unwrap(), original);
    pick(&mut visual, &zed, cx);
    click(&mut visual, "use-zed-settings");
    click(&mut visual, "settings-apply");
    wait(&mut visual, "saved editor preferences", |_| {
        settings.read_with(cx, |settings, _| settings.editor().font_size_px == 18.5)
    });
    let stored = storage::load(&path).unwrap().unwrap();
    assert_eq!(stored.editor, EditorPreferences { font_size_px: 18.5, line_numbers: false, ..previous.editor });
    assert_eq!(stored.startup_view, previous.startup_view);
    assert_eq!(stored.extensions, previous.extensions);
    assert_eq!(stored.environments, previous.environments);

    pick(&mut visual, &update, cx);
    assert!(status(&mut visual, "Zed: Not set"));
    click(&mut visual, "use-zed-settings");
    click(&mut visual, "settings-apply");
    wait(&mut visual, "saved tab and wrapping preferences", |_| {
        settings.read_with(cx, |settings, _| settings.editor().tab_columns == 2)
    });
    assert_eq!(storage::load(&path).unwrap().unwrap().editor,
        EditorPreferences { tab_columns: 2, soft_wrap: true, ..stored.editor });
    assert_eq!(fs::read(&zed).unwrap(), first.as_bytes());
    assert_eq!(fs::read(&update).unwrap(), second.as_bytes());

    let duplicate = r#"{"gutter":{"line_numbers":false,"line_\u006eumbers":true}}"#;
    assert!(crate::zed_jsonc::parse_ast(duplicate).unwrap_err().to_string().contains("Duplicate JSONC property"));
    assert!(crate::zed_jsonc::parse_ordered(duplicate).unwrap().is_some());
    assert!(crate::zed_jsonc::parse_ast(r#"{"a":1 "b":2}"#).is_err());
}
