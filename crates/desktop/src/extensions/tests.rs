use std::fs;

use gpui_kit::base::Root;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AppContext, Context, Entity, Focusable, IntoElement, Modifiers, Render, Subscription, TestAppContext,
    VisualTestContext, Window, px, size};

use crate::editor::Sources;
use crate::settings::{SettingsStatus, WorkspaceSettings, load_at};
use crate::workspace::tests::{click, frame};
use super::ExtensionsPage;

struct Harness {
    extensions: Entity<ExtensionsPage>,
    sources: Entity<Sources>,
    show_source: bool,
    _settings_link: Subscription,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.show_source { self.sources.clone().into_any_element() }
        else { self.extensions.clone().into_any_element() }
    }
}

#[gpui_kit::test]
fn local_extension_preview_install_disable_and_remove_update_the_open_editor(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let profile = folder.path().join("settings.json");
    let manifest = folder.path().join("header-bindings.json");
    let invalid = folder.path().join("invalid.json");
    let source = folder.path().join("demo.hxx");
    let description = br#"{"schema_version":1,"id":"local-headers","name":"Local Headers","bindings":[
        {"kind":"suffix","value":"hxx","language":"cpp"},{"kind":"suffix","value":"task","language":"bash"}]}"#;
    fs::write(&manifest, description).unwrap();
    fs::write(&invalid, br#"{"schema_version":2}"#).unwrap();
    fs::write(&source, "int answer();\n").unwrap();
    cx.update(gpui_kit::init);
    let settings = cx.new(|_| WorkspaceSettings::new(load_at(profile.clone())));
    let mut harness = None;
    let handle = cx.open_window(size(px(900.), px(680.)), |window, cx| {
        let extensions = cx.new(|cx| ExtensionsPage::new(settings.clone(), window, cx));
        let sources = cx.new(|cx| Sources::new(folder.path().into(), window, cx));
        sources.update(cx, |sources, cx| sources.open(source.clone(), None, window, cx));
        let child = cx.new(|cx: &mut Context<Harness>| {
            let target = sources.clone();
            let link = cx.observe_in(&settings, window, move |_, settings, window, cx| {
                let settings = settings.read(cx);
                let (editor, languages) = (*settings.editor(), settings.languages().clone());
                target.update(cx, |sources, cx| sources.apply_settings(&editor, &languages, window, cx));
            });
            Harness { extensions, sources, show_source: false, _settings_link: link }
        });
        harness = Some(child.clone());
        Root::new(child, window, cx)
    });
    let harness = harness.unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    let language = |visual: &mut VisualTestContext| visual.update(|_, cx| {
        harness.read(cx).sources.read(cx).editor_status(cx).unwrap().language
    });
    assert_eq!(language(&mut visual), "Plain text");
    let show_source = |visual: &mut VisualTestContext, show| {
        visual.update(|_, cx| harness.update(cx, |harness, cx| { harness.show_source = show; cx.notify(); }));
        frame(visual);
    };
    show_source(&mut visual, true);
    visual.update(|window, cx| harness.read(cx).sources.read(cx).focus_handle(cx).focus(window, cx));
    visual.simulate_input("// draft");
    let position = visual.update(|_, cx| {
        let editor = harness.read(cx).sources.read(cx);
        assert!(editor.dirty());
        let status = editor.editor_status(cx).unwrap();
        (status.line, status.column)
    });
    show_source(&mut visual, false);
    click(&mut visual, ("extensions-filter-option", 2usize));
    let search = visual.update(|window, _| window.find_by_label("Search Extensions").bounds().center());
    visual.simulate_click(search, Modifiers::none());
    visual.simulate_input(".hxx");
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find("extension-preview-cpp-headers").visible()));
    click(&mut visual, "extension-preview-cpp-headers");
    click(&mut visual, "extension-preview-cancel");
    assert!(!profile.exists());

    click(&mut visual, "extensions-install-file");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    frame(&mut visual);
    click(&mut visual, "extensions-install-file");
    cx.simulate_path_prompt_response(|_| Some(vec![invalid.clone()]));
    frame(&mut visual);
    assert!(visual.update(|window, _| window.try_find("extension-install").is_none()));
    assert!(!profile.exists());
    click(&mut visual, "extensions-install-file");
    cx.simulate_path_prompt_response(|_| Some(vec![manifest.clone()]));
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find("extension-install").visible()));
    click(&mut visual, "extension-install");
    assert!(profile.exists());
    assert_eq!(language(&mut visual), "C++");
    assert!(!crate::source::is_runnable_bash_path(std::path::Path::new("script.task")));
    click(&mut visual, ("extensions-filter-option", 1usize));
    click(&mut visual, "extension-toggle-local-headers");
    assert_eq!(language(&mut visual), "Plain text");
    click(&mut visual, "extension-toggle-local-headers");
    assert_eq!(language(&mut visual), "C++");
    click(&mut visual, "extension-remove-local-headers");
    click(&mut visual, "extension-preview-cancel");
    assert_eq!(language(&mut visual), "C++");
    click(&mut visual, "extension-remove-local-headers");
    click(&mut visual, "extension-remove-confirm");
    assert_eq!(language(&mut visual), "Plain text");
    assert_eq!(fs::read(manifest).unwrap(), description);
    show_source(&mut visual, true);
    visual.update(|_, cx| {
        let sources = harness.read(cx).sources.read(cx);
        assert_eq!(sources.path(), Some(source.canonicalize().unwrap()));
        assert!(sources.dirty());
        let status = sources.editor_status(cx).unwrap();
        assert_eq!(status.language, "Plain text");
        assert_eq!((status.line, status.column), position);
    });
    assert!(visual.update(|_, cx| {
        let reloaded = WorkspaceSettings::new(load_at(profile));
        reloaded.languages().installed().is_empty() && settings.read(cx).status() == &SettingsStatus::Ready
    }));
}
