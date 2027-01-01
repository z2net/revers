use std::fs;

use contracts::{Address, Analyzer, Source};
use project::{Note, Project};

fn fixture() -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("пример 1.bin");
    fs::write(&path, [0xb8, 9, 0, 0, 0, 0xc3]).unwrap();
    let raw = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4000 };
    let project = Project::open(&path, Some(raw)).unwrap();
    (dir, project)
}

#[test]
fn restore_names_notes_and_bytes_only_on_the_original_image() {
    let (_dir, mut project) = fixture();
    let note = Note { name: "answer".into(), type_name: "int".into(), comment: "test".into(), bookmark: true };
    project.annotate(0x4000, note.clone()).unwrap();
    assert!(project.annotate(0x4001, note.clone()).is_err());
    project.patch(Address::va(0x4001), &[42]).unwrap();
    project.save().unwrap();
    let loaded = Project::open(project.path(), None).unwrap();
    assert!(!loaded.dirty());
    assert_eq!(loaded.snapshot().value().edits.notes.get(&0x4000), Some(&note));
    assert_eq!(loaded.decoder().unwrap().instruction(0x4000).unwrap().bytes[1], 42);
    assert_eq!(fs::read(project.path()).unwrap()[1], 9);
    fs::write(project.path(), [0xc3]).unwrap();
    assert!(Project::open(project.path(), None).is_err());
    assert!(project.save().is_err());
}

#[test]
fn patch_is_atomic_and_undo_changes_the_decoder_input() {
    let (_dir, mut project) = fixture();
    let original = project.snapshot();
    assert!(project.patch(Address::va(0x4005), &[1, 2]).is_err());
    assert_eq!(project.snapshot().revision(), 0);
    project.patch(Address::file(1), &[42]).unwrap();
    let mut value = [0];
    original.value().memory.read(Address::va(0x4001), &mut value).unwrap();
    assert_eq!(value, [9]);
    assert!(project.decoder().unwrap().decompile(0x4000).unwrap().contains("0x2a"));
    project.undo().unwrap();
    assert!(!project.dirty());
    assert_eq!(project.decoder().unwrap().instruction(0x4000).unwrap().bytes[1], 9);
    project.redo().unwrap();
    assert_eq!(project.decoder().unwrap().instruction(0x4000).unwrap().bytes[1], 42);
    project.patch(Address::va(0x4001), &[9]).unwrap();
    assert!(project.snapshot().value().edits.patches.is_empty());
}

#[test]
fn second_editor_cannot_silently_replace_a_newer_save() {
    let (_dir, mut first) = fixture();
    first.save().unwrap();
    let mut second = Project::open(first.path(), None).unwrap();
    first.patch(Address::file(1), &[8]).unwrap();
    first.save().unwrap();
    second.patch(Address::file(1), &[7]).unwrap();
    assert!(second.save().is_err());
    assert!(second.dirty());
    assert_eq!(Project::open(second.path(), None).unwrap().record().edits.patches[&1], 8);
}
