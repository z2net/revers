#[path = "fixtures/universal.rs"]
mod universal;

use std::fs;
use std::path::Path;

use anyhow::Result;
use revers_api::export::{ExportContent, SARIF_SCHEMA};
use revers_api::{
    Address, Answer, Change, Document, Mapping, Note, OpenSelection, ProjectionRegion, ProjectionRequest, Query,
    Registry, Report, Row, RowFact, SelectionRequired, Source, Space, TextOrigin, ViewContents, ViewSource,
};
use serde_json::Value;
use uuid::Uuid;

fn raw(path: &Path) -> Result<Document> {
    fs::write(path, [0x75, 0xfe, 0xc3])?;
    Document::open(path, Some(Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0 }))
}

fn load_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

#[test]
fn exports_complete_universal_container_and_preserves_every_other_byte() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("universal");
    let original = universal::fat(true);
    fs::write(&path, &original)?;
    let offer = Document::open(&path, None).err().unwrap().downcast::<SelectionRequired>()?;
    let registry = Registry::standard();
    let mut document = Document::open_with(&path, None, Some(OpenSelection {
        digest: offer.digest, choice: offer.choices[1].clone(),
    }), &registry)?;
    let position = universal::SECOND + universal::CODE;
    document.apply(Uuid::new_v4(), document.version(), Change::Patch(Address::file(position as u64), vec![0x90]))?;
    let version = document.version();
    let mut expected = original.clone();
    expected[position] = 0x90;
    for (source, bytes) in [(ViewSource::Original, &original), (ViewSource::Working, &expected)] {
        let destination = dir.path().join(format!("{source:?}.bin"));
        document.export_snapshot().prepare(&destination, ExportContent::Binary(source))?.publish(&document)?;
        assert_eq!(&fs::read(destination)?, bytes);
    }
    let protected = dir.path().join("universal.revers.json");
    assert!(document.export_snapshot().prepare(&protected, ExportContent::Observations).is_err());
    assert!(!protected.exists());
    assert_eq!(fs::read(&path)?, original);
    assert!(document.dirty());
    assert_eq!(document.version(), version);

    let bss = universal::VA + (universal::IMAGE_SIZE - universal::CODE) as u64;
    document.apply(Uuid::new_v4(), document.version(), Change::Annotate(bss,
        Note { comment: "Unbacked observation".into(), ..Note::default() }))?;
    let observations = dir.path().join("unbacked.sarif");
    document.export_snapshot().prepare(&observations, ExportContent::Observations)?.publish(&document)?;
    let result = &load_json(&observations)?["runs"][0]["results"][0];
    assert!(result.get("locations").is_none());
    assert_eq!(result["properties"]["address"]["offset"], format!("{bss:#x}"));
    Ok(())
}

#[test]
fn page_preserves_graph_facts_text_and_projection_precision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let document = raw(&dir.path().join("program.bin"))?;
    let registry = Registry::standard();
    let query = Query { kind: "blocks".into(), at: Address::va(0), filter: String::new(), count: 2, skip: 0 };
    let answer = document.read(&registry, document.version(), query.clone())?;
    let graph = dir.path().join("graph.json");
    document.export_snapshot().prepare(&graph, ExportContent::Page(answer))?.publish(&document)?;
    let graph = load_json(&graph)?;
    assert_eq!(graph["rows"][0]["target"]["offset"], "0x0");
    assert_eq!(graph["rows"][0]["fact"]["type"], "edge");
    assert_eq!(graph["rows"][1]["fact"]["kind"], "Fall through");
    assert_eq!(graph["scope"]["next_skip"], "2");

    let maximum = Address { space: Space::Other(u32::MAX), offset: u64::MAX };
    let request = ProjectionRequest { source: ViewSource::Original, regions: vec![ProjectionRegion {
        name: "max".into(), start: maximum, size: 1,
        contents: ViewContents::Mapped { source: Address::file(u64::MAX), mapping: Mapping::Overlay },
    }] };
    let query = Query { skip: 8, ..request.query(maximum, 1)? };
    let report = Report {
        rows: vec![Row::new(Some(maximum), "Unavailable", "Unresolved target")
            .fact(RowFact::Projection { value: 0, file_offset: Some(u64::MAX), bit: Some(0), zero_from_projection: false })],
        text: "é".into(), text_origins: vec![TextOrigin { start: 0, end: 2, addresses: vec![maximum] }],
        diagnostic: Some("partial".into()), ..Report::default()
    };
    let page = dir.path().join("page.json");
    let answer = Answer { version: document.version(), debug_generation: document.debug_generation(), query, report };
    document.export_snapshot().prepare(&page, ExportContent::Page(answer))?.publish(&document)?;
    let page = load_json(&page)?;
    assert!(page["rows"][0]["target"].is_null());
    assert_eq!(page["text"], "é");
    assert_eq!(page["text_origins"][0]["end"], 2);
    assert_eq!(page["scope"]["first_row"], "9");
    assert_eq!(page["scope"]["incomplete"], true);
    assert_eq!(page["query"]["at"]["offset"], "0xffffffffffffffff");
    assert_eq!(page["query"]["projection"]["regions"][0]["start"]["offset"], u64::MAX.to_string());
    assert_eq!(page["rows"][0]["fact"]["file_offset"], u64::MAX.to_string());
    Ok(())
}

#[test]
fn observations_are_sarif_and_validate_against_the_oasis_schema_when_supplied() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut document = raw(&dir.path().join("observed image.bin"))?;
    let schema = std::env::var_os("REVERS_SARIF_SCHEMA").map(|path| load_json(Path::new(&path))).transpose()?;
    let validator = schema.as_ref().map(jsonschema::draft4::new).transpose()
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    for populated in [false, true] {
        if populated {
            document.apply(Uuid::new_v4(), document.version(), Change::Annotate(0, Note {
                comment: "Наблюдение «ноль» \"цитата\"".into(), bookmark: true, ..Note::default()
            }))?;
        }
        let path = dir.path().join(format!("{populated}.sarif"));
        document.export_snapshot().prepare(&path, ExportContent::Observations)?.publish(&document)?;
        let sarif = load_json(&path)?;
        assert_eq!(sarif["$schema"], SARIF_SCHEMA);
        assert_eq!(sarif["runs"][0]["results"].as_array().unwrap().len(), usize::from(populated));
        if let Some(validator) = &validator {
            assert!(validator.is_valid(&sarif), "{:?}", validator.iter_errors(&sarif).collect::<Vec<_>>());
        }
        if populated {
            let result = &sarif["runs"][0]["results"][0];
            assert_eq!(result["kind"], "informational");
            assert_eq!(result["message"]["text"], "Наблюдение «ноль» \"цитата\"");
            assert_eq!(result["locations"][0]["physicalLocation"]["region"]["byteOffset"], 0);
        }
    }
    Ok(())
}

#[test]
fn stale_writes_are_cleaned_and_concurrent_destinations_never_replaced() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("program.bin");
    let mut document = raw(&binary)?;
    let destination = dir.path().join("copy.bin");
    let prepared = document.export_snapshot().prepare(&destination, ExportContent::Binary(ViewSource::Working))?;
    let query = Query { kind: "overview".into(), at: Address::va(0), filter: String::new(), count: 16, skip: 0 };
    let old_page = document.read(&Registry::standard(), document.version(), query)?;
    document.apply(Uuid::new_v4(), document.version(), Change::Patch(Address::file(0), vec![0x90]))?;
    assert!(prepared.publish(&document).is_err());
    assert!(document.export_snapshot().prepare(&destination, ExportContent::Page(old_page)).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    let prepared = document.export_snapshot().prepare(&destination, ExportContent::Observations)?;
    fs::write(&destination, b"preserve")?;
    assert!(prepared.publish(&document).is_err());
    assert_eq!(fs::read(&destination)?, b"preserve");
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    let changed = dir.path().join("changed.bin");
    let prepared = document.export_snapshot().prepare(&changed, ExportContent::Observations)?;
    fs::write(&binary, b"changed length")?;
    assert!(prepared.publish(&document).is_err());
    assert!(!changed.exists());
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    assert!(document.export_snapshot().prepare(&binary, ExportContent::Observations).is_err());
    #[cfg(windows)]
    assert!(document.export_snapshot().prepare(&dir.path().join("PROGRAM.BIN.REVERS.JSON"),
        ExportContent::Observations).is_err());
    Ok(())
}

#[test]
#[ignore = "requires locally compiled LLVM symbol fixtures"]
fn pdb_export_preserves_accepted_identity_without_reading_the_replaced_database() -> Result<()> {
    let fixtures = std::path::PathBuf::from(std::env::var_os("REVERS_SYMBOL_FIXTURES").unwrap());
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("debug.exe");
    let selected = dir.path().join("private-selected-db.pdb");
    fs::copy(fixtures.join("revers-debug-fixture.exe"), &binary)?;
    fs::copy(fixtures.join("revers-debug-fixture.pdb"), &selected)?;
    let mut document = Document::open(&binary, None)?;
    document.attach_pdb(document.pdb_request(selected.clone())?.run()?)?;
    let saved_fingerprint = document.snapshot_fingerprint()?;
    let query = Query { kind: "source_lines".into(), at: Address::va(0x140001021),
        filter: String::new(), count: 16, skip: 0 };
    let accepted = document.read(&Registry::standard(), document.version(), query.clone())?;
    assert!(accepted.report.rows.iter().any(|row| row.source.is_some()));
    let stale = Answer { version: accepted.version, debug_generation: accepted.debug_generation, query,
        report: accepted.report.clone() };
    fs::write(&selected, b"external replacement")?;
    let path = dir.path().join("accepted.json");
    document.export_snapshot().prepare(&path, ExportContent::Page(accepted))?.publish(&document)?;
    let result = load_json(&path)?;
    assert_eq!(result["snapshot"]["snapshot_fingerprint"], saved_fingerprint);
    assert!(!result.to_string().contains("private-selected-db.pdb"));
    let other = fixtures.join("revers-debug-fixture.pdb");
    document.attach_pdb(document.pdb_request(other)?.run()?)?;
    let path = dir.path().join("stale.json");
    assert!(document.export_snapshot().prepare(&path, ExportContent::Page(stale)).is_err());
    assert!(!path.exists());
    Ok(())
}
