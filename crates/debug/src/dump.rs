use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;

use crate::{DumpChunk, DumpId};

pub struct DumpFile {
    id: DumpId,
    destination: PathBuf,
    temporary: NamedTempFile,
    written: u64,
}

pub struct PreparedDump(DumpFile);

impl DumpFile {
    pub fn create(id: DumpId, destination: PathBuf) -> Result<Self> {
        ensure!(destination.is_absolute(), "Choose an absolute path for the memory dump");
        let name = destination.file_name().context("Choose a filename for the memory dump")?;
        let parent = dunce::canonicalize(destination.parent().context("No memory dump directory")?)
            .context("Cannot open the memory dump directory")?;
        let destination = parent.join(name);
        match destination.symlink_metadata() {
            Ok(_) => anyhow::bail!("The memory dump path already exists"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Cannot inspect the memory dump destination"),
        }
        let temporary = NamedTempFile::new_in(&parent).context("Cannot create the temporary memory dump")?;
        Ok(Self { id, destination, temporary, written: 0 })
    }

    pub fn write(&mut self, chunk: DumpChunk) -> Result<()> {
        ensure!(chunk.id == self.id && chunk.file_offset == self.written, "The memory dump block is out of order");
        self.temporary.write_all(&chunk.bytes).context("Cannot write the memory dump")?;
        self.written += chunk.bytes.len() as u64;
        Ok(())
    }

    pub fn prepare(self, length: u64) -> Result<PreparedDump> {
        let file = self.temporary.as_file();
        ensure!(self.written == length && file.metadata()?.len() == length, "The memory dump file is incomplete");
        file.sync_all().context("Cannot sync the memory dump")?;
        Ok(PreparedDump(self))
    }
}

impl PreparedDump {
    pub(crate) fn matches(&self, id: DumpId, length: u64) -> bool {
        self.0.id == id && self.0.written == length
    }

    pub(crate) fn publish(self) -> Result<PathBuf> {
        let DumpFile { temporary, destination, .. } = self.0;
        temporary.persist_noclobber(&destination).context("Cannot save the memory dump at the chosen path")?;
        Ok(destination)
    }
}
