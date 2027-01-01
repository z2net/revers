use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use revers_api::{Address, Document, Job, Mapping, ProjectionRegion, ProjectionRequest, Query, Registry, Source, Space,
    ViewContents, ViewSource, WorkerProcess};
use serde_json::Value;

fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--worker")) {
        return fixture_worker();
    }
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("worker fixture.bin");
    fs::write(&path, [0x90, 0xc3])?;
    let document = Document::open(&path, Some(Source::Raw { language: "x86:LE:64:default".into(), base: 0x1000 }))?;
    let job = |filter: &str| document.job(Query {
        kind: "overview".into(), at: Address::va(0x1000), filter: filter.into(), count: 16, skip: 0,
    });

    let process = WorkerProcess::new();
    let answer = process.run(job(""))?;
    assert_eq!(answer.version, document.version());
    assert!(answer.report.rows.iter().any(|row| row.label == "Architecture"));
    let start = Address { space: Space::Other(15), offset: 0 };
    let projection = ProjectionRequest { source: ViewSource::Original, regions: vec![ProjectionRegion {
        start, size: 1, name: "Original return".into(), contents: ViewContents::Mapped {
            source: Address::va(0x1001), mapping: Mapping::Overlay,
        },
    }] };
    let answer = WorkerProcess::new().run(document.job(projection.query(start, 1)?))?;
    assert_eq!(answer.report.rows[0].label, "C3");
    assert_eq!(answer.report.rows[0].target, Some(Address::va(0x1001)));
    assert!(answer.report.rows[0].detail.contains("File:0x1"));

    let path_pseudocode = directory.path().join("pseudocode fixture.bin");
    fs::write(&path_pseudocode, [0xb8, 42, 0, 0, 0, 0xc3])?;
    let pseudocode = Document::open(&path_pseudocode,
        Some(Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x1000 }))?;
    let query = Query { kind: "decompile".into(), at: Address::va(0x1000), filter: String::new(), count: 16, skip: 0 };
    let received = WorkerProcess::new().run(pseudocode.job(query.clone()))?;
    let direct = pseudocode.read(&Registry::standard(), pseudocode.version(), query.clone())?;
    assert_eq!(received.query, query);
    assert_eq!(received.version, pseudocode.version());
    assert_eq!(received.report.text, direct.report.text);
    assert!(!received.report.text_origins.is_empty());
    assert_eq!(received.report.text_origins, direct.report.text_origins);

    let mismatch = WorkerProcess::new().run(job("mismatch")).unwrap_err();
    assert!(format!("{mismatch:#}").contains("mismatched report"));

    let marker = path.with_extension("worker-ready");
    let process = WorkerProcess::new();
    let pending = job("cancel");
    thread::scope(|scope| {
        let run = scope.spawn(|| process.run(pending));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.is_file() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let ready = marker.is_file();
        let duplicate = process.run(job(""));
        process.cancel();
        let cancelled = run.join().expect("worker thread").unwrap_err();
        assert!(ready, "worker did not receive the job");
        assert!(duplicate.unwrap_err().to_string().contains("already been used"));
        assert_eq!(cancelled.to_string(), "Analysis cancelled");
    });
    Ok(())
}

fn fixture_worker() -> Result<()> {
    let request: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let filter = request["query"]["filter"].as_str().unwrap_or_default();
    if filter == "cancel" {
        let path: PathBuf = serde_json::from_value(request["path"].clone())?;
        fs::write(path.with_extension("worker-ready"), b"")?;
        loop {
            thread::park();
        }
    }
    let mismatch = filter == "mismatch";
    let job: Job = serde_json::from_value(request)?;
    let answer = job.run(&Registry::standard()).map(|mut answer| {
        if mismatch {
            answer.query.at = Address::file(answer.query.at.offset);
        }
        answer
    }).map_err(|error| format!("{error:#}"));
    ensure!(answer.is_ok(), "The fixture failed to read its own document");
    serde_json::to_writer(std::io::stdout().lock(), &answer)?;
    Ok(())
}
