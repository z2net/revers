use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use contracts::Source;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::{Edits, LoaderChoice};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub version: u32,
    pub digest: String,
    pub source: Source,
    pub edits: Edits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<LoaderChoice>,
}

pub struct Storage {
    path: PathBuf,
    baseline: Option<blake3::Hash>,
}

fn open_optional(path: &Path) -> io::Result<Option<File>> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn digest(reader: impl Read) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(reader)?;
    Ok(hasher.finalize())
}

impl Storage {
    pub fn open(binary: &Path) -> Result<(Self, Option<Record>)> {
        let mut name = binary.as_os_str().to_owned();
        name.push(".revers.json");
        let path = PathBuf::from(name);
        let bytes = open_optional(&path)?.map(|mut file| {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map(|_| bytes)
        }).transpose()?;
        let baseline = bytes.as_deref().map(blake3::hash);
        let record = bytes.as_deref().map(serde_json::from_slice).transpose()
            .with_context(|| format!("Invalid project {}", path.display()))?;
        Ok((Self { path, baseline }, record))
    }

    fn lock(&self) -> Result<File> {
        // The lock file is never replaced with the sidecar or removed after a save.
        let mut path = self.path.as_os_str().to_owned();
        path.push(".lock");
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
            .context("Cannot open the project save lock")?;
        match lock.try_lock() {
            Ok(()) => Ok(lock),
            Err(TryLockError::WouldBlock) => anyhow::bail!("Another instance is saving this analysis project. Retry."),
            Err(TryLockError::Error(error)) => Err(error).context("Cannot acquire the project save lock"),
        }
    }

    pub fn save(&mut self, binary: &Path, record: &Record) -> Result<()> {
        let parent = self.path.parent().context("Missing project directory")?;
        let mut file = NamedTempFile::new_in(parent)?;
        {
            let mut writer = BufWriter::new(file.as_file_mut());
            serde_json::to_writer_pretty(&mut writer, record)?;
            writer.flush()?;
        }
        file.as_file().sync_all()?;
        file.as_file_mut().rewind()?;
        let prepared = digest(file.as_file_mut())?;

        let _lock = self.lock()?;
        let original = digest(File::open(binary).context("Cannot open the source binary before saving")?)?;
        ensure!(original.to_hex().as_str() == record.digest, "Source binary changed on disk");
        let current = open_optional(&self.path)?.map(digest).transpose()?;
        if current != Some(prepared) {
            ensure!(self.baseline == current, "The saved project changed on disk. Reopen before saving.");
            let result = if current.is_some() {
                file.persist(&self.path)
            } else {
                file.persist_noclobber(&self.path)
            };
            if let Err(error) = result {
                if current.is_none() && error.error.kind() == io::ErrorKind::AlreadyExists {
                    anyhow::bail!("A saved project appeared on disk. Reopen before saving.");
                }
                return Err(error).context("Project publication was not confirmed. Retry to recheck the saved content.");
            }
        }
        #[cfg(unix)]
        File::open(parent).and_then(|directory| directory.sync_all())
            .context("Project directory synchronization was not confirmed. Retry to recheck the saved content.")?;
        self.baseline = Some(prepared);
        Ok(())
    }
}
