mod file_bytes;
mod universal;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use contracts::{ImageInfo, Memory};
use memory::{FileBytes, ImageLoader};
use object::{Object, ObjectSegment};
use serde::{Deserialize, Serialize};

const PRIMARY: &str = "object";
pub(crate) const FILE_BYTES: &str = "file-bytes";
pub const LOADER_CONTRACT_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoaderImage {
    pub index: usize,
    pub architecture: String,
    pub offset: u64,
    pub size: u64,
    pub identity: String,
}

impl LoaderImage {
    pub fn file_range(&self) -> Result<Range<u64>> {
        Ok(self.offset..self.offset.checked_add(self.size).context("Image file range overflows")?)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoaderChoice {
    pub provider: String,
    pub version: u32,
    pub image: LoaderImage,
}

#[derive(Clone, Debug)]
pub struct OpenSelection {
    pub digest: String,
    pub choice: LoaderChoice,
}

#[derive(Debug)]
pub struct SelectionRequired {
    pub digest: String,
    pub choices: Vec<LoaderChoice>,
}

impl fmt::Display for SelectionRequired {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "Select an image explicitly ({} available)", self.choices.len())
    }
}

impl std::error::Error for SelectionRequired {}

/// A compiled-in provider for container images. File positions in its map are physical source offsets.
pub trait LoadProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn version(&self) -> u32;
    fn contract_version(&self) -> u32 { LOADER_CONTRACT_VERSION }
    fn requires(&self) -> &'static [&'static str] { &[] }
    fn candidates(&self, original: &[u8]) -> Result<Option<Vec<LoaderImage>>>;

    fn load(&self, _: &str, file: FileBytes, image: &LoaderImage) -> Result<(ImageInfo, Arc<dyn Memory>)> {
        Ok(ImageLoader.load_object_range(file, image.file_range()?)?)
    }
}

#[derive(Clone)]
pub struct LoaderRegistry(BTreeMap<&'static str, Arc<dyn LoadProvider>>);

impl Default for LoaderRegistry {
    fn default() -> Self {
        Self(BTreeMap::from([
            (PRIMARY, Arc::new(Primary) as Arc<dyn LoadProvider>),
            (FILE_BYTES, Arc::new(file_bytes::FileBytesProvider) as Arc<dyn LoadProvider>),
            (universal::NAME, Arc::new(universal::UniversalMachO) as Arc<dyn LoadProvider>),
        ]))
    }
}

impl LoaderRegistry {
    pub fn register(&mut self, provider: impl LoadProvider + 'static) -> Result<()> {
        let name = provider.name();
        ensure!(!name.is_empty() && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            && !self.0.contains_key(name), "Invalid or duplicate loader: {name}");
        ensure!(provider.version() != 0 && provider.contract_version() == LOADER_CONTRACT_VERSION,
            "Incompatible loader contract: {name}");
        for &dependency in provider.requires() {
            ensure!(self.0.contains_key(dependency), "Required loader missing: {dependency}");
        }
        self.0.insert(name, Arc::new(provider));
        Ok(())
    }

    pub(crate) fn require_choice_if_needed(&self, original: &[u8], digest: &str) -> Result<()> {
        let mut choices = Vec::new();
        for (&name, provider) in &self.0 {
            if name == FILE_BYTES {
                continue;
            }
            for image in candidate_images(provider.as_ref(), original)? {
                choices.push(LoaderChoice { provider: provider.name().into(), version: provider.version(), image });
            }
        }
        if choices.is_empty() || matches!(choices.as_slice(), [choice] if choice.provider == PRIMARY) {
            return Ok(());
        }
        Err(SelectionRequired { digest: digest.into(), choices }.into())
    }

    pub(crate) fn file_bytes_choice(len: usize) -> LoaderChoice {
        file_bytes::FileBytesProvider::choice(len)
    }

    pub(crate) fn verify(&self, original: &[u8], choice: &LoaderChoice) -> Result<()> {
        let provider = self.provider(choice)?;
        ensure!(candidate_images(provider, original)?.contains(&choice.image),
            "Selected image no longer matches the original source");
        Ok(())
    }

    pub(crate) fn provider(&self, choice: &LoaderChoice) -> Result<&dyn LoadProvider> {
        let registered = self.0.get(choice.provider.as_str())
            .with_context(|| format!("Loader is unavailable: {}", choice.provider))?;
        ensure!(registered.version() == choice.version, "Loader version is unavailable: {} v{}",
            choice.provider, choice.version);
        Ok(registered.as_ref())
    }
}

fn candidate_images(provider: &dyn LoadProvider, original: &[u8]) -> Result<Vec<LoaderImage>> {
    let Some(images) = provider.candidates(original)? else { return Ok(Vec::new()) };
    ensure!(!images.is_empty(), "Loader {} contains no images", provider.name());
    let mut indices = BTreeSet::new();
    for image in &images {
        ensure!(indices.insert(image.index) && image.size != 0 && image.file_range()?.end <= original.len() as u64,
            "Invalid image {} from loader {}", image.index, provider.name());
    }
    Ok(images)
}

struct Primary;

impl LoadProvider for Primary {
    fn name(&self) -> &'static str { PRIMARY }
    fn version(&self) -> u32 { 1 }

    fn candidates(&self, original: &[u8]) -> Result<Option<Vec<LoaderImage>>> {
        let Ok(file) = object::File::parse(original) else { return Ok(None) };
        if !file.segments().any(|segment| segment.size() > 0) {
            return Ok(None);
        }
        Ok(Some(vec![LoaderImage {
            index: 0, architecture: format!("{:?}", file.architecture()), offset: 0,
            size: original.len() as u64, identity: format!("{:?}", file.format()),
        }]))
    }
}
