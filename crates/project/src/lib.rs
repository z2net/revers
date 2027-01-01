mod edits;
mod image;
mod providers;
mod storage;

pub use edits::{Edits, Note};
pub use image::Image;
pub use providers::{LOADER_CONTRACT_VERSION, LoadProvider, LoaderChoice, LoaderImage, LoaderRegistry, OpenSelection,
    SelectionRequired};
pub use storage::Record;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use analysis::Decoder;
use anyhow::{Context, Result, ensure};
use contracts::{Address, Source, Space};
use transactions::{Snapshot, Store};

use storage::Storage;

pub struct Project {
    path: PathBuf,
    original: Arc<Vec<u8>>,
    digest: String,
    source: Source,
    choice: Option<LoaderChoice>,
    loaders: LoaderRegistry,
    history: Store<Image>,
    saved: Edits,
    storage: Option<Storage>,
}

impl Project {
    pub fn open(path: &Path, requested: Option<Source>) -> Result<Self> {
        Self::open_with(path, requested, None, &LoaderRegistry::default())
    }

    pub fn open_with(
        path: &Path, requested: Option<Source>, selection: Option<OpenSelection>, loaders: &LoaderRegistry,
    ) -> Result<Self> {
        Self::open_path(path, requested, selection, loaders, false)
    }

    pub fn open_hex(path: &Path, loaders: &LoaderRegistry) -> Result<Self> {
        Self::open_path(path, None, None, loaders, true)
    }

    fn open_path(
        path: &Path, requested: Option<Source>, selection: Option<OpenSelection>, loaders: &LoaderRegistry,
        allow_file_bytes: bool,
    ) -> Result<Self> {
        let path = path.canonicalize()?;
        if allow_file_bytes {
            ensure!(path.metadata()?.is_file(), "Open in Hex requires a regular file");
        }
        let (storage, record) = Storage::open(&path)?;
        if let (Some(mode), Some(saved)) = (&requested, &record) {
            ensure!(*mode == saved.source, "Saved project uses a different input mode");
        }
        let mut project = Self::load(path, requested, selection, record, loaders, allow_file_bytes)?;
        project.storage = Some(storage);
        Ok(project)
    }

    /// Recreate an immutable analysis input without consulting a newer sidecar on disk.
    pub fn restore(path: PathBuf, record: Record) -> Result<Self> {
        Self::restore_with(path, record, &LoaderRegistry::default())
    }

    pub fn restore_with(path: PathBuf, record: Record, loaders: &LoaderRegistry) -> Result<Self> {
        Self::load(path, None, None, Some(record), loaders, false)
    }

    fn load(
        path: PathBuf, requested: Option<Source>, selection: Option<OpenSelection>, record: Option<Record>,
        loaders: &LoaderRegistry, allow_file_bytes: bool,
    ) -> Result<Self> {
        let original = Arc::new(fs::read(&path).with_context(|| format!("Cannot read {}", path.display()))?);
        let digest = blake3::hash(&original).to_hex().to_string();
        if let Some(selected) = &selection {
            ensure!(selected.digest == digest, "The source binary changed after images were listed");
        }
        let allow_file_bytes = allow_file_bytes && record.is_none() && requested.is_none() && selection.is_none()
            && !original.is_empty();
        let (source, mut choice, saved) = match record {
            Some(record) => {
                ensure!(matches!((record.version, &record.loader), (1, None) | (2, Some(_))),
                    "Unsupported project version or loader record for version {}", record.version);
                ensure!(record.digest == digest, "The saved project refers to different binary content");
                if let Some(selected) = selection {
                    ensure!(record.loader.as_ref() == Some(&selected.choice), "Saved project uses a different image");
                }
                (record.source, record.loader, record.edits)
            }
            None => {
                let source = requested.unwrap_or_default();
                if source == Source::Container && selection.is_none() {
                    loaders.require_choice_if_needed(&original, &digest)?;
                }
                (source, selection.map(|selected| selected.choice), Edits::default())
            }
        };
        if let Some(choice) = &choice {
            ensure!(source == Source::Container, "Loader selection requires container mode");
            loaders.verify(&original, choice)?;
        }
        let name = path.to_string_lossy();
        let image = match Image::load(&name, &original, &source, loaders, choice.as_ref(), saved.clone()) {
            Err(error) if allow_file_bytes
                && matches!(error.downcast_ref::<contracts::Error>(), Some(contracts::Error::Format(_))) =>
            {
                let selected = LoaderRegistry::file_bytes_choice(original.len());
                let image = Image::load(&name, &original, &source, loaders, Some(&selected), saved.clone())?;
                choice = Some(selected);
                image
            }
            result => result?,
        };
        Ok(Self { path, original, digest, source, choice, loaders: loaders.clone(), history: Store::new(image),
            saved, storage: None })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn original(&self) -> &[u8] {
        &self.original
    }

    pub fn original_digest(&self) -> &str {
        &self.digest
    }

    pub fn loader_choice(&self) -> Option<&LoaderChoice> {
        self.choice.as_ref()
    }

    pub fn is_file_only(&self) -> bool {
        self.choice.as_ref().is_some_and(|choice| choice.provider == providers::FILE_BYTES)
    }

    pub fn snapshot(&self) -> Snapshot<Image> {
        self.history.snapshot()
    }

    pub fn record(&self) -> Record {
        Record {
            version: if self.choice.is_some() { 2 } else { 1 },
            digest: self.digest.clone(), source: self.source.clone(),
            edits: self.snapshot().value().edits.clone(), loader: self.choice.clone(),
        }
    }

    pub fn snapshot_fingerprint(&self) -> Result<String> {
        let mut hasher = blake3::Hasher::new();
        serde_json::to_writer(&mut hasher, &self.record())?;
        Ok(hasher.finalize().to_hex().to_string())
    }

    pub fn decoder(&self) -> Result<Decoder> {
        ensure!(!self.is_file_only(), "File bytes have no processor language for analysis");
        self.snapshot().value().decoder(&self.path.to_string_lossy(), &self.source)
    }

    pub fn dirty(&self) -> bool {
        self.snapshot().value().edits != self.saved
    }

    pub fn annotate(&mut self, address: u64, note: Note) -> Result<u64> {
        let before = self.snapshot();
        let mut draft = before.edit();
        let image = draft.value_mut();
        image.memory.read(Address::va(address), &mut [0])?;
        if note == Note::default() {
            image.edits.notes.remove(&address);
        } else {
            image.edits.notes.insert(address, note);
        }
        image.edits.validate(image.memory.as_ref())?;
        if image.edits == before.value().edits {
            return Ok(before.revision());
        }
        Ok(self.history.commit(draft)?.revision())
    }

    pub fn patch(&mut self, start: Address, replacement: &[u8]) -> Result<u64> {
        ensure!(!replacement.is_empty(), "No bytes supplied");
        let before = self.snapshot();
        let mut edits = before.value().edits.clone();
        let mut assigned = BTreeMap::new();
        for (index, &byte) in replacement.iter().enumerate() {
            let offset = before.value().memory.file_offset(start.advance(index as u64)?)?;
            ensure!(before.value().file_range().contains(&offset), "Change outside the image at {offset:#x}");
            if start.space == Space::Virtual && let Some(previous) = assigned.insert(offset, byte) {
                ensure!(previous == byte, "Conflicting replacements for file byte at {offset:#x}");
            }
            if self.original[offset as usize] == byte {
                edits.patches.remove(&offset);
            } else {
                edits.patches.insert(offset, byte);
            }
        }
        if edits.patches == before.value().edits.patches {
            return Ok(before.revision());
        }
        let mut draft = before.edit();
        *draft.value_mut() = Image::load(&self.path.to_string_lossy(), &self.original, &self.source, &self.loaders,
            self.choice.as_ref(), edits)?;
        Ok(self.history.commit(draft)?.revision())
    }

    pub fn undo(&mut self) -> Result<u64> {
        Ok(self.history.undo()?.context("Nothing to undo")?.revision())
    }

    pub fn redo(&mut self) -> Result<u64> {
        Ok(self.history.redo()?.context("Nothing to redo")?.revision())
    }

    pub fn save(&mut self) -> Result<()> {
        let record = self.record();
        let storage = self.storage.as_mut().context("This analysis snapshot is read-only")?;
        storage.save(&self.path, &record)?;
        self.saved = record.edits;
        Ok(())
    }
}
