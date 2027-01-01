use std::ops::Range;
use std::sync::Arc;

use analysis::Decoder;
use anyhow::{Result, ensure};
use contracts::{Analyzer, ImageInfo, Memory, MemoryError, Source};
use memory::{FileBytes, FileReader, ImageLoader};

use crate::{Edits, LoaderChoice, LoaderRegistry};

#[derive(Clone)]
pub struct Image {
    pub info: Arc<ImageInfo>,
    pub memory: Arc<dyn Memory>,
    pub edits: Edits,
    file: FileBytes,
    range: Range<u64>,
}

impl Image {
    pub(crate) fn load(
        name: &str, original: &Arc<Vec<u8>>, source: &Source, loaders: &LoaderRegistry, choice: Option<&LoaderChoice>,
        edits: Edits,
    ) -> Result<Self> {
        let range = choice.map(|choice| choice.image.file_range()).transpose()?.unwrap_or(0..original.len() as u64);
        for offset in [edits.patches.get_min(), edits.patches.get_max()].into_iter().flatten().map(|(offset, _)| offset) {
            ensure!(range.contains(offset), "Saved change outside the image at {offset:#x}");
        }
        let file = FileBytes::new(original.clone(), edits.patches.clone())?;
        let (info, memory) = match choice {
            Some(choice) => loaders.provider(choice)?.load(name, file.clone(), &choice.image)?,
            None => ImageLoader.load_file(name, file.clone(), source)?,
        };
        edits.validate(memory.as_ref())?;
        Ok(Self { info: Arc::new(info), memory, edits, file, range })
    }

    pub fn file(&self) -> &FileBytes {
        &self.file
    }

    pub fn file_range(&self) -> Range<u64> {
        self.range.clone()
    }

    pub fn object_reader(&self) -> Result<FileReader<'_>, MemoryError> {
        self.file.reader_in(self.file_range())
    }

    pub(crate) fn decoder(&self, name: &str, source: &Source) -> Result<Decoder> {
        let mut decoder = match source {
            Source::Container => Decoder::open_object_working(name, &self.object_reader()?, self.memory.clone())?,
            Source::Raw { .. } => Decoder::open_working(name, &self.file, source, self.memory.clone())?,
        };
        for (&address, note) in &self.edits.notes {
            if !note.name.is_empty() {
                decoder.rename(address, &note.name)?;
            }
        }
        Ok(decoder)
    }
}
