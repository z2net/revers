use std::{path::PathBuf, time::{Duration, Instant}};

use gpui_kit::base::Root;
use gpui_kit::test::TestQueryExt;
use gpui_kit::{AppContext, Entity, TestAppContext, VisualTestContext, px, size};

use crate::settings::{LoadedSettings, StartupView, load_at};

use super::{Mode, Right, Workspace, WorkspacePage, pages::PAGES_PANEL, tests::{click, command, frame}};

fn open(root: PathBuf, loaded: LoadedSettings, cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
    cx.update(crate::init);
    mount(root, loaded, cx)
}

fn mount(root: PathBuf, loaded: LoadedSettings, cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
    let mut workspace = None;
    let handle = cx.add_window(|window, cx| {
        let view = cx.new(|cx| Workspace::with_settings(root, loaded, window, cx));
        workspace = Some(view.clone());
        Root::new(view, window, cx)
    });
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    frame(&mut visual);
    (workspace.unwrap(), visual)
}

fn page(workspace: &Entity<Workspace>, cx: &TestAppContext) -> Option<WorkspacePage> {
    workspace.read_with(cx, |workspace, cx| {
        workspace.layout().visible(PAGES_PANEL, cx).then(|| workspace.pages.read(cx).current)
    })
}

#[gpui_kit::test]
fn welcome_at_narrow_start_keeps_cancelled_pickers_and_reuses_the_initial_untitled(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let loaded = load_at(root.path().join("settings.json"));
    let (workspace, mut visual) = open(root.path().to_owned(), loaded, cx);
    visual.simulate_resize(size(px(680.), px(750.)));
    frame(&mut visual);
    assert!(page(&workspace, cx) == Some(WorkspacePage::Welcome));
    assert!(!workspace.read_with(cx, |workspace, cx| workspace.layout().area.read(cx).is_dock_open(Right)));

    visual.simulate_keystrokes("secondary-o");
    frame(&mut visual);
    assert!(cx.did_prompt_for_paths(), "no dialog for Ctrl+O");
    cx.simulate_path_prompt_response(|_| None);
    frame(&mut visual);
    for picker in ["welcome-file", "welcome-folder", "welcome-folder", "welcome-binary", "welcome-binary"] {
        click(&mut visual, picker);
        assert!(cx.did_prompt_for_paths(), "no dialog for {picker}");
        cx.simulate_path_prompt_response(|_| None);
        frame(&mut visual);
        assert!(page(&workspace, cx) == Some(WorkspacePage::Welcome));
    }

    visual.simulate_keystrokes("secondary-n");
    frame(&mut visual);
    assert!(page(&workspace, cx).is_none());
    assert_eq!(visual.update(|window, _| window.find_all_by_label("untitled").len()), 1);
    visual.simulate_input("startup draft");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.sources.read(cx).text(cx).is_some_and(|text| text == "startup draft")
    }));
}

#[gpui_kit::test]
fn settings_and_extensions_return_to_the_same_ade_context(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (workspace, mut visual) = open(
        root.path().to_owned(), LoadedSettings::transient(StartupView::Welcome), cx,
    );
    click(&mut visual, "welcome-agent");
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.mode == Mode::Ade && !workspace.agents.read(cx).running()
    }));
    visual.update(|window, cx| workspace.update(cx, |workspace, cx| {
        workspace.agents.update(cx, |agent, cx| agent.attach("retained draft".into(), window, cx));
    }));
    visual.simulate_keystrokes("secondary-,");
    frame(&mut visual);
    assert!(page(&workspace, cx) == Some(WorkspacePage::Settings));
    visual.simulate_keystrokes("secondary-shift-x");
    frame(&mut visual);
    assert!(page(&workspace, cx) == Some(WorkspacePage::Extensions));
    click(&mut visual, "workspace-page-back");
    assert!(page(&workspace, cx).is_none());
    assert!(workspace.read_with(cx, |workspace, cx| {
        workspace.mode == Mode::Ade && workspace.agents.read(cx).dirty(cx)
    }));
    for _ in 0..2 {
        command(&mut visual, "welcome");
        assert!(page(&workspace, cx) == Some(WorkspacePage::Welcome));
        click(&mut visual, "welcome-agent");
        assert!(page(&workspace, cx).is_none());
        assert!(workspace.read_with(cx, |workspace, cx| {
            workspace.mode == Mode::Ade && workspace.agents.read(cx).dirty(cx)
                && !workspace.agents.read(cx).running()
        }));
    }
}

#[gpui_kit::test]
fn startup_preference_is_read_from_an_isolated_settings_file(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let (workspace, mut visual) = open(root.path().to_owned(), load_at(path.clone()), cx);
    click(&mut visual, "welcome-startup");
    let deadline = Instant::now() + Duration::from_secs(8);
    while workspace.read_with(cx, |workspace, cx| workspace.settings.read(cx).startup_view()) != StartupView::Editor {
        assert!(Instant::now() < deadline, "startup preference did not commit");
        frame(&mut visual);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(page(&workspace, cx) == Some(WorkspacePage::Welcome));
    let (reopened, mut visual) = mount(root.path().to_owned(), load_at(path), cx);
    assert!(page(&reopened, cx).is_none());
    visual.simulate_input("direct editor");
    assert!(reopened.read_with(cx, |workspace, cx| {
        workspace.sources.read(cx).text(cx).is_some_and(|text| text == "direct editor")
    }));
}

#[gpui_kit::test]
fn accepted_welcome_file_and_folder_picks_reach_the_existing_workspace(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("input with spaces.rs");
    let folder = root.path().join("selected folder");
    std::fs::write(&path, "let opened = true;\n").unwrap();
    std::fs::create_dir(&folder).unwrap();
    let expected_path = path.canonicalize().unwrap();
    let expected_root = folder.canonicalize().unwrap();
    let (workspace, mut visual) = open(
        root.path().to_owned(), LoadedSettings::transient(StartupView::Welcome), cx,
    );
    click(&mut visual, "welcome-file");
    cx.simulate_path_prompt_response(move |_| Some(vec![path]));
    frame(&mut visual);
    assert!(page(&workspace, cx).is_none());
    assert_eq!(workspace.read_with(cx, |workspace, cx| workspace.sources.read(cx).path()), Some(expected_path));
    command(&mut visual, "welcome");
    click(&mut visual, "welcome-folder");
    cx.simulate_path_prompt_response(move |_| Some(vec![folder]));
    frame(&mut visual);
    assert!(page(&workspace, cx).is_none());
    assert_eq!(workspace.read_with(cx, |workspace, _| workspace.root.clone()), expected_root);
}

#[gpui_kit::test]
fn malformed_startup_setting_keeps_settings_accessible(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    std::fs::write(&path, "{").unwrap();
    let (workspace, mut visual) = open(root.path().to_owned(), load_at(path), cx);
    assert!(page(&workspace, cx) == Some(WorkspacePage::Welcome));
    assert!(!workspace.read_with(cx, |workspace, cx| workspace.settings.read(cx).can_write()));
    click(&mut visual, "welcome-settings");
    assert!(page(&workspace, cx) == Some(WorkspacePage::Settings));
    assert!(workspace.read_with(cx, |workspace, cx| matches!(
        workspace.settings.read(cx).status(), crate::settings::SettingsStatus::Error(message) if !message.is_empty()
    )));
}
