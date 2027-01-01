use std::io::Write;
use std::process::{Command, Stdio};

use revers_api::{Address, Answer, Document, Query, Source};

#[test]
fn worker_exchanges_a_versioned_job_without_starting_gpui() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("файл с пробелами.bin");
    std::fs::write(&path, [0x90, 0xc3])?;
    let document = Document::open(&path, Some(Source::Raw {
        language: "x86:LE:64:default:gcc".into(), base: 0x1000,
    }))?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_revers")).arg("--worker")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let job = document.job(Query {
        kind: "hex".into(), at: Address::va(0x1000), filter: String::new(), count: 1, skip: 0,
    });
    child.stdin.take().unwrap().write_all(&serde_json::to_vec(&job)?)?;
    let output = child.wait_with_output()?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: Result<Answer, String> = serde_json::from_slice(&output.stdout)?;
    let answer = reply.map_err(anyhow::Error::msg)?;
    assert_eq!(answer.version, document.version());
    assert_eq!(answer.report.rows[0].target, Some(Address::file(0)));
    Ok(())
}
