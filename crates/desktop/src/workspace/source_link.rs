use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

pub(super) fn within_root(root: &Path, path: &Path) -> Result<PathBuf> {
    let workspace = "The source is outside the workspace. Open its directory as the workspace root.";
    ensure!(!path.components().any(|part| part == Component::ParentDir), "{workspace}");
    let candidate = if path.is_absolute() {
        ensure!(inside_spelling(root, path), "{workspace}");
        path.to_owned()
    } else {
        ensure!(path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)), "{workspace}");
        root.join(path)
    };
    let root = root.canonicalize().context("Cannot locate the workspace root")?;
    let resolved = candidate.canonicalize().context("Cannot locate the source in the workspace")?;
    ensure!(resolved.starts_with(root), "{workspace}");
    ensure!(resolved.is_file(), "The source location does not identify a file");
    Ok(resolved)
}

#[cfg(windows)]
fn inside_spelling(root: &Path, path: &Path) -> bool {
    use std::{borrow::Cow, path::Prefix};

    fn normalize_drive(path: &Path) -> Cow<'_, Path> {
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else { return Cow::Borrowed(path) };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else { return Cow::Borrowed(path) };
        if parts.next() != Some(Component::RootDir) {
            return Cow::Borrowed(path);
        }
        let mut spelling = PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase() as char));
        spelling.push(parts.as_path());
        Cow::Owned(spelling)
    }

    normalize_drive(path).starts_with(normalize_drive(root))
}

#[cfg(not(windows))]
fn inside_spelling(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    #[test]
    fn a_reported_source_must_resolve_inside_the_open_workspace() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("workspace");
        fs::create_dir(&root)?;
        let source = root.join("source.c");
        let outside = dir.path().join("outside.c");
        fs::write(&source, "int main() {}\n")?;
        fs::write(&outside, "int main() {}\n")?;
        assert_eq!(super::within_root(&root, &source)?, source.canonicalize()?);
        assert_eq!(super::within_root(&root.canonicalize()?, &source)?, source.canonicalize()?);
        assert_eq!(super::within_root(&root, &source.canonicalize()?)?, source.canonicalize()?);
        assert_eq!(super::within_root(&root, Path::new("source.c"))?, source.canonicalize()?);
        assert!(super::within_root(&root, &outside).is_err());
        assert!(super::within_root(&root, Path::new("../outside.c")).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the local PE/PDB debug fixture"]
    fn resolves_the_confirmed_pdb_source_under_both_workspace_spellings() -> anyhow::Result<()> {
        use revers_api::{Address, Document, Query, Registry};

        let fixtures = std::env::var_os("REVERS_SYMBOL_FIXTURES").map(std::path::PathBuf::from).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let expected = root.join("crates/debug/tests/fixtures/debug_target.c").canonicalize()?;
        let mut document = Document::open(&fixtures.join("revers-debug-fixture.exe"), None)?;
        let attachment = document.pdb_request(fixtures.join("revers-debug-fixture.pdb"))?.run()?;
        document.attach_pdb(attachment)?;
        let report = document.read(&Registry::standard(), document.version(), Query {
            kind: "source_lines".into(), at: Address::va(0x140001021), filter: String::new(), count: 16, skip: 0,
        })?;
        let source = report.report.rows.iter().find_map(|row| row.source.as_ref()).unwrap();
        assert_eq!(source.line, 6);
        assert_eq!(super::within_root(root, &source.path)?, expected);
        assert_eq!(super::within_root(&root.canonicalize()?, &source.path)?, expected);
        Ok(())
    }
}
