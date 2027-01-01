use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::Result;
use revers_api::{Address, Answer, Document, Query};

#[test]
#[ignore = "requires local PE/PDB symbol fixtures"]
fn desktop_worker_builds_source_links_only_for_the_frozen_pdb_selection() -> Result<()> {
    let fixtures = std::env::var_os("REVERS_SYMBOL_FIXTURES").map(PathBuf::from).unwrap();
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("image.exe");
    let pdb = dir.path().join("selected.pdb");
    std::fs::copy(fixtures.join("revers-debug-fixture.exe"), &image)?;
    std::fs::copy(fixtures.join("revers-debug-fixture.pdb"), &pdb)?;
    let mut document = Document::open(&image, None)?;
    let attachment = document.pdb_request(pdb.clone())?.run()?;
    document.attach_pdb(attachment)?;
    let query = Query { kind: "source_lines".into(), at: Address::va(0x140001021), filter: String::new(), count: 16, skip: 0 };
    let request = serde_json::to_vec(&document.job(query))?;
    let worker = || -> Result<Result<Answer, String>> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_revers")).arg("--worker")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        child.stdin.take().unwrap().write_all(&request)?;
        let output = child.wait_with_output()?;
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let answer = worker()?.map_err(anyhow::Error::msg)?;
    assert_eq!(answer.debug_generation, document.debug_generation());
    assert!(answer.report.rows.iter().any(|row| row.source.as_ref().is_some_and(|source| source.line == 6)));
    assert!(!serde_json::to_string(&answer)?.contains("selected.pdb"));
    std::fs::copy(fixtures.join("symbols-other.pdb"), &pdb)?;
    assert!(worker()?.unwrap_err().contains("Selected PDB changed"));
    Ok(())
}
