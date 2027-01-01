#[path = "../../api/tests/fixtures/universal.rs"]
mod fixture;

use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::Result;
use revers_api::{Address, Answer, Change, Document, OpenSelection, Query, Registry, SelectionRequired};
use uuid::Uuid;

#[test]
fn desktop_worker_reopens_the_chosen_slice_from_the_job_snapshot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("universal");
    let original = fixture::fat(true);
    std::fs::write(&path, &original)?;
    let choices = Document::open(&path, None).err().unwrap().downcast::<SelectionRequired>()?;
    let selected = OpenSelection { digest: choices.digest, choice: choices.choices[1].clone() };
    let mut document = Document::open_with(&path, None, Some(selected), &Registry::default())?;
    document.apply(Uuid::new_v4(), document.version(), Change::Patch(Address::va(fixture::VA), vec![0x90, 0x90]))?;
    let query = Query { kind: "listing".into(), at: Address::va(fixture::VA), filter: String::new(), count: 2, skip: 0 };
    let request = serde_json::to_vec(&document.job(query))?;
    let worker = || -> Result<Result<Answer, String>> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_revers")).arg("--worker")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        child.stdin.take().unwrap().write_all(&request)?;
        let output = child.wait_with_output()?;
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    for _ in 0..2 {
        let answer = worker()?.map_err(anyhow::Error::msg)?;
        assert_eq!(answer.version, document.version());
        assert_eq!(answer.report.rows[0].detail, "90");
        assert_eq!(answer.report.rows[1].detail, "90");
    }
    let mut changed = original;
    changed[fixture::FIRST + fixture::CODE] = 0xcc;
    std::fs::write(&path, changed)?;
    assert!(worker()?.unwrap_err().contains("different binary content"));
    Ok(())
}
