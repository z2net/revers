use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use git2::{Repository, Signature};

use super::{GitPanel, PANEL, Preview, Status, repository};
use super::repository::{Change, Group, MAX_PREVIEW_BYTES, Preview as LoadedPreview, Scan};
use crate::editor::FileAction;
use crate::keymaps::{catalog::{ProfileChoice, ZedBase}, install, inventory::Inventory, source::SourceBundle};
use crate::scoped_files::ScopedRoot;
use crate::workspace::{Mode, tests::{click, command, frame, open}};
use gpui_kit::component::WindowExt;
use gpui_kit::component::diff::DiffSide;
use gpui_kit::{TestAppContext, VisualTestContext};

fn changes(root: &Path) -> Vec<Change> {
    let Scan::Changes(changes) = repository::scan(root).unwrap() else { panic!("expected a Git checkout") };
    changes
}

fn change_at<'a>(changes: &'a [Change], group: Group, path: &str) -> &'a Change {
    changes.iter().find(|change| change.key.group == group && change.key.new_path == path.as_bytes())
        .unwrap_or_else(|| panic!("missing {group:?} change for {path}"))
}

fn patch_lines(root: &Path, change: &Change) -> Vec<(DiffSide, usize, String)> {
    let LoadedPreview::Text { files, .. } = repository::preview(root, change).unwrap() else {
        panic!("expected text preview for {}", change.label())
    };
    files.iter().flat_map(|file| file.source_lines())
        .map(|(position, text)| (position.side(), position.line(), text.to_string())).collect()
}

fn wait(visual: &mut VisualTestContext, observation: &str, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !ready(visual) {
        assert!(Instant::now() < deadline, "Git Changes did not show {observation}");
        frame(visual);
        std::thread::sleep(Duration::from_millis(10));
    }
    frame(visual);
}

#[gpui_kit::test]
fn git_changes_postlogic(cx: &mut TestAppContext) {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
    let fixture = tempfile::Builder::new().prefix("git-changes-").tempdir_in(target).unwrap();
    let root = fixture.path().join("checkout");
    let empty = tempfile::tempdir().unwrap();
    let empty_root = empty.path().canonicalize().unwrap();
    for ancestor in empty_root.ancestors() {
        assert!(!ancestor.join(".git").exists() && !ancestor.join("HEAD").is_file(),
            "the OS temporary directory resides within Git metadata");
    }
    assert!(matches!(repository::scan(&empty_root).unwrap(), Scan::NoRepository));
    let bare_root = fixture.path().join("bare");
    let _bare = Repository::init_bare(&bare_root).unwrap();
    assert!(repository::scan(&bare_root).is_err());

    let repo = Repository::init(&root).unwrap();
    let mut config = repo.config().unwrap();
    config.set_bool("core.autocrlf", false).unwrap();
    config.set_str("diff.external", "fixture-program-that-does-not-exist").unwrap();
    config.set_str("diff.fixture.command", "fixture-program-that-does-not-exist").unwrap();
    config.set_str("filter.fixture.clean", "fixture-program-that-does-not-exist").unwrap();
    assert!(changes(&root).is_empty());
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::create_dir(root.join("nested-sibling")).unwrap();
    let partial = "nested/space [a].txt";
    let initial_text = "first\nsecond\nHEAD line\nlast\n";
    let staged_text = "first\nsecond\nindex line\nlast\n";
    let working_text = "first\nsecond\nworktree line\nlast\n";
    let rename_text = "One line to rename\nSecond line to rename\nThird line to rename\nFourth line to rename\n";
    let originals: &[(&str, &[u8])] = &[
        (partial, initial_text.as_bytes()), ("nested/delete.txt", b"old content\n"),
        ("nested/old staged.txt", rename_text.as_bytes()), ("nested/old unstaged.txt", rename_text.as_bytes()),
        ("nested/mode.txt", b"same text\n"), ("nested/stat.txt", b"same stat-cache content\n"),
        ("nested/binary.bin", b"\x00before\n"), (".gitignore", b"*.ignored\n"),
        (".gitattributes", b"nested/*.txt diff=fixture filter=fixture\n"),
    ];
    let mut index = repo.index().unwrap();
    for (name, bytes) in originals {
        fs::write(root.join(name), bytes).unwrap();
        index.add_path(Path::new(name)).unwrap();
    }
    index.write().unwrap();
    let unborn = changes(&root);
    assert!(patch_lines(&root, change_at(&unborn, Group::Staged, partial)).contains(&(
        DiffSide::Modified, 3, "HEAD line".into(),
    )));
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    assert!(changes(&root).is_empty());

    fs::write(root.join(partial), staged_text).unwrap();
    index.add_path(Path::new(partial)).unwrap();
    fs::write(root.join(partial), working_text).unwrap();
    fs::remove_file(nested.join("delete.txt")).unwrap();
    fs::rename(nested.join("old staged.txt"), nested.join("new staged.txt")).unwrap();
    index.remove_path(Path::new("nested/old staged.txt")).unwrap();
    index.add_path(Path::new("nested/new staged.txt")).unwrap();
    fs::rename(nested.join("old unstaged.txt"), nested.join("new unstaged.txt")).unwrap();
    let mut mode = index.get_path(Path::new("nested/mode.txt"), 0).unwrap();
    mode.mode = 0o100755;
    index.add(&mode).unwrap();
    index.write().unwrap();
    OpenOptions::new().write(true).open(nested.join("stat.txt")).unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(900_000_000)).unwrap();
    let index_path = repo.path().join("index");
    let index_bytes = fs::read(&index_path).unwrap();
    fs::write(nested.join("fresh.txt"), "fresh untracked\n").unwrap();
    fs::write(nested.join("secret.ignored"), "ignored\n").unwrap();
    fs::write(nested.join("binary.bin"), b"\x00after\n").unwrap();
    fs::write(root.join("nested-sibling/outside.txt"), "outside workspace\n").unwrap();
    File::create(nested.join("large.txt")).unwrap().set_len(MAX_PREVIEW_BYTES as u64 + 1).unwrap();

    let rows = changes(&nested);
    let staged = change_at(&rows, Group::Staged, partial);
    let unstaged = change_at(&rows, Group::Unstaged, partial);
    let staged_lines = patch_lines(&nested, staged);
    let unstaged_lines = patch_lines(&nested, unstaged);
    assert!(staged_lines.contains(&(DiffSide::Original, 3, "HEAD line".into())));
    assert!(staged_lines.contains(&(DiffSide::Modified, 3, "index line".into())));
    assert!(unstaged_lines.contains(&(DiffSide::Original, 3, "index line".into())));
    assert!(unstaged_lines.contains(&(DiffSide::Modified, 3, "worktree line".into())));
    assert!(rows.iter().all(|change| !change.label().contains("secret.ignored") && !change.label().contains("outside.txt")));
    assert!(patch_lines(&nested, change_at(&rows, Group::Untracked, "nested/fresh.txt"))
        .contains(&(DiffSide::Modified, 1, "fresh untracked".into())));
    for (group, old, new) in [
        (Group::Staged, "nested/old staged.txt", "nested/new staged.txt"),
        (Group::Unstaged, "nested/old unstaged.txt", "nested/new unstaged.txt"),
    ] {
        let rename = change_at(&rows, group, new);
        assert_eq!(rename.key.old_path, old.as_bytes());
        assert_eq!(rename.status(), "Renamed");
        assert!(matches!(repository::preview(&nested, rename).unwrap(), LoadedPreview::Detail(_, Some(_))));
    }
    let deletion = rows.iter().find(|change| change.status() == "Deleted" && change.label().ends_with("delete.txt"))
        .unwrap();
    assert!(matches!(repository::preview(&nested, deletion).unwrap(), LoadedPreview::Text { source: None, .. }));
    assert!(patch_lines(&nested, deletion).contains(&(DiffSide::Original, 1, "old content".into())));
    for (group, file, message) in [
        (Group::Staged, "nested/mode.txt", "No text differences"),
        (Group::Unstaged, "nested/binary.bin", "Binary file"),
        (Group::Untracked, "nested/large.txt", "16 MiB"),
    ] {
        let preview = repository::preview(&nested, change_at(&rows, group, file)).unwrap();
        assert!(matches!(preview, LoadedPreview::Detail(text, _) if text.contains(message)));
    }
    assert!(ScopedRoot::open(&nested.canonicalize().unwrap()).unwrap()
        .open_file(Path::new("../nested-sibling/outside.txt")).is_err());

    let (window, workspace) = open(cx, nested.clone());
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    frame(&mut visual);
    command(&mut visual, "show git changes");
    let git = workspace.read_with(cx, |workspace, cx| {
        assert!(workspace.layout().visible(PANEL, cx));
        workspace.git.clone()
    });
    wait(&mut visual, "the first status", |visual| {
        visual.update(|_, cx| matches!(git.read(cx).status, Status::Ready(_)))
    });
    let profile = Inventory::build(&SourceBundle {
        user_keymap: Some(r#"[
            {"context":"GitPanel && (ChangesList || HistoryList) && !GitBranchSelector && !GitRepositorySelector",
             "bindings":{"f8":"git_panel::FirstEntry","f9":"git_panel::NextEntry","f10":"menu::Confirm",
                         "f11":"git::StageFile"}}
        ]"#.into()),
        ..SourceBundle::default()
    }, ProfileChoice { base: ZedBase::None, ..ProfileChoice::default() });
    let expected_key = visual.update(|window, cx| {
        let panel = git.read(cx);
        assert!(gpui_kit::Focusable::focus_handle(panel, cx).is_focused(window));
        let Status::Ready(rows) = &panel.status else { panic!("missing Git rows") };
        let key = rows.iter().filter_map(|row| match row {
            super::Row::Change(change) => Some(change.key.clone()),
            super::Row::Header(_) => None,
        }).nth(1).unwrap();
        let mut prepared = install::prepare(&profile.candidates(), true, cx).unwrap();
        assert!(matches!(prepared.outcomes()[3].outcome, install::BindingDisposition::Unsupported(_)));
        assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), install::ApplyState::Applied);
        key
    });
    frame(&mut visual);
    visual.simulate_keystrokes("f8 f9");
    assert!(git.read_with(cx, |git, _| git.selected.as_ref() == Some(&expected_key)));
    visual.update(|_, cx| git.update(cx, |git, cx| {
        git.select(staged.clone(), cx);
        git.select(unstaged.clone(), cx);
    }));
    wait(&mut visual, "the selected worktree diff", |visual| visual.update(|_, cx| {
        let Preview::Text { state, .. } = &git.read(cx).preview else { return false };
        state.read(cx).files().iter().flat_map(|file| file.source_lines()).any(|(position, text)| {
            position.side() == DiffSide::Modified && position.line() == 3 && text.as_ref() == "worktree line"
        })
    }));
    command(&mut visual, "show ade");
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, _| workspace.mode == Mode::Ade));
    assert!(visual.update(|window, cx| {
        window.context_stack().iter().any(|context| context.contains("AgentCompose"))
            && window.focused_input(cx).is_some_and(|input| input.as_textarea().is_some())
            && window.active_dialog(cx).is_none()
    }));
    visual.simulate_keystrokes("secondary-shift-p");
    frame(&mut visual);
    visual.update(|window, cx| {
        assert!(window.active_dialog(cx).is_none());
        let focus = workspace.read(cx).focus.clone();
        focus.focus(window, cx);
    });
    frame(&mut visual);
    command(&mut visual, "show binary changes");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.layout().visible("Changes", cx)));
    command(&mut visual, "show git changes");
    assert!(workspace.read_with(cx, |workspace, cx| workspace.git == git && workspace.layout().visible(PANEL, cx)));
    assert!(git.read_with(cx, |git, _| git.selected.as_ref() == Some(&unstaged.key)));
    assert!(visual.update(|window, cx| gpui_kit::Focusable::focus_handle(git.read(cx), cx).is_focused(window)));

    let expected = root.join(partial).canonicalize().unwrap();
    visual.simulate_keystrokes("f10");
    wait(&mut visual, "the selected source from the imported Git shortcut", |visual| {
        visual.update(|_, cx| workspace.read(cx).sources.read(cx).path().as_ref() == Some(&expected))
    });
    command(&mut visual, "show git changes");
    visual.update(|_, cx| git.update(cx, |git, cx| git.open_source(Some((DiffSide::Modified, 3)), cx)));
    wait(&mut visual, "Source at line 3", |visual| visual.update(|_, cx| {
        let sources = workspace.read(cx).sources.read(cx);
        sources.path().as_ref() == Some(&expected) && sources.editor_status(cx).is_some_and(|status| status.line == 3)
    }));
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input("unsaved editor text");
    frame(&mut visual);
    command(&mut visual, "show analysis");
    command(&mut visual, "show git changes");
    visual.update(|_, cx| git.update(cx, |git, cx| git.open_source(Some((DiffSide::Original, 3)), cx)));
    frame(&mut visual);
    assert!(workspace.read_with(cx, |workspace, cx| workspace.layout().visible(PANEL, cx)
        && !workspace.layout().visible("Source", cx)));
    visual.update(|_, cx| git.update(cx, |git, cx| git.open_source(Some((DiffSide::Modified, 3)), cx)));
    wait(&mut visual, "the existing Source tab", |visual| {
        visual.update(|_, cx| workspace.read(cx).layout().visible("Source", cx))
    });
    assert!(workspace.read_with(cx, |workspace, cx| {
        let sources = workspace.sources.read(cx);
        sources.dirty() && sources.text(cx).is_some_and(|text| text == "unsaved editor text")
            && sources.editor_status(cx).is_some_and(|status| status.line == 1)
    }));

    command(&mut visual, "show git changes");
    fs::write(root.join(partial), "first\nsecond\nupdated working line\nlast\n").unwrap();
    click(&mut visual, "refresh-git-changes");
    wait(&mut visual, "refresh with the selection retained", |visual| visual.update(|_, cx| {
        let Preview::Text { state, .. } = &git.read(cx).preview else { return false };
        state.read(cx).files().iter().flat_map(|file| file.source_lines()).any(|(_, text)| {
            text.as_ref() == "updated working line"
        })
    }));
    visual.update(|window, cx| {
        git.update(cx, GitPanel::refresh);
        workspace.update(cx, |workspace, cx| workspace.file(&FileAction::Root(empty_root), window, cx));
    });
    wait(&mut visual, "no repository after changing the root", |visual| {
        visual.update(|_, cx| matches!(git.read(cx).status, Status::NoRepository))
    });
    assert_eq!(fs::read(index_path).unwrap(), index_bytes);
}
