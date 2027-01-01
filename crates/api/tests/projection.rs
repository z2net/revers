use std::fs;

use revers_api::{Address, Change, Document, Job, Mapping, PROJECTION_REPORT, ProjectionRegion, ProjectionRequest,
    Registry, Source, Space, ViewContents, ViewSource};
use uuid::Uuid;

#[test]
fn projections_page_and_keep_the_original_and_working_snapshots_separate() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("projection.bin");
    fs::write(&path, [0x10, 0x20, 0x30, 0x40]).unwrap();
    let mut document = Document::open(&path, Some(Source::Raw {
        language: "x86:LE:64:default:gcc".into(), base: 0x1000,
    })).unwrap();
    let at = Address { space: Space::Other(707), offset: 0x20 };
    let region = ProjectionRegion { name: "Device".into(), start: at, size: 2, contents: ViewContents::Mapped {
        source: Address::va(0x1000), mapping: Mapping::Grouped { take: 1, stride: 2 },
    }};
    let mut request = ProjectionRequest { source: ViewSource::Working, regions: vec![region] };
    let query = request.query(at, 1).unwrap();
    let old = serde_json::to_vec(&document.job(query.clone())).unwrap();
    let registry = Registry::standard();
    assert!(registry.names().any(|name| name == PROJECTION_REPORT));
    document.apply(Uuid::new_v4(), document.version(), Change::Patch(Address::file(0), vec![0x70])).unwrap();
    let version = document.version();
    let read = |query| document.read(&registry, version, query).unwrap().report;
    let working = read(query.clone());
    assert_eq!(working.rows[0].label, "70");
    assert_eq!(working.rows[0].target, Some(Address::va(0x1000)));
    assert!(working.rows[0].detail.contains("Working · Device · VA:0x1000 · File:0x0"));
    let old = serde_json::from_slice::<Job>(&old).unwrap().run(&registry).unwrap();
    assert_eq!(old.report.rows[0].label, "10");
    assert_ne!(old.version, version);
    let second = read(revers_api::Query { skip: working.next.unwrap(), ..query.clone() });
    assert_eq!(second.rows[0].label, "30");
    assert_eq!(second.rows[0].target, Some(Address::va(0x1002)));
    assert_eq!(second.next, None);
    request.source = ViewSource::Original;
    let original = read(request.query(at, 1).unwrap());
    assert_eq!(original.rows[0].label, "10");
    assert!(original.rows[0].detail.contains("Original · Device"));
    assert_eq!(document.version(), version);
    assert_eq!(fs::read(path).unwrap(), [0x10, 0x20, 0x30, 0x40]);
}
