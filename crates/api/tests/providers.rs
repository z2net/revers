#[path = "fixtures/universal.rs"]
mod fixture;

use std::fs;
use std::path::Path;

use anyhow::Result;
use revers_api::{Address, Change, Document, Job, LoadProvider, LoaderImage, OpenSelection, Query, Registry,
    SelectionRequired, Source};
use serde_json::Value;
use uuid::Uuid;

use fixture::{CODE, CPU, FIRST, IMAGE_SIZE, SECOND, VA, fat};

fn offer(path: &Path, registry: &Registry) -> SelectionRequired {
    Document::open_with(path, None, None, registry).err().unwrap().downcast().unwrap()
}

fn select(path: &Path, offer: &SelectionRequired, index: usize, registry: &Registry) -> Result<Document> {
    Document::open_with(path, None, Some(OpenSelection {
        digest: offer.digest.clone(), choice: offer.choices[index].clone(),
    }), registry)
}

fn query(kind: &str, at: Address, filter: &str) -> Query {
    Query { kind: kind.into(), at, filter: filter.into(), count: 32, skip: 0 }
}

fn change(document: &mut Document, change: Change) -> Result<()> {
    document.apply(Uuid::new_v4(), document.version(), change)?;
    Ok(())
}

struct TestProvider {
    name: &'static str,
    contract: u32,
    requires: &'static [&'static str],
}

impl LoadProvider for TestProvider {
    fn name(&self) -> &'static str { self.name }
    fn version(&self) -> u32 { 4 }
    fn contract_version(&self) -> u32 { self.contract }
    fn requires(&self) -> &'static [&'static str] { self.requires }

    fn candidates(&self, original: &[u8]) -> Result<Option<Vec<LoaderImage>>> {
        Ok(original.starts_with(b"\xcf\xfa\xed\xfe").then(|| vec![LoaderImage {
            index: 0, architecture: "X86_64".into(), offset: 0, size: original.len() as u64,
            identity: "external-thin".into(),
        }]))
    }
}

#[test]
fn composition_requires_registered_versions_and_distinguishes_overlapping_providers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("thin");
    fs::write(&path, &fat(false)[FIRST..FIRST + IMAGE_SIZE])?;
    let mut registry = Registry::standard();
    registry.register_loader(TestProvider { name: "test-provider", contract: 1, requires: &["object"] })?;
    for rejected in [
        TestProvider { name: "test-provider", contract: 1, requires: &[] },
        TestProvider { name: "bad-version", contract: 2, requires: &[] },
        TestProvider { name: "bad-dependency", contract: 1, requires: &["absent"] },
    ] {
        assert!(registry.register_loader(rejected).is_err());
    }
    let choices = offer(&path, &registry);
    assert_eq!(choices.choices.iter().map(|choice| choice.provider.as_str()).collect::<Vec<_>>(),
        ["object", "test-provider"]);
    for index in 0..2 {
        let document = select(&path, &choices, index, &registry)?;
        assert_eq!(document.loader_choice(), Some(&choices.choices[index]));
        let overview = query("overview", document.entry(), "");
        assert!(document.read(&registry, document.version(), overview.clone())?
            .report.rows.iter().any(|row| row.label == "Architecture"));
        let job = serde_json::to_value(document.job(overview))?;
        serde_json::from_value::<Job>(job.clone())?.run(&registry)?;
        if index == 1 {
            assert!(serde_json::from_value::<Job>(job)?.run(&Registry::standard()).unwrap_err()
                .to_string().contains("Loader is unavailable"));
        }
    }
    Ok(())
}

#[test]
fn fat32_and_fat64_require_choice_and_reject_invalid_catalogs_and_thin_identity() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("universal");
    let registry = Registry::standard();
    for wide in [false, true] {
        let mut bytes = fat(wide);
        fs::write(&path, &bytes)?;
        let choices = offer(&path, &registry);
        assert_eq!(choices.choices.len(), 2);
        assert_eq!(choices.choices[0].image.architecture, choices.choices[1].image.architecture);
        assert_eq!(choices.choices[0].image.offset, FIRST as u64);
        assert_eq!(choices.choices[1].image.offset, SECOND as u64);
        assert_eq!(select(&path, &choices, 1, &registry)?.entry(), Address::va(VA));
        let mut invalid = choices.choices[0].clone();
        invalid.image.index = 9;
        assert!(Document::open_with(&path, None, Some(OpenSelection { digest: choices.digest, choice: invalid }),
            &registry).is_err());

        bytes[SECOND + 8..SECOND + 12].copy_from_slice(&0x8000_0003_u32.to_le_bytes());
        fs::write(&path, &bytes)?;
        select(&path, &offer(&path, &registry), 1, &registry)?;
        bytes[SECOND + 8..SECOND + 12].copy_from_slice(&4_u32.to_le_bytes());
        fs::write(&path, &bytes)?;
        assert!(select(&path, &offer(&path, &registry), 1, &registry).err().unwrap().to_string().contains("subtype"));
        bytes[SECOND + 4..SECOND + 8].copy_from_slice(&(CPU + 1).to_le_bytes());
        fs::write(&path, &bytes)?;
        assert!(select(&path, &offer(&path, &registry), 1, &registry).is_err());

        let valid = fat(wide);
        let rejected = |bytes: &[u8], expected: &str| {
            fs::write(&path, bytes).unwrap();
            let error = Document::open(&path, None).err().unwrap();
            assert!(error.to_string().contains(expected), "{error:#}");
        };
        rejected(&valid[..15], "nfat_arch");
        rejected(&valid[..SECOND + 1], "range or alignment");
        let mut empty = valid.clone();
        empty[4..8].copy_from_slice(&0_u32.to_be_bytes());
        rejected(&empty, "contains no images");
        let mut broken = valid.clone();
        for (offset, expected) in [(0, "range or alignment"), (FIRST as u64 + 1, "range or alignment"),
            (FIRST as u64, "overlap"), (if wide { u64::MAX } else { u32::MAX as u64 }, if wide { "overflows" }
                else { "range or alignment" })]
        {
            if wide {
                broken[48..56].copy_from_slice(&offset.to_be_bytes());
            } else {
                broken[36..40].copy_from_slice(&(offset as u32).to_be_bytes());
            }
            rejected(&broken, expected);
        }

        let mut no_code = valid.clone();
        no_code[SECOND + 92..SECOND + 96].copy_from_slice(&1_u32.to_le_bytes());
        fs::write(&path, &no_code)?;
        assert_eq!(select(&path, &offer(&path, &registry), 1, &registry)?.entry(), Address::file(SECOND as u64));

        let mut no_decoder = valid;
        let unknown_cpu = 0x0100_007f_u32;
        let table_cpu = if wide { 40 } else { 28 };
        no_decoder[table_cpu..table_cpu + 4].copy_from_slice(&unknown_cpu.to_be_bytes());
        no_decoder[SECOND + 4..SECOND + 8].copy_from_slice(&unknown_cpu.to_le_bytes());
        fs::write(&path, &no_decoder)?;
        let mapped = select(&path, &offer(&path, &registry), 1, &registry)?;
        assert!(mapped.is_executable(Address::va(VA)));
        assert!(mapped.read(&registry, mapped.version(), query("hex", Address::va(VA), "")).is_ok());
        assert!(mapped.read(&registry, mapped.version(), query("listing", Address::va(VA), "")).is_err());
    }
    Ok(())
}

#[test]
fn working_and_original_reads_stay_in_the_chosen_physical_range() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("universal");
    let original = fat(false);
    fs::write(&path, &original)?;
    let registry = Registry::standard();
    let choices = offer(&path, &registry);
    let mut first = select(&path, &choices, 0, &registry)?;
    let mut second = select(&path, &choices, 1, &registry)?;
    assert_ne!(first.snapshot_fingerprint()?, second.snapshot_fingerprint()?);
    let read = |doc: &Document, kind, at, filter| doc.read(&registry, doc.version(), query(kind, at, filter));
    let va = Address::va(VA);
    assert_eq!(read(&first, "hex", va, "")?.report.rows[0].target, Some(Address::file((FIRST + CODE) as u64)));
    assert_eq!(read(&second, "hex", va, "")?.report.rows[0].target, Some(Address::file((SECOND + CODE) as u64)));
    assert!(!second.is_executable(Address::va(VA + (IMAGE_SIZE - CODE) as u64)));
    let first_at = Address::file((FIRST + CODE) as u64);
    assert!(read(&second, "hex", first_at, "").is_err());
    assert!(read(&second, "original", first_at, "").is_err());
    assert!(read(&second, "find", va, "alpha")?.report.rows.is_empty());
    let second_text = Address::file((SECOND + CODE + 4) as u64);
    assert_eq!(read(&second, "find", va, "beta")?.report.rows[0].at, Some(second_text));
    assert_eq!(read(&second, "strings", va, "BETA")?.report.rows[0].at, Some(second_text));
    change(&mut second, Change::Patch(va, vec![0x90, 0x90]))?;
    assert!(read(&second, "listing", va, "")?.report.rows[0].detail.starts_with("90"));
    assert!(read(&second, "hex", va, "")?.report.rows[0].label.starts_with("90 90"));
    assert!(read(&second, "original", va, "")?.report.rows[0].label.starts_with("31 C0"));
    change(&mut second, Change::Patch(second_text, b"z".to_vec()))?;
    assert_eq!(read(&second, "find_hex", va, "7a 65 74 61")?.report.rows[0].at, Some(second_text));
    assert!(read(&second, "find", va, "alpha")?.report.rows.is_empty());
    assert!(change(&mut second, Change::Patch(first_at, vec![0xcc])).is_err());
    assert!(change(&mut second, Change::Patch(Address::file((SECOND + IMAGE_SIZE - 1) as u64), vec![1, 2])).is_err());
    change(&mut second, Change::Undo)?;
    change(&mut second, Change::Undo)?;
    assert!(read(&second, "hex", va, "")?.report.rows[0].label.starts_with("31 C0"));
    change(&mut first, Change::Patch(va, vec![0xcc]))?;
    assert!(read(&second, "hex", va, "")?.report.rows[0].label.starts_with("31 C0"));
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[test]
fn desktop_hex_grid_is_opt_in_and_preserves_exact_cells_and_backing() -> Result<()> {
    use revers_api::export::ExportContent;
    use revers_api::{HexByte, HexStop};

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fat");
    fs::write(&path, fat(true))?;
    let registry = Registry::standard();
    let mut document = select(&path, &offer(&path, &registry), 1, &registry)?;
    change(&mut document, Change::Patch(Address::va(VA + 1), vec![0x20]))?;
    let at = Address::va(VA);
    let ordinary = serde_json::to_value(document.job(query("hex", at, "")))?;
    assert!(ordinary.get("hex_grid").is_none());
    let ordinary = serde_json::from_value::<Job>(ordinary)?.run(&registry)?;
    assert!(serde_json::to_value(&ordinary.report)?.get("hex_grid").is_none());

    let grid = |kind, at| -> Result<_> {
        let job = serde_json::to_value(document.job(query(kind, at, "")).with_hex_grid())?;
        Ok(serde_json::from_value::<Job>(job)?.run(&registry)?)
    };
    let working = grid("hex", at)?;
    assert_eq!(ordinary.report.rows[0].label, working.report.rows[0].label);
    let first = &working.report.hex_grid.as_ref().unwrap().rows[0];
    assert_eq!(first.at, at);
    assert_eq!(first.cells[1], HexByte { value: 0x20, file_offset: Some((SECOND + CODE + 1) as u64) });
    let original = grid("original", at)?.report.hex_grid.unwrap();
    assert_eq!(original.rows[0].cells[1].value, 0xc0);

    let last = Address::va(VA + (IMAGE_SIZE - CODE - 1) as u64);
    let tail = grid("hex", last)?.report.hex_grid.unwrap();
    assert!(tail.rows[0].cells[0].file_offset.is_some());
    assert_eq!(tail.rows[0].cells[1], HexByte { value: 0, file_offset: None });
    let tail = grid("original", last)?.report.hex_grid.unwrap();
    assert_eq!(tail.rows[0].cells.len(), 1);
    assert_eq!(tail.stop, HexStop::Unbacked(last.advance(1)?));
    let file = grid("hex", Address::file((SECOND + IMAGE_SIZE - 1) as u64))?.report.hex_grid.unwrap();
    assert_eq!(file.rows[0].cells.len(), 1);
    assert_eq!(file.stop, HexStop::FileEnd(Address::file((SECOND + IMAGE_SIZE) as u64)));
    assert!(grid("hex", Address::file(FIRST as u64))?.report.hex_grid.unwrap().rows.is_empty());

    let legacy_export = dir.path().join("legacy.json");
    let grid_export = dir.path().join("grid.json");
    for (destination, answer) in [(&legacy_export, ordinary), (&grid_export, working)] {
        document.export_snapshot().prepare(destination, ExportContent::Page(answer))?.publish(&document)?;
    }
    assert_eq!(fs::read(legacy_export)?, fs::read(grid_export)?);
    Ok(())
}

#[test]
fn reopen_worker_and_sidecar_verify_the_complete_source_and_selected_slice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fat");
    let sidecar = dir.path().join("fat.revers.json");
    let mut original = fat(true);
    fs::write(&path, &original)?;
    let registry = Registry::standard();
    let choices = offer(&path, &registry);
    let mut second = select(&path, &choices, 1, &registry)?;
    change(&mut second, Change::Patch(Address::va(VA), vec![0x90, 0x90]))?;
    let job = serde_json::to_value(second.job(query("hex", Address::va(VA), "")))?;
    change(&mut second, Change::Save)?;
    assert!(select(&path, &choices, 0, &registry).is_err());
    let reopened = Document::open(&path, None)?;
    assert_eq!(reopened.loader_choice(), second.loader_choice());
    let restored = project::Project::open(&path, None)?;
    let mut exported = original.clone();
    exported[SECOND + CODE..SECOND + CODE + 2].copy_from_slice(&[0x90, 0x90]);
    assert_eq!(restored.original(), original);
    assert_eq!(restored.snapshot().value().file().chunks().flatten().copied().collect::<Vec<_>>(), exported);
    let run = |job| serde_json::from_value::<Job>(job)?.run(&registry);
    assert!(run(job.clone())?.report.rows[0].label.starts_with("90 90"));
    let saved: Value = serde_json::from_slice(&fs::read(&sidecar)?)?;
    assert_eq!(saved["version"], 2);
    for (field, value) in [("version", serde_json::json!(17)), ("provider", serde_json::json!("unavailable"))] {
        let mut bad = saved.clone();
        if field == "version" { bad[field] = value; } else { bad["loader"][field] = value; }
        fs::write(&sidecar, serde_json::to_vec(&bad)?)?;
        assert!(Document::open(&path, None).is_err());
    }
    let mut wrong_loader_version = saved.clone();
    wrong_loader_version["loader"]["version"] = serde_json::json!(2);
    fs::write(&sidecar, serde_json::to_vec(&wrong_loader_version)?)?;
    assert!(Document::open(&path, None).err().unwrap().to_string().contains("Loader version is unavailable"));
    let mut wrong = job.clone();
    wrong["record"]["loader"]["image"]["index"] = serde_json::json!(0);
    assert!(run(wrong).is_err());
    let mut bad = saved.clone();
    bad["edits"]["patches"]["0"] = serde_json::json!(255);
    fs::write(&sidecar, serde_json::to_vec(&bad)?)?;
    assert!(Document::open(&path, None).err().unwrap().to_string().contains("outside the image"));
    fs::write(&sidecar, serde_json::to_vec(&saved)?)?;
    original[FIRST + CODE] = 0xcc;
    fs::write(&path, &original)?;
    assert!(Document::open(&path, None).is_err());
    assert!(select(&path, &choices, 1, &registry).err().unwrap().to_string().contains("changed"));
    assert!(run(job).is_err());

    let raw = dir.path().join("raw");
    fs::write(&raw, b"\x90\xc3")?;
    let mut legacy = Document::open(&raw, Some(Source::Raw { language: "x86:LE:64:default".into(), base: VA }))?;
    change(&mut legacy, Change::Save)?;
    let legacy_saved: Value = serde_json::from_slice(&fs::read(dir.path().join("raw.revers.json"))?)?;
    assert_eq!(legacy_saved["version"], 1);
    assert!(legacy_saved.get("loader").is_none());
    assert_eq!(legacy.snapshot_fingerprint()?, Document::open(&raw, None)?.snapshot_fingerprint()?);
    Ok(())
}
