use revers_api::{Address, Change, Document, Note, Query, Registry, Report, Source};
use uuid::Uuid;

#[test]
fn text_origins_round_trip_with_text_and_only_apply_to_the_returned_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pseudocode.bin");
    std::fs::write(&path, [0x85, 0xff, 0x74, 7, 0xb8, 9, 0, 0, 0, 0xeb, 5, 0xb8, 42, 0, 0, 0, 0xc3]).unwrap();
    let base = 0x1000;
    let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base };
    let mut document = Document::open(&path, Some(source)).unwrap();
    let query = Query { kind: "decompile".into(), at: Address::va(base), filter: String::new(), count: 16, skip: 0 };
    let registry = Registry::standard();
    let original = document.job(query.clone());
    let version = document.version();
    let note = Note { name: "ответ_Ω".into(), ..Note::default() };
    let renamed_version = document.apply(Uuid::new_v4(), version, Change::Annotate(base, note)).unwrap();
    let renamed = document.read(&registry, renamed_version, query.clone()).unwrap();
    assert!(renamed.report.text.contains("ответ_Ω"));
    let report: Report = serde_json::from_slice(&serde_json::to_vec(&renamed.report).unwrap()).unwrap();
    assert_eq!(report.text, renamed.report.text);
    assert_eq!(report.text_origins, renamed.report.text_origins);
    let joined = report.text_origins.iter().find(|origin| origin.addresses.contains(&Address::va(base + 4))
        && origin.addresses.contains(&Address::va(base + 11))).unwrap();
    let picked = report.source_addresses(joined.start..joined.end);
    assert!(picked.contains(&Address::va(base + 4)) && picked.contains(&Address::va(base + 11)));
    let whitespace = report.text.char_indices().find(|(_, ch)| ch.is_whitespace()).unwrap().0;
    assert!(report.source_addresses(whitespace..whitespace).is_empty());
    let unicode = report.text.find('о').unwrap();
    assert!(report.source_addresses(unicode..unicode + 'о'.len_utf8()).is_empty());
    assert!(report.source_addresses(unicode + 1..unicode + 1).is_empty());
    assert!(report.source_addresses(report.text.len()..report.text.len()).is_empty());
    let original = original.run(&registry).unwrap();
    assert_eq!(original.version, version);
    assert_ne!(original.report.text, renamed.report.text);
    let undo_version = document.apply(Uuid::new_v4(), renamed_version, Change::Undo).unwrap();
    let undo = document.read(&registry, undo_version, query.clone()).unwrap();
    assert_eq!(undo.report.text, original.report.text);
    assert_eq!(undo.report.text_origins, original.report.text_origins);
    assert_ne!(undo.version, original.version);
    let patch_version = document.apply(Uuid::new_v4(), undo_version, Change::Patch(Address::file(5), vec![43])).unwrap();
    let patched = document.read(&registry, patch_version, query.clone()).unwrap();
    assert_ne!(patched.report.text, original.report.text);
    assert!(patched.report.text_origins.iter().any(|origin| origin.addresses.contains(&Address::va(base + 4))));
    let undo_patch = document.apply(Uuid::new_v4(), patch_version, Change::Undo).unwrap();
    let restored = document.read(&registry, undo_patch, query).unwrap();
    assert_eq!(restored.report.text, original.report.text);
    assert_eq!(restored.report.text_origins, original.report.text_origins);

    let old_text: Report = serde_json::from_str(r#"{"rows":[],"text":"plain text","next":null,"diagnostic":null}"#).unwrap();
    assert!(old_text.text_origins.is_empty());
    assert!(!serde_json::to_value(old_text).unwrap().as_object().unwrap().contains_key("text_origins"));
}
