use std::fs;

use revers_api::{Address, Change, Document, Query, Registry, Source};
use uuid::Uuid;

fn query(document: &Document, kind: &str) -> anyhow::Result<revers_api::Report> {
    let query = Query { kind: kind.into(), at: document.entry(), filter: String::new(), count: 8, skip: 0 };
    Ok(document.read(&Registry::standard(), document.version(), query)?.report)
}

#[test]
fn raw_projects_reopen_with_the_saved_pair_and_preserve_legacy_ids() {
    let folder = tempfile::tempdir().unwrap();
    for (name, language) in [("gcc", "x86:LE:64:default:gcc"), ("legacy", "x86:LE:64:default")] {
        let path = folder.path().join(format!("{name}.bin"));
        let sidecar = folder.path().join(format!("{name}.bin.revers.json"));
        fs::write(&path, [0x90, 0xc3]).unwrap();
        let source = Source::Raw { language: language.into(), base: 0x4010 };
        let mut document = Document::open(&path, Some(source)).unwrap();
        document.apply(Uuid::new_v4(), document.version(), Change::Save).unwrap();
        let saved = fs::read(&sidecar).unwrap();
        let saved_json: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(saved_json["source"]["Raw"]["language"], language);
        assert_eq!(saved_json["source"]["Raw"]["base"], 0x4010);
        let reopened = Document::open(&path, None).unwrap();
        assert_eq!(reopened.entry(), Address::va(0x4010));
        let overview = query(&reopened, "overview").unwrap();
        assert!(overview.rows.iter().any(|row| row.label == "Architecture" && row.detail == language));
        assert_eq!(query(&reopened, "listing").unwrap().rows.len(), 2);
        let changed = Source::Raw { language: "x86:LE:64:default:windows".into(), base: 0x4010 };
        assert!(Document::open(&path, Some(changed)).err().unwrap().to_string().contains("different input mode"));
        assert_eq!(fs::read(&sidecar).unwrap(), saved);
    }
}

#[test]
fn unavailable_raw_analysis_leaves_regions_and_bytes_readable() {
    let folder = tempfile::tempdir().unwrap();
    let files = [
        ("bad-abi", "x86:LE:64:default:missing", "Unknown compiler"),
        ("bad-language", "invalid:LE:64:default:gcc", "Unknown SLEIGH language"),
        ("mixed", "ARM:LEBE:32:v8LEInstruction:default", "Mixed-endian"),
    ];
    for (name, language, reason) in files {
        let path = folder.path().join(name);
        fs::write(&path, [0x90, 0xc3]).unwrap();
        let document = Document::open(&path, Some(Source::Raw { language: language.into(), base: 0x2000 })).unwrap();
        for kind in ["overview", "regions", "hex"] {
            assert!(!query(&document, kind).unwrap().rows.is_empty(), "{name}: {kind}");
        }
        assert!(format!("{:#}", query(&document, "listing").unwrap_err()).contains(reason), "{name}");
    }
}
