use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use revers_api::{Address, Change, Document, Job, Note, Query, Registry, Report};
use uuid::Uuid;

fn fixtures() -> PathBuf {
    std::env::var_os("REVERS_SYMBOL_FIXTURES").map(PathBuf::from)
        .expect("Set REVERS_SYMBOL_FIXTURES to the directory of the locally compiled test fixtures")
}

fn query(kind: &str, at: Address, filter: &str) -> Query {
    Query { kind: kind.into(), at, filter: filter.into(), count: 512, skip: 0 }
}

fn read(document: &Document, registry: &Registry, kind: &str, at: Address, filter: &str) -> Result<Report> {
    Ok(document.read(registry, document.version(), query(kind, at, filter))?.report)
}

#[test]
#[ignore = "requires locally compiled LLVM symbol fixtures"]
fn object_symbols_dwarf_intervals_types_and_relocations_agree_with_the_elf_image() -> Result<()> {
    let registry = Registry::standard();
    let mut document = Document::open(&fixtures().join("symbols-elf"), None)?;
    let start = document.entry();
    let object = read(&document, &registry, "file_symbols", start, "measure")?;
    let code = object.rows.iter().find(|row| row.label == "measure(Node*)").unwrap();
    assert!(code.detail.contains("_Z7measureP4Node"));
    let function = code.at.unwrap();
    assert!(object.rows.iter().any(|row| row.detail.contains("Data") && row.label.contains("shared")));
    let symbol = read(&document, &registry, "file_symbols", start, "optional_hook")?;
    assert!(symbol.rows.iter().any(|row| row.at.is_none() && row.detail.contains("Undefined")));
    let symbols = read(&document, &registry, "debug_symbols", start, "shared")?;
    assert!(symbols.rows.iter().any(|row| row.detail.contains("::measure · Data")));
    assert!(symbols.rows.iter().any(|row| row.detail.contains("::measure_counter · Data")));
    let at = document.version();
    document.apply(Uuid::new_v4(), at, Change::Annotate(function.offset, Note {
        name: "local_measure".into(), ..Note::default()
    }))?;
    let renamed = read(&document, &registry, "file_symbols", start, "local_measure")?;
    assert!(renamed.rows.iter().any(|row| row.label == "local_measure" && row.detail.contains("_Z7measureP4Node")));
    document.apply(Uuid::new_v4(), document.version(), Change::Undo)?;
    assert!(read(&document, &registry, "file_symbols", start, "local_measure")?.rows.is_empty());

    let line = read(&document, &registry, "source_lines", function, "")?;
    assert!(line.rows.iter().any(|row| row.source.as_ref().is_some_and(|source| {
        source.line == 10 && source.path.ends_with(Path::new("symbols.cpp"))
    })));
    let other = object.rows.iter().find(|row| row.label == "measure_counter(Node*)").unwrap().at.unwrap();
    let size = object.rows.iter().find(|row| row.at == Some(function)).unwrap().detail
        .split(" · ").find_map(|part| part.strip_suffix(" bytes")).unwrap();
    let gap = function.advance(u64::from_str_radix(size.trim_start_matches("0x"), 16)?)?;
    assert!(gap < other);
    let no_line = read(&document, &registry, "source_lines", gap, "")?;
    assert!(no_line.rows.is_empty() && no_line.diagnostic.is_some());
    let types = read(&document, &registry, "types", start, "Node")?;
    let node = types.rows.iter().find(|row| row.label == "Node").unwrap();
    assert!(node.detail.contains("next → dwarf:"));
    let pointer = node.detail.split("next → ").nth(1).unwrap().split(',').next().unwrap();
    let pointer = read(&document, &registry, "types", start, pointer)?;
    let node_id = node.detail.split(" · ").next().unwrap();
    assert!(pointer.rows.iter().any(|row| row.detail.contains(&format!("type → {node_id}"))));

    let sections = read(&document, &registry, "sections", start, "")?;
    let regions = read(&document, &registry, "regions", start, "")?;
    assert!(sections.rows.iter().any(|row| row.label == ".debug_info"
        && row.at.is_some_and(|address| address.space == revers_api::Space::File)));
    assert!(sections.rows.len() > regions.rows.len());
    let relocs = read(&document, &registry, "relocations", start, "")?;
    assert!(relocs.rows.iter().any(|row| row.label.contains("optional_hook") && row.target.is_none()));
    assert!(relocs.rows.iter().any(|row| row.detail.contains("Absolute") && row.detail.contains("Value 0x")));
    assert!(relocs.rows.iter().any(|row| row.at.is_some() && row.detail.contains("Bytes ")
        && !row.detail.contains("Bytes Unavailable")));
    let before = document.snapshot_fingerprint()?;
    let repeated = read(&document, &registry, "relocations", start, "")?;
    assert_eq!(serde_json::to_value(relocs)?, serde_json::to_value(repeated)?);
    assert_eq!(document.snapshot_fingerprint()?, before);
    let dir = tempfile::tempdir()?;
    let no_decoder = dir.path().join("no-decoder");
    let mut unknown_machine = fs::read(fixtures().join("symbols-elf"))?;
    unknown_machine[18..20].copy_from_slice(&0xfffe_u16.to_le_bytes());
    fs::write(&no_decoder, unknown_machine)?;
    let document = Document::open(&no_decoder, None)?;
    assert!(read(&document, &registry, "file_symbols", function, "measure")?.rows.iter()
        .any(|row| row.at == Some(function)));
    assert!(read(&document, &registry, "listing", function, "").is_err());
    Ok(())
}

#[test]
#[ignore = "requires locally compiled LLVM symbol fixtures"]
fn pdb_attachment_validates_the_build_and_never_switches_a_frozen_job() -> Result<()> {
    let registry = Registry::standard();
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("renamed-image.exe");
    let pdb = dir.path().join("explicitly-selected.pdb");
    fs::copy(fixtures().join("revers-debug-fixture.exe"), &image)?;
    let bytes = fs::read(fixtures().join("revers-debug-fixture.pdb"))?;
    fs::write(&pdb, &bytes)?;
    let mut document = Document::open(&image, None)?;
    let origin = document.snapshot_fingerprint()?;
    let version = document.version();
    let at = Address::va(0x140001021);
    assert!(read(&document, &registry, "source_lines", at, "")?.rows.is_empty());
    assert!(document.pdb_request(fixtures().join("symbols-other.pdb"))?.run().is_err());
    let mut changed_age = fs::read(&image)?;
    let rsds = changed_age.windows(4).position(|bytes| bytes == b"RSDS").unwrap();
    changed_age[rsds + 20..rsds + 24].copy_from_slice(&99_u32.to_le_bytes());
    let wrong_age = dir.path().join("wrong-age.exe");
    fs::write(&wrong_age, changed_age)?;
    assert!(Document::open(&wrong_age, None)?.pdb_request(pdb.clone())?.run().err().unwrap().to_string()
        .contains("GUID or age"));
    let attachment = document.pdb_request(pdb.clone())?.run()?;
    let other = Document::open(&image, None)?.pdb_request(pdb.clone())?.run()?;
    assert!(document.attach_pdb(other).is_err());
    document.attach_pdb(attachment)?;
    assert_eq!(document.version(), version);
    assert!(!document.dirty());
    assert_ne!(document.snapshot_fingerprint()?, origin);
    let generation = document.debug_generation();
    let line = read(&document, &registry, "source_lines", at, "")?;
    assert!(line.rows.iter().any(|row| row.source.as_ref().is_some_and(|source| source.line == 6
        && source.path.ends_with(Path::new("debug_target.c")))));
    let debug_symbols = read(&document, &registry, "debug_symbols", at, "")?;
    assert!(debug_symbols.rows.iter().any(|row| row.label == "main" && row.at.is_some()));
    let frozen = serde_json::to_value(document.job(query("source_lines", at, "")))?;
    assert_eq!(serde_json::from_value::<Job>(frozen.clone())?.run(&registry)?.debug_generation, generation);
    let new = document.pdb_request(pdb.clone())?.run()?;
    document.attach_pdb(new)?;
    assert_ne!(document.debug_generation(), generation);
    assert_eq!(document.version(), version);
    document.apply(Uuid::new_v4(), document.version(), Change::Annotate(at.offset, Note {
        name: "local_source".into(), ..Note::default()
    }))?;
    let edited = document.version();
    let new = document.pdb_request(pdb.clone())?.run()?;
    document.attach_pdb(new)?;
    assert_eq!(document.version(), edited);
    assert_eq!(document.note(at.offset).name, "local_source");
    assert!(document.dirty());
    document.apply(Uuid::new_v4(), document.version(), Change::Undo)?;
    assert!(document.note(at.offset).name.is_empty());
    fs::copy(fixtures().join("symbols-other.pdb"), &pdb)?;
    assert!(serde_json::from_value::<Job>(frozen)?.run(&registry).unwrap_err().to_string().contains("changed"));
    assert!(!read(&document, &registry, "hex", at, "")?.rows.is_empty());
    document.detach_pdb();
    assert_ne!(document.debug_generation(), generation);
    assert_eq!(document.snapshot_fingerprint()?, origin);
    assert!(!document.dirty());
    fs::write(&pdb, bytes)?;
    let second = dir.path().join("other.exe");
    fs::copy(fixtures().join("symbols-other.exe"), &second)?;
    let mut second = Document::open(&second, None)?;
    let attachment = second.pdb_request(fixtures().join("symbols-other.pdb"))?.run()?;
    second.attach_pdb(attachment)?;
    let msvc = read(&second, &registry, "debug_symbols", second.entry(), "measure_item")?;
    assert!(msvc.rows.iter().any(|row| row.label.contains("measure_item(") && row.detail.contains("Original ?measure_item")));
    let nodes = read(&second, &registry, "types", second.entry(), "Item")?;
    let item = nodes.rows.iter().find(|row| row.label == "Item" && row.detail.contains("fields → pdb:")).unwrap();
    let fields = item.detail.split("fields → ").nth(1).unwrap().split(',').next().unwrap();
    let fields = read(&second, &registry, "types", second.entry(), fields)?;
    let next = fields.rows.iter().find(|row| row.detail.contains("next → pdb:")).unwrap().detail
        .split("next → ").nth(1).unwrap().split(',').next().unwrap();
    let next = read(&second, &registry, "types", second.entry(), next)?;
    assert!(next.rows.iter().any(|row| row.label == "Pointer" && row.detail.contains("pointee → pdb:")));
    Ok(())
}
