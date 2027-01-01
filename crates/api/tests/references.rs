use revers_api::{Address, Change, Document, Query, Registry, Report, Source};
use uuid::Uuid;

const BASE: u64 = 0x1000;

fn document(bytes: &[u8]) -> (tempfile::TempDir, Document) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("references.bin");
    std::fs::write(&path, bytes).unwrap();
    let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: BASE };
    (dir, Document::open(&path, Some(source)).unwrap())
}

fn query(kind: &str, at: u64) -> Query {
    Query { kind: kind.into(), at: Address::va(at), filter: String::new(), count: 16, skip: 0 }
}

fn sites(report: &Report) -> Vec<u64> {
    report.rows.iter().map(|row| row.at.unwrap().offset).collect()
}

#[test]
fn calls_and_xrefs_keep_both_sites_and_follow_the_snapshot_revision() {
    // Both calls target 0x1010. The return at 0x1011 is the replacement target.
    let mut code = vec![0xe8, 11, 0, 0, 0, 0xe8, 6, 0, 0, 0, 0xc3];
    code.resize(16, 0x90);
    code.extend([0xc3, 0xc3]);
    let (_dir, mut doc) = document(&code);
    let registry = Registry::standard();
    let target_query = query("xrefs", 0x1010);
    let original_version = doc.version();
    let original = doc.job(target_query.clone());
    let calls = doc.read(&registry, original_version, query("calls", BASE)).unwrap().report;
    assert_eq!(sites(&calls), [0x1000, 0x1005]);
    assert!(calls.rows.iter().all(|row| row.target == Some(Address::va(0x1010)) && row.detail.contains("Function flow")));
    assert_eq!(sites(&doc.read(&registry, original_version, query("xrefs", BASE)).unwrap().report), [0x1000, 0x1005]);
    let mut page = query("calls", BASE);
    page.count = 1;
    let first = doc.read(&registry, original_version, page.clone()).unwrap().report;
    assert_eq!(sites(&first), [0x1000]);
    page.skip = first.next.unwrap();
    assert_eq!(sites(&doc.read(&registry, original_version, page.clone()).unwrap().report), [0x1005]);
    page.skip = 0;
    page.filter = "0x1005".into();
    assert_eq!(sites(&doc.read(&registry, original_version, page).unwrap().report), [0x1005]);
    let patched_version = doc.apply(Uuid::new_v4(), original_version, Change::Patch(Address::file(6), vec![7])).unwrap();
    let old = original.run(&registry).unwrap();
    let patched = doc.read(&registry, patched_version, target_query.clone()).unwrap();
    assert_eq!(old.version, original_version);
    assert_eq!(old.query, target_query);
    assert_eq!(sites(&old.report), [0x1000, 0x1005]);
    assert_eq!(patched.version, patched_version);
    assert_eq!(sites(&patched.report), [0x1000]);
    assert_eq!(sites(&doc.read(&registry, patched_version, query("xrefs", 0x1011)).unwrap().report), [0x1005]);
    let restored_version = doc.apply(Uuid::new_v4(), patched_version, Change::Undo).unwrap();
    assert_eq!(sites(&doc.read(&registry, restored_version, target_query).unwrap().report), [0x1000, 0x1005]);
}

#[test]
fn memory_access_is_distinct_from_an_equal_immediate_value() {
    // mov eax, 0x1020; mov ecx, [rip + 0x15]; mov [rip + 0xf], ecx; ret.
    let mut code = vec![0xb8, 0x20, 0x10, 0, 0, 0x8b, 0x0d, 0x15, 0, 0, 0, 0x89, 0x0d, 0x0f, 0, 0, 0, 0xc3];
    code.resize(36, 0);
    let (_dir, doc) = document(&code);
    let registry = Registry::standard();
    let report = doc.read(&registry, doc.version(), query("xrefs", 0x1020)).unwrap().report;
    assert_eq!(sites(&report), [0x1005, 0x100b]);
    assert!(report.rows[0].label.starts_with("Read"));
    assert!(report.rows[1].label.starts_with("Write"));
    assert!(report.rows.iter().all(|row| row.target == Some(Address::va(0x1020))));
}

#[test]
fn incomplete_function_keeps_confirmed_calls_and_reports_its_address() {
    let mut code = vec![0xe8, 11, 0, 0, 0, 0xe8, 18, 0, 0, 0, 0xc3];
    code.resize(29, 0x90);
    code[16] = 0xc3;
    code[28] = 0xb8;
    let (_dir, doc) = document(&code);
    let report = doc.read(&Registry::standard(), doc.version(), query("calls", BASE)).unwrap().report;
    assert_eq!(sites(&report), [0x1000, 0x1005]);
    assert!(report.diagnostic.unwrap().contains("0x101c"));
}

#[test]
fn indirect_control_stays_unknown_and_block_conflicts_are_visible() {
    let (_dir, indirect) = document(&[0xff, 0xd0, 0xc3]);
    let registry = Registry::standard();
    let calls = indirect.read(&registry, indirect.version(), query("calls", BASE)).unwrap().report;
    assert_eq!(sites(&calls), [BASE]);
    assert_eq!(calls.rows[0].target, None);
    let blocks = indirect.read(&registry, indirect.version(), query("blocks", BASE)).unwrap().report;
    assert!(blocks.rows.iter().any(|row| row.label == "Indirect call" && row.target.is_none()));
    let (_dir, overlapping) = document(&[0x75, 1, 0xb8, 0, 0, 0, 0, 0xc3]);
    let blocks = overlapping.read(&registry, overlapping.version(), query("blocks", BASE)).unwrap().report;
    let diagnostic = blocks.diagnostic.unwrap();
    assert!(diagnostic.contains("Overlapping instruction") || diagnostic.contains("Target inside an instruction"));

    let (_dir, unreachable) = document(&[0xc3, 0xe8, 0, 0, 0, 0, 0xc3]);
    let xrefs = unreachable.read(&registry, unreachable.version(), query("xrefs", BASE + 1)).unwrap().report;
    assert!(xrefs.rows.is_empty(), "A search address is not a function entry");
}
