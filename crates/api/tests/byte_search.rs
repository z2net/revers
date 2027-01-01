#[path = "fixtures/universal.rs"]
mod fixture;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use contracts::{ImageInfo, Memory, Region};
use memory::{FileBytes, Map};
use revers_api::export::ExportContent;
use revers_api::{
    Address, BytePattern, ByteSearchDirection::{Next, Previous}, ByteSearchLayer::{Original, Working},
    Change, Document, Job, LoadProvider, LoaderImage, OpenSelection, Query, Registry, SelectionRequired, Source, Space,
};
use revers_scan::ScanError;
use uuid::Uuid;

#[test]
fn navigation_wraps_overlapping_hits_and_finds_matches_split_between_chunks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("chunk.bin");
    let mut bytes = vec![0; 65539];
    bytes[65535..65538].fill(0xaa);
    fs::write(&path, bytes)?;
    let document = Document::open_hex(&path, &Registry::default())?;
    let snapshot = document.byte_search_snapshot(Space::File, Working);
    let pattern = BytePattern::hex("AA AA")?;
    let cancel = AtomicBool::new(false);
    for (from, direction, expected, wrapped) in [
        (None, Next, 65535, false),
        (Some(65535), Next, 65536, false),
        (Some(65536), Next, 65535, true),
        (None, Previous, 65536, false),
        (Some(65535), Previous, 65536, true),
        (Some(65536), Previous, 65535, false),
    ] {
        let hit = snapshot.find(&pattern, from, direction, &cancel)?.unwrap();
        assert_eq!((hit.address, hit.len, hit.wrapped), (Address::file(expected), 2, wrapped));
    }
    let single = BytePattern::hex("AA AA AA")?;
    assert!(snapshot.find(&single, Some(65535), Previous, &cancel)?.unwrap().wrapped);
    assert!(snapshot.find(&BytePattern::hex("1A")?, None, Next, &cancel)?.is_none());
    let error = snapshot.find(&pattern, None, Next, &AtomicBool::new(true)).unwrap_err();
    assert_eq!(error.downcast_ref::<ScanError>(), Some(&ScanError::Cancelled));

    let original = document.byte_search_snapshot(Space::File, Original);
    fs::write(&path, [0xbb; 16])?;
    let reopened = Document::open_hex(&path, &Registry::default())?;
    assert!(reopened.byte_search_snapshot(Space::File, Working).find(&pattern, None, Next, &cancel)?.is_none());
    for captured in [snapshot, original] {
        assert_eq!(captured.find(&pattern, None, Next, &cancel)?.unwrap().address, Address::file(65535));
    }
    Ok(())
}

struct TestMap;

impl LoadProvider for TestMap {
    fn name(&self) -> &'static str { "test-spaces" }
    fn version(&self) -> u32 { 1 }

    fn candidates(&self, original: &[u8]) -> Result<Option<Vec<LoaderImage>>> {
        Ok(Some(vec![LoaderImage {
            index: 0, architecture: "test".into(), offset: 0, size: original.len() as u64, identity: "test".into(),
        }]))
    }

    fn load(&self, _: &str, file: FileBytes, image: &LoaderImage) -> Result<(ImageInfo, Arc<dyn Memory>)> {
        let region = |start, size, file_start, file_size| Region {
            name: "test".into(), start, size, file_start, file_size, read: true, write: false, execute: false,
        };
        let map = Map::from_file(file, vec![
            region(Address::va(0x100), 2, 3, 2),
            region(Address::va(0x102), 3, 0, 2),
            region(Address::va(0x106), 1, 2, 1),
            region(Address::va(u64::MAX), 1, 5, 1),
            region(Address { space: Space::Other(7), offset: 0x20 }, 1, 2, 1),
            region(Address { space: Space::Other(8), offset: 0x20 }, 1, 3, 1),
        ])?;
        let info = ImageInfo {
            format: "test".into(), architecture: image.architecture.clone(), entry: None, little_endian: true,
            file_size: image.size, imports: Vec::new(), exports: Vec::new(),
        };
        Ok((info, Arc::new(map)))
    }
}

#[test]
fn finds_bytes_in_the_selected_layer_and_address_space_without_joining_holes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("spaces.bin");
    fs::write(&path, [0xef, 0x68, 0x61, 0xab, 0xcd, 0xdd])?;
    let mut registry = Registry::standard();
    registry.register_loader(TestMap)?;
    let offer = Document::open_hex(&path, &registry).err().unwrap().downcast::<SelectionRequired>()?;
    assert_eq!(offer.choices.len(), 1);
    let mut document = Document::open_with(&path, None, Some(OpenSelection {
        digest: offer.digest, choice: offer.choices[0].clone(),
    }), &registry)?;
    let snapshot = document.byte_search_snapshot(Space::Virtual, Working);
    let cancel = AtomicBool::new(false);
    let adjacent = BytePattern::hex("CD EF")?;
    let address = |hit: Option<revers_api::ByteSearchHit>| hit.map(|hit| hit.address);
    for direction in [Next, Previous] {
        assert_eq!(address(snapshot.find(&adjacent, None, direction, &cancel)?), Some(Address::va(0x101)));
    }
    assert!(snapshot.find(&BytePattern::hex("00 61")?, None, Next, &cancel)?.is_none());
    assert_eq!(address(snapshot.find(&BytePattern::hex("68 00")?, None, Next, &cancel)?), Some(Address::va(0x103)));
    let maximum = snapshot.find(&BytePattern::hex("DD")?, Some(u64::MAX), Next, &cancel)?.unwrap();
    assert_eq!((maximum.address, maximum.wrapped), (Address::va(u64::MAX), true));

    document.apply(Uuid::new_v4(), document.version(), Change::Patch(Address::va(0x101), vec![0xb2]))?;
    let current = document.byte_search_snapshot(Space::Virtual, Working);
    let original = document.byte_search_snapshot(Space::Virtual, Original);
    assert_ne!(snapshot.version(), current.version());
    assert!(current.find(&adjacent, None, Next, &cancel)?.is_none());
    for old in [snapshot, original] {
        assert_eq!(address(old.find(&adjacent, None, Next, &cancel)?), Some(Address::va(0x101)));
    }
    assert!(document.byte_search_snapshot(Space::Virtual, Original)
        .find(&BytePattern::hex("68 00")?, None, Next, &cancel)?.is_none());
    assert_eq!(address(document.byte_search_snapshot(Space::Other(7), Working)
        .find(&BytePattern::hex("61")?, None, Next, &cancel)?), Some(Address { space: Space::Other(7), offset: 0x20 }));
    assert!(document.byte_search_snapshot(Space::Other(8), Working)
        .find(&BytePattern::hex("61")?, None, Next, &cancel)?.is_none());
    Ok(())
}

#[test]
fn hex_file_bytes_preserve_open_paths_and_round_trip_edits_through_worker_and_export() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("bytes.bin");
    let initial = b"XYZ123";
    fs::write(&path, initial)?;
    let registry = Registry::standard();
    assert!(Document::open(&path, None).is_err());
    let raw = Document::open(&path, Some(Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4000 }))?;
    assert_eq!(raw.entry(), Address::va(0x4000));

    let mut document = Document::open_hex(&path, &registry)?;
    assert!(document.is_file_only());
    assert_eq!(document.entry(), Address::file(0));
    assert!(!document.contains_mapped(Address::va(0)));
    let query = |kind: &str| Query {
        kind: kind.into(), at: Address::file(0), filter: String::new(), count: 16, skip: 0,
    };
    let overview = document.read(&registry, document.version(), query("overview"))?.report;
    assert!(overview.rows.iter().any(|row| row.label == "Byte order" && row.detail == "Not applicable"));
    assert!(document.read(&registry, document.version(), query("listing")).is_err());

    for change in [
        Change::Patch(Address::file(0), b"MZ".to_vec()),
        Change::Patch(Address::file(4), vec![b'4']),
        Change::Undo,
    ] {
        document.apply(Uuid::new_v4(), document.version(), change)?;
    }
    assert_eq!(document.working_bytes_for_patch(Address::file(4), 1)?, b"2");
    for change in [Change::Redo, Change::Save] {
        document.apply(Uuid::new_v4(), document.version(), change)?;
    }
    let reopened = Document::open(&path, None)?;
    assert!(reopened.is_file_only());
    assert_eq!(reopened.working_bytes_for_patch(Address::file(0), 6)?, b"MZZ143");
    let job = serde_json::to_vec(&reopened.job(query("hex")).with_hex_grid())?;
    let answer = serde_json::from_slice::<Job>(&job)?.run(&registry)?;
    let cells = answer.report.hex_grid.unwrap().rows.remove(0).cells;
    assert_eq!(cells.iter().map(|cell| cell.value).collect::<Vec<_>>(), b"MZZ143");
    for (source, expected) in [(Working, b"MZZ143"), (Original, initial)] {
        let destination = dir.path().join(format!("{source:?}.bin"));
        reopened.export_snapshot().prepare(&destination, ExportContent::Binary(source))?.publish(&reopened)?;
        assert_eq!(fs::read(destination)?, expected);
    }
    assert_eq!(fs::read(&path)?, initial);
    fs::write(dir.path().join("bytes.bin.revers.json"), b"broken")?;
    assert!(Document::open_hex(&path, &registry).is_err());
    assert!(Document::open_hex(dir.path(), &registry).is_err());
    let empty = dir.path().join("empty.bin");
    fs::write(&empty, [])?;
    assert!(Document::open_hex(&empty, &registry).is_err());
    Ok(())
}

#[test]
fn native_auto_open_remains_primary_and_universal_search_keeps_absolute_file_offsets() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("universal");
    let mut bytes = fixture::fat(false);
    bytes[fixture::FIRST + fixture::CODE] = 0xfe;
    fs::write(&path, &bytes)?;
    let registry = Registry::standard();
    let offer = Document::open_hex(&path, &registry).err().unwrap().downcast::<SelectionRequired>()?;
    assert_eq!(offer.choices.len(), 2);
    assert!(offer.choices.iter().all(|choice| choice.provider == "universal-macho"));
    let document = Document::open_with(&path, None, Some(OpenSelection {
        digest: offer.digest, choice: offer.choices[1].clone(),
    }), &registry)?;
    let snapshot = document.byte_search_snapshot(Space::File, Original);
    let hit = snapshot.find(&BytePattern::hex("31 C0 C3")?, None, Next, &AtomicBool::new(false))?;
    assert_eq!(hit.unwrap().address, Address::file((fixture::SECOND + fixture::CODE) as u64));
    assert!(snapshot.find(&BytePattern::hex("FE C3")?, None, Next, &AtomicBool::new(false))?.is_none());

    let thin = dir.path().join("thin");
    fs::write(&thin, &bytes[fixture::FIRST..fixture::FIRST + fixture::IMAGE_SIZE])?;
    assert!(!Document::open_hex(&thin, &registry)?.is_file_only());
    Ok(())
}
