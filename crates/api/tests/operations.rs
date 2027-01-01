use revers_api::{Address, Change, Document, Job, Query, Registry, Report, Source};
use uuid::Uuid;

fn fixture(bytes: &[u8]) -> (tempfile::TempDir, Document) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("code.bin");
    std::fs::write(&path, bytes).unwrap();
    let raw = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x1000 };
    (dir, Document::open(&path, Some(raw)).unwrap())
}

fn query(kind: &str) -> Query {
    Query { kind: kind.into(), at: Address::va(0x1000), filter: String::new(), count: 16, skip: 0 }
}

#[test]
fn opening_twice_and_replaying_an_edit() {
    let (_dir, mut first) = fixture(&[0xc3]);
    let v0 = first.version();
    first.apply(Uuid::new_v4(), v0, Change::Save).unwrap();
    let second = Document::open(first.path(), None).unwrap();
    assert_ne!(second.version(), v0);
    assert!(first.apply(Uuid::new_v4(), second.version(), Change::Undo).is_err());
    let v1 = first.apply(Uuid::new_v4(), v0, Change::Patch(Address::file(0), vec![0x90])).unwrap();
    let id = Uuid::new_v4();
    let v2 = first.apply(id, v1, Change::Undo).unwrap();
    assert_eq!(first.apply(id, v1, Change::Undo).unwrap(), v2);
    assert!(first.apply(id, v2, Change::Redo).is_err());
    assert!(first.apply(Uuid::new_v4(), v0, Change::Save).is_err());
}

#[test]
fn extension_and_address_spaces_are_independent() {
    let (_dir, doc) = fixture(&[0x90, 0xc3]);
    let mut registry = Registry::standard();
    registry.register("brief", &["hex"], |_, _| Ok(Report::default())).unwrap();
    assert!(registry.register("brief", &[], |_, _| Ok(Report::default())).is_err());
    assert!(registry.register("unavailable", &["missing"], |_, _| Ok(Report::default())).is_err());
    let read = |q| doc.read(&registry, doc.version(), q);
    assert!(read(query("brief")).is_ok());
    let mut input = query("hex");
    let virtual_page = read(input.clone()).unwrap();
    assert_eq!(virtual_page.report.rows[0].target, Some(Address::file(0)));
    input.at = Address::file(0);
    assert_eq!(read(input.clone()).unwrap().report.rows[0].target, Some(Address::va(0x1000)));
    input.kind = "listing".into();
    assert!(read(input).is_err());
}

#[test]
fn conditional_loop_ends_and_keeps_both_edges() {
    let (_dir, doc) = fixture(&[0x75, 0xfe, 0xc3]);
    let registry = Registry::standard();
    let read = |kind| doc.read(&registry, doc.version(), query(kind)).unwrap().report;
    assert_eq!(read("listing").rows[0].target, Some(Address::va(0x1000)));
    assert!(read("effects").text.contains("CBRANCH"));
    let blocks = read("blocks");
    assert_eq!(blocks.rows.len(), 3);
    assert_eq!(blocks.rows[0].target, Some(Address::va(0x1000)));
    assert_eq!(blocks.rows[1].target, Some(Address::va(0x1002)));
    assert_eq!(blocks.rows[2].label, "Return");
}

#[test]
fn old_job_cannot_be_mistaken_for_current_output() {
    let (_dir, mut doc) = fixture(&[0xb8, 9, 0, 0, 0, 0xc3]);
    let registry = Registry::standard();
    let bytes = serde_json::to_vec(&doc.job(query("decompile"))).unwrap();
    let v1 = doc.apply(Uuid::new_v4(), doc.version(), Change::Patch(Address::file(1), vec![42])).unwrap();
    let old = serde_json::from_slice::<Job>(&bytes).unwrap().run(&registry).unwrap();
    let now = doc.job(query("decompile")).run(&registry).unwrap();
    assert_ne!(old.report.text, now.report.text);
    assert_ne!(old.version, now.version);
    assert_ne!(old.version, doc.apply(Uuid::new_v4(), v1, Change::Undo).unwrap());
}
