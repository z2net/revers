use std::env;
use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;

use super::SettingsFile;

pub(super) fn profile_path() -> Result<PathBuf> {
    let absolute = |name| env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    #[cfg(windows)]
    let root = absolute("LOCALAPPDATA").map(|path| path.join("Revers"));
    #[cfg(target_os = "macos")]
    let root = absolute("HOME").map(|path| path.join("Library/Application Support/Revers"));
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let root = absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|path| path.join(".config")))
        .map(|path| path.join("revers"));
    Ok(root.context("No user configuration directory is available")?.join("settings.json"))
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    read_optional(path)?.with_context(|| format!("File not found: {}", revers_views::display_path(path)))
}

fn read_optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    read_optional_with(path, None, |reader| Ok(serde_json::from_reader(BufReader::new(reader))?))
}

pub(super) fn read_text(path: &Path) -> Result<String> {
    read_text_with_limit(path, None)
}

pub(super) fn read_text_with_limit(path: &Path, max_bytes: Option<u64>) -> Result<String> {
    read_optional_with(path, max_bytes, |reader| {
        let mut text = String::new();
        reader.read_to_string(&mut text)?;
        Ok(text)
    })?.with_context(|| format!("File not found: {}", revers_views::display_path(path)))
}

fn read_optional_with<T>(
    path: &Path, max_bytes: Option<u64>, parse: impl FnOnce(&mut dyn Read) -> Result<T>,
) -> Result<Option<T>> {
    let read = || -> Result<Option<T>> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(metadata.is_file(), "Expected an ordinary file");
        let mut file = File::open(path)?;
        let start = file.metadata()?;
        let len = start.len();
        let modified = start.modified()?;
        ensure!(start.is_file() && len == metadata.len() && modified == metadata.modified()?,
            "File changed before reading");
        if let Some(max_bytes) = max_bytes {
            ensure!(len <= max_bytes, "File exceeds the {max_bytes}-byte import limit");
        }

        let mut bounded = (&mut file).take(len);
        let value = parse(&mut bounded);
        let unread = bounded.limit();
        let end = file.metadata()?;
        let current = fs::symlink_metadata(path)?;
        ensure!(end.len() == len && end.modified()? == modified
            && current.is_file() && current.len() == len && current.modified()? == modified,
            "File changed while reading");
        let value = value?;
        ensure!(unread == 0, "File shortened while reading");
        Ok(Some(value))
    };
    read().with_context(|| revers_views::display_path(path))
}

pub(super) fn load(path: &Path) -> Result<Option<SettingsFile>> {
    let value: Option<SettingsFile> = read_optional(path)?;
    if let Some(value) = &value {
        value.validate().with_context(|| revers_views::display_path(path))?;
    }
    Ok(value)
}

pub(super) fn commit(path: &Path, expected: Option<&SettingsFile>, value: &SettingsFile) -> Result<()> {
    let write = || -> Result<()> {
        let parent = path.parent().context("Settings have no parent directory")?;
        fs::create_dir_all(parent)?;
        let lock = File::options().read(true).write(true).create(true).truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock().context("Cannot lock settings. Try again after the other Revers window finishes saving")?;
        ensure!(load(path)?.as_ref() == expected, "Settings changed on disk. Reload before saving");
        if expected == Some(value) {
            return Ok(());
        }
        let mut temp = NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, value)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        if expected.is_some() {
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        Ok(())
    };
    write().with_context(|| format!("Cannot save {}", revers_views::display_path(path)))
}
