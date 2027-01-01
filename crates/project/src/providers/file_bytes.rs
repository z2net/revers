use std::sync::Arc;

use anyhow::Result;
use contracts::{ImageInfo, Memory};
use memory::{FileBytes, Map};

use super::{FILE_BYTES, LoadProvider, LoaderChoice, LoaderImage};

pub(super) struct FileBytesProvider;

impl FileBytesProvider {
    pub(super) fn choice(len: usize) -> LoaderChoice {
        let provider = Self;
        LoaderChoice { provider: FILE_BYTES.into(), version: provider.version(), image: Self::image(len) }
    }

    fn image(len: usize) -> LoaderImage {
        LoaderImage {
            index: 0, architecture: "Not applicable".into(), offset: 0, size: len as u64, identity: FILE_BYTES.into(),
        }
    }
}

impl LoadProvider for FileBytesProvider {
    fn name(&self) -> &'static str { FILE_BYTES }
    fn version(&self) -> u32 { 1 }

    fn candidates(&self, original: &[u8]) -> Result<Option<Vec<LoaderImage>>> {
        Ok((!original.is_empty()).then(|| vec![Self::image(original.len())]))
    }

    fn load(&self, _: &str, file: FileBytes, image: &LoaderImage) -> Result<(ImageInfo, Arc<dyn Memory>)> {
        let info = ImageInfo {
            format: "Bytes".into(), architecture: image.architecture.clone(), entry: None, little_endian: false,
            file_size: image.size, imports: Vec::new(), exports: Vec::new(),
        };
        Ok((info, Arc::new(Map::from_file(file, Vec::new())?)))
    }
}
