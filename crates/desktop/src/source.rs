use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;

#[derive(Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    bytes: Arc<[u8]>,
    pub text: Arc<str>,
    bom: bool,
    crlf: bool,
}

pub enum Save {
    Written(SourceFile),
    Conflict(SourceFile),
}

#[derive(Debug)]
pub(crate) struct NonTextSource;

impl std::fmt::Display for NonTextSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("This file is binary or is not UTF-8.")
    }
}

impl std::error::Error for NonTextSource {}

impl SourceFile {
    pub fn read(path: &Path) -> Result<Self> {
        let path = path.canonicalize().context("Cannot resolve source path")?;
        let bytes = fs::read(&path).context("Cannot read source file")?;
        Self::decode(path, bytes)
    }

    pub(crate) fn decode(path: PathBuf, bytes: Vec<u8>) -> Result<Self> {
        if bytes.contains(&0) {
            return Err(NonTextSource.into());
        }
        let input = std::str::from_utf8(&bytes).map_err(|_| NonTextSource)?;
        let bom = input.starts_with('\u{feff}');
        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        let crlf = input.contains("\r\n") && input.split("\r\n").all(|line| !line.contains('\n'));
        let text = Arc::from(input.replace("\r\n", "\n"));
        Ok(Self { path, bytes: bytes.into(), text, bom, crlf })
    }

    pub(crate) fn check_saved_version(&self) -> Result<()> {
        let path = self.path.canonicalize().context("The script is no longer available")?;
        ensure!(path == self.path && path.is_file(), "The script no longer points to the saved file");
        let disk = File::open(path).context("Cannot read the saved script")?;
        self.check_saved_bytes(disk)
    }

    pub(crate) fn check_saved_bytes(&self, mut disk: impl Read) -> Result<()> {
        let mut chunk = [0; 8192];
        let mut saved = self.bytes.as_ref();
        loop {
            let count = match disk.read(&mut chunk) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                result => result.context("Cannot read the saved script")?,
            };
            if count == 0 {
                ensure!(saved.is_empty(), "The script changed on disk. Close the tab and reopen it before running.");
                return Ok(());
            }
            saved = saved.strip_prefix(&chunk[..count])
                .context("The script changed on disk. Close the tab and reopen it before running.")?;
        }
    }

    pub fn save(path: &Path, text: &str, base: Option<&Self>) -> Result<Save> {
        let destination = Self::destination(path)?;
        let path = destination.as_path();
        let parent = path.parent().context("No destination directory")?;
        let mut bytes = Vec::new();
        if let Some(base) = base {
            ensure!(base.path == path, "The saved version belongs to another path");
            let disk = Self::read_version(path)?;
            if disk.bytes != base.bytes {
                return Ok(Save::Conflict(disk));
            }
            if base.text.as_ref() == text {
                return Ok(Save::Written(disk));
            }
            if base.bom {
                bytes.extend_from_slice("\u{feff}".as_bytes());
            }
        }
        if base.is_some_and(|file| file.crlf) {
            bytes.extend_from_slice(text.replace('\n', "\r\n").as_bytes());
        } else {
            bytes.extend_from_slice(text.as_bytes());
        }
        let saved = Self::decode(path.to_owned(), bytes)?;
        let mut tmp = NamedTempFile::new_in(parent)?;
        tmp.write_all(&saved.bytes)?;
        if let Some(base) = base {
            let permissions = fs::metadata(path)?.permissions();
            ensure!(!permissions.readonly(), "The file is read-only");
            tmp.as_file().set_permissions(permissions)?;
            tmp.as_file().sync_all()?;
            let disk = Self::read_version(path)?;
            if disk.bytes != base.bytes {
                return Ok(Save::Conflict(disk));
            }
            tmp.persist(path)?;
        } else {
            tmp.as_file().sync_all()?;
            if let Err(error) = tmp.persist_noclobber(path) {
                if error.error.kind() == ErrorKind::AlreadyExists {
                    return Ok(Save::Conflict(Self::read_version(path)?));
                }
                return Err(error.into());
            }
        }
        Ok(Save::Written(saved))
    }

    fn read_version(path: &Path) -> Result<Self> {
        let disk = Self::read(path)?;
        ensure!(disk.path == path, "The destination now points to a different file: {}", revers_views::display_path(path));
        Ok(disk)
    }

    pub fn destination(path: &Path) -> Result<PathBuf> {
        let name = path.file_name().context("Missing file name")?;
        let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty())
            .context("No destination directory")?;
        Ok(parent.canonicalize()?.join(name))
    }
}

pub(crate) fn is_runnable_bash_path(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("sh") || ext.eq_ignore_ascii_case("bash"))
}

pub fn directory(path: &Path) -> Result<(PathBuf, Vec<(PathBuf, bool)>)> {
    let root = path.canonicalize()?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        entries.push((entry.path(), entry.path().is_dir()));
    }
    entries.sort_unstable_by(|(a, da), (b, db)| db.cmp(da).then_with(|| a.cmp(b)));
    Ok((root, entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_preserve_encoding_and_protect_other_writers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("файл с пробелами.rs");
        fs::write(&path, "\u{feff}раз\r\n")?;
        let file = SourceFile::read(&path)?;
        assert_eq!(&*file.text, "раз\n");
        let Save::Written(saved) = SourceFile::save(&file.path, "два\n", Some(&file))? else { panic!() };
        assert_eq!(fs::read_to_string(&path)?, "\u{feff}два\r\n");
        fs::write(&path, "changed")?;
        let Save::Conflict(other) = SourceFile::save(&file.path, "три", Some(&saved))? else { panic!() };
        assert_eq!(&*other.text, "changed");
        fs::write(&path, "again")?;
        assert!(matches!(SourceFile::save(&file.path, "три", Some(&other))?, Save::Conflict(_)));
        assert_eq!(fs::read_to_string(path)?, "again");
        Ok(())
    }

    #[test]
    fn creating_does_not_clobber_and_directories_are_lazy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::create_dir_all(dir.path().join("root/sub"))?;
        let path = dir.path().join("text");
        assert!(matches!(SourceFile::save(&path, "one", None)?, Save::Written(_)));
        assert!(matches!(SourceFile::save(&path, "two", None)?, Save::Conflict(_)));
        assert_eq!(fs::read_to_string(&path)?, "one");
        let (_, entries) = directory(dir.path())?;
        assert_eq!(entries.len(), 2);
        assert!(entries[0].1);
        fs::write(&path, [0x00])?;
        assert!(SourceFile::read(&path).is_err());
        fs::write(&path, [0xff])?;
        assert!(SourceFile::read(&path).is_err());
        Ok(())
    }
}
