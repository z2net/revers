use std::fs;

use contracts::{Address, Analyzer};
use project::{Note, Project};

const CODE: u64 = 0x400100;
const DATA: u64 = 0x400120;
const CODE_OFFSET: usize = 0x100;
const DATA_OFFSET: usize = 0x120;
const STRINGS_OFFSET: usize = 0x1c0;
const SECTION_HEADERS: usize = 0x200;

fn put(dst: &mut [u8], offset: usize, bytes: &[u8]) {
    dst[offset..offset + bytes.len()].copy_from_slice(bytes);
}

fn segment(dst: &mut [u8], offset: usize, flags: u32, file: u64, addr: u64, filesz: u64, memsz: u64) {
    put(dst, offset, &1_u32.to_le_bytes());
    put(dst, offset + 4, &flags.to_le_bytes());
    put(dst, offset + 8, &file.to_le_bytes());
    put(dst, offset + 16, &addr.to_le_bytes());
    put(dst, offset + 24, &addr.to_le_bytes());
    put(dst, offset + 32, &filesz.to_le_bytes());
    put(dst, offset + 40, &memsz.to_le_bytes());
    put(dst, offset + 48, &1_u64.to_le_bytes());
}

fn section(dst: &mut [u8], index: usize, name: u32, kind: u32, flags: u64, addr: u64, file: u64, size: u64) {
    let offset = SECTION_HEADERS + index * 64;
    put(dst, offset, &name.to_le_bytes());
    put(dst, offset + 4, &kind.to_le_bytes());
    put(dst, offset + 8, &flags.to_le_bytes());
    put(dst, offset + 16, &addr.to_le_bytes());
    put(dst, offset + 24, &file.to_le_bytes());
    put(dst, offset + 32, &size.to_le_bytes());
    put(dst, offset + 48, &1_u64.to_le_bytes());
}

fn symbol(dst: &mut [u8], index: usize, name: u32, kind: u8, section: u16, address: u64, size: u64) {
    let offset = 0x170 + index * 24;
    put(dst, offset, &name.to_le_bytes());
    dst[offset + 4] = 0x10 | kind;
    put(dst, offset + 6, &section.to_le_bytes());
    put(dst, offset + 8, &address.to_le_bytes());
    put(dst, offset + 16, &size.to_le_bytes());
}

fn elf(aliases: bool) -> (tempfile::TempDir, Project) {
    let mut image = vec![0; SECTION_HEADERS + 6 * 64];
    put(&mut image, 0, b"\x7fELF\x02\x01\x01");
    put(&mut image, 16, &2_u16.to_le_bytes());
    put(&mut image, 18, &62_u16.to_le_bytes());
    put(&mut image, 20, &1_u32.to_le_bytes());
    put(&mut image, 24, &CODE.to_le_bytes());
    put(&mut image, 32, &64_u64.to_le_bytes());
    put(&mut image, 40, &(SECTION_HEADERS as u64).to_le_bytes());
    put(&mut image, 52, &64_u16.to_le_bytes());
    put(&mut image, 54, &56_u16.to_le_bytes());
    put(&mut image, 56, &2_u16.to_le_bytes());
    put(&mut image, 58, &64_u16.to_le_bytes());
    put(&mut image, 60, &6_u16.to_le_bytes());
    put(&mut image, 62, &3_u16.to_le_bytes());
    segment(&mut image, 64, 5, CODE_OFFSET as u64, CODE, 6, if aliases { 6 } else { 8 });
    if aliases {
        segment(&mut image, 120, 4, CODE_OFFSET as u64, CODE + 6, 6, 6);
    } else {
        segment(&mut image, 120, 6, DATA_OFFSET as u64, DATA, 5, 7);
    }
    put(&mut image, CODE_OFFSET, &[0xb8, 9, 0, 0, 0, 0xc3]);
    put(&mut image, DATA_OFFSET, b"test\0");
    let section_names = b"\0.text\0.data\0.shstrtab\0.symtab\0.strtab\0";
    let symbol_names = b"\0answer\0payload\0";
    put(&mut image, 0x140, section_names);
    put(&mut image, STRINGS_OFFSET, symbol_names);
    section(&mut image, 1, 1, 1, 6, CODE, CODE_OFFSET as u64, 6);
    section(&mut image, 2, 7, 1, 3, DATA, DATA_OFFSET as u64, 5);
    section(&mut image, 3, 13, 3, 0, 0, 0x140, section_names.len() as u64);
    section(&mut image, 4, 23, 2, 0, 0, 0x170, 72);
    section(&mut image, 5, 31, 3, 0, 0, STRINGS_OFFSET as u64, symbol_names.len() as u64);
    let table = SECTION_HEADERS + 4 * 64;
    put(&mut image, table + 40, &5_u32.to_le_bytes());
    put(&mut image, table + 44, &1_u32.to_le_bytes());
    put(&mut image, table + 48, &8_u64.to_le_bytes());
    put(&mut image, table + 56, &24_u64.to_le_bytes());
    symbol(&mut image, 1, 1, 2, 1, CODE, 6);
    symbol(&mut image, 2, 8, 1, 2, DATA, 4);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("working.elf");
    fs::write(&path, image).unwrap();
    let project = Project::open(&path, None).unwrap();
    (dir, project)
}

#[test]
fn container_metadata_symbols_and_code_follow_the_same_revision() {
    let (_dir, mut project) = elf(false);
    let original = project.snapshot();
    assert_eq!(original.value().info.entry, Some(CODE));
    let decoder = project.decoder().unwrap();
    let symbols = decoder.symbols().unwrap();
    assert!(symbols.iter().any(|symbol| symbol.name == "answer" && symbol.is_function && symbol.address == CODE));
    assert!(symbols.iter().any(|symbol| symbol.name == "payload" && !symbol.is_function && symbol.address == DATA));
    assert!(decoder.instruction(CODE + 5).is_ok());
    assert!(decoder.instruction(CODE + 6).is_err());
    assert!(decoder.instruction(DATA).is_err());

    project.patch(Address::va(CODE + 1), &[42]).unwrap();
    project.patch(Address::file((STRINGS_OFFSET + 1) as u64), b"A").unwrap();
    project.patch(Address::file((STRINGS_OFFSET + 8) as u64), b"P").unwrap();
    project.patch(Address::file(24), &[(CODE + 5) as u8]).unwrap();
    let decoder = project.decoder().unwrap();
    assert_eq!(project.snapshot().value().info.entry, Some(CODE + 5));
    assert_eq!(decoder.instruction(CODE).unwrap().bytes, [0xb8, 42, 0, 0, 0]);
    let symbols = decoder.symbols().unwrap();
    assert!(symbols.iter().any(|symbol| symbol.name == "Answer" && symbol.is_function && symbol.address == CODE));
    assert!(symbols.iter().any(|symbol| symbol.name == "Payload" && !symbol.is_function && symbol.address == DATA));
    let mut bss = [0xff; 2];
    project.snapshot().value().memory.read(Address::va(CODE + 6), &mut bss).unwrap();
    assert_eq!(bss, [0, 0]);
    assert_eq!(original.value().info.entry, Some(CODE));
    assert_eq!(original.value().file().slice(CODE_OFFSET + 1..CODE_OFFSET + 2).unwrap().as_ref(), [9]);
    project.undo().unwrap();
    assert_eq!(project.snapshot().value().info.entry, Some(CODE));
    project.redo().unwrap();
    assert_eq!(project.snapshot().value().info.entry, Some(CODE + 5));
    assert_eq!(project.decoder().unwrap().instruction(CODE).unwrap().bytes[1], 42);
    project.patch(Address::file(64 + 4), &[4]).unwrap();
    assert!(project.decoder().unwrap().instruction(CODE).is_err());
    project.undo().unwrap();
    assert_eq!(project.decoder().unwrap().instruction(CODE).unwrap().bytes[1], 42);
}

#[test]
fn invalid_headers_and_lost_notes_leave_the_before_snapshot_unchanged() {
    let (_dir, mut project) = elf(false);
    project.annotate(CODE, Note { comment: "Entry".into(), ..Note::default() }).unwrap();
    let before = project.snapshot();
    assert!(project.patch(Address::file(0), b"M").is_err());
    assert!(project.patch(Address::file(64 + 16), &(CODE + 1).to_le_bytes()).is_err());
    assert_eq!(project.snapshot().revision(), before.revision());
    assert_eq!(project.snapshot().value().info.entry, before.value().info.entry);
    assert_eq!(project.snapshot().value().edits, before.value().edits);
}

#[test]
fn adjacent_virtual_aliases_must_agree_even_when_one_value_is_original() {
    let (_dir, mut project) = elf(true);
    let mut loaded = [0; 8];
    project.snapshot().value().memory.read(Address::va(CODE), &mut loaded).unwrap();
    assert_eq!(loaded, [0xb8, 9, 0, 0, 0, 0xc3, 0xb8, 9]);
    let conflicting = [0xb8, 42, 0, 0, 0, 0xc3, 0xb8, 9];
    let error = project.patch(Address::va(CODE), &conflicting).unwrap_err();
    assert!(error.to_string().contains("Conflicting replacements"));
    assert_eq!(project.snapshot().revision(), 0);
    let agreed = [0xb8, 42, 0, 0, 0, 0xc3, 0xb8, 42];
    let revision = project.patch(Address::va(CODE), &agreed).unwrap();
    assert_eq!(project.snapshot().value().edits.patches.len(), 1);
    assert_eq!(project.patch(Address::va(CODE), &agreed).unwrap(), revision);
    project.snapshot().value().memory.read(Address::va(CODE), &mut loaded).unwrap();
    assert_eq!(loaded, agreed);
}
