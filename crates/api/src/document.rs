use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use project::{Project, Record};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Address, Answer, ByteSearchLayer, ByteSearchSnapshot, LoaderChoice, Note, OpenSelection, PdbAttachment,
    PdbRequest, ProjectionRequest, Query, Registry, Source, Space, symbols::DebugBinding};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub instance: Uuid,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Annotate(u64, Note),
    Patch(Address, Vec<u8>),
    Undo,
    Redo,
    Save,
}

pub struct Document {
    project: Project,
    instance: Uuid,
    receipts: HashMap<Uuid, (Version, Change, Version)>,
    debug: Option<DebugBinding>,
    debug_generation: Option<Uuid>,
}

impl Document {
    pub fn open(path: &Path, mode: Option<Source>) -> Result<Self> {
        Self::open_with(path, mode, None, &Registry::default())
    }

    pub fn open_with(
        path: &Path, mode: Option<Source>, selection: Option<OpenSelection>, registry: &Registry,
    ) -> Result<Self> {
        Ok(Self::from_project(Project::open_with(path, mode, selection, registry.loaders())?))
    }

    pub fn open_hex(path: &Path, registry: &Registry) -> Result<Self> {
        Ok(Self::from_project(Project::open_hex(path, registry.loaders())?))
    }

    fn from_project(project: Project) -> Self {
        Self { project, instance: Uuid::new_v4(), receipts: HashMap::new(), debug: None, debug_generation: None }
    }

    pub fn loader_choice(&self) -> Option<&LoaderChoice> {
        self.project.loader_choice()
    }

    pub fn is_file_only(&self) -> bool {
        self.project.is_file_only()
    }

    pub fn version(&self) -> Version {
        Version { instance: self.instance, revision: self.project.snapshot().revision() }
    }

    pub fn byte_search_snapshot(&self, space: Space, layer: ByteSearchLayer) -> ByteSearchSnapshot {
        let snapshot = self.project.snapshot();
        let version = Version { instance: self.instance, revision: snapshot.revision() };
        ByteSearchSnapshot { version, image: snapshot.value().clone(), space, layer }
    }

    pub fn path(&self) -> &Path {
        self.project.path()
    }

    pub fn entry(&self) -> Address {
        let image = self.project.snapshot();
        let image = image.value();
        let mut executable = image.memory.regions().iter().filter(|r| r.execute && r.file_size > 0);
        image.info.entry.map(Address::va)
            .filter(|&at| executable.clone().any(|r| r.offset(at).is_some_and(|offset| offset < r.file_size)))
            .or_else(|| executable.next().map(|r| r.start))
            .unwrap_or_else(|| Address::file(image.file_range().start))
    }

    pub fn file_start(&self) -> Address {
        Address::file(self.project.snapshot().value().file_range().start)
    }

    pub fn format_error(error: &anyhow::Error) -> bool {
        matches!(error.downcast_ref::<contracts::Error>(), Some(contracts::Error::Format(_)))
    }

    pub fn dirty(&self) -> bool {
        self.project.dirty()
    }

    pub fn original_digest(&self) -> &str {
        self.project.original_digest()
    }

    pub fn snapshot_fingerprint(&self) -> Result<String> {
        crate::export::fingerprint(&self.project.record(), self.debug.as_ref().map(|binding| binding.digest.as_str()))
    }

    pub fn debug_generation(&self) -> Option<Uuid> {
        self.debug_generation
    }

    pub fn export_snapshot(&self) -> crate::export::ExportSnapshot {
        let snapshot = self.project.snapshot();
        crate::export::ExportSnapshot::new(self, snapshot.value().clone(), self.project.record(),
            self.debug.as_ref().map(|binding| binding.path.clone()),
            self.debug.as_ref().map(|binding| binding.digest.clone()))
    }

    pub fn has_pdb(&self) -> bool {
        self.debug.is_some()
    }

    pub fn can_attach_pdb(&self) -> bool {
        self.project.snapshot().value().info.format == "Pe"
    }

    pub fn pdb_request(&self, path: PathBuf) -> Result<PdbRequest> {
        ensure!(self.can_attach_pdb(), "PDB attachment requires a PE document");
        Ok(PdbRequest { version: self.version(), generation: self.debug_generation,
            image: self.project.snapshot().value().clone(), path })
    }

    pub fn attach_pdb(&mut self, attachment: PdbAttachment) -> Result<()> {
        ensure!(self.version() == attachment.version && self.debug_generation == attachment.generation,
            "The binary or its debug selection changed while opening the PDB");
        self.debug = Some(attachment.binding);
        self.debug_generation = Some(Uuid::new_v4());
        Ok(())
    }

    pub fn detach_pdb(&mut self) {
        if self.debug.take().is_some() {
            self.debug_generation = Some(Uuid::new_v4());
        }
    }

    pub fn has_patches(&self) -> bool {
        !self.project.snapshot().value().edits.patches.is_empty()
    }

    pub fn contains_mapped(&self, at: Address) -> bool {
        self.project.snapshot().value().memory.read(at, &mut [0]).is_ok()
    }

    pub fn is_executable(&self, at: Address) -> bool {
        let snapshot = self.project.snapshot();
        snapshot.value().memory.regions().iter()
            .any(|region| region.execute && region.offset(at).is_some_and(|offset| offset < region.file_size))
    }

    pub fn working_bytes_for_patch(&self, at: Address, len: usize) -> Result<Vec<u8>> {
        ensure!(len != 0, "No bytes supplied");
        at.advance((len - 1) as u64)?;
        let snapshot = self.project.snapshot();
        let memory = &snapshot.value().memory;
        (0..len)
            .map(|index| {
                let offset = memory.file_offset(at.advance(index as u64)?)?;
                let mut byte = [0];
                memory.read(Address::file(offset), &mut byte)?;
                Ok(byte[0])
            })
            .collect()
    }

    pub fn validate_projection(&self, request: &ProjectionRequest) -> Result<()> {
        let snapshot = self.project.snapshot();
        let image = snapshot.value();
        memory::ProjectedMemory::new(image.memory.as_ref(), image.file(), request.source, request.regions.clone())?;
        Ok(())
    }

    pub fn note(&self, address: u64) -> Note {
        self.project.snapshot().value().edits.notes.get(&address).cloned().unwrap_or_default()
    }

    pub fn apply(&mut self, id: Uuid, base: Version, change: Change) -> Result<Version> {
        ensure!(base.instance == self.instance, "Different document instance");
        if let Some((original, request, result)) = self.receipts.get(&id) {
            ensure!(*original == base && *request == change, "Request ID reused with different input");
            return Ok(*result);
        }
        ensure!(self.version() == base, "Revision conflict. Reload before applying this edit.");
        match &change {
            Change::Annotate(address, note) => self.project.annotate(*address, note.clone())?,
            Change::Patch(address, bytes) => self.project.patch(*address, bytes)?,
            Change::Undo => self.project.undo()?,
            Change::Redo => self.project.redo()?,
            Change::Save => {
                self.project.save()?;
                base.revision
            }
        };
        let result = self.version();
        self.receipts.insert(id, (base, change, result));
        Ok(result)
    }

    pub fn read(&self, registry: &Registry, base: Version, query: Query) -> Result<Answer> {
        ensure!(self.version() == base, "Stale request");
        let report = registry.read_bound(&self.project, self.debug.as_ref(), &query)?;
        Ok(Answer { version: base, debug_generation: self.debug_generation, query, report })
    }

    pub fn job(&self, query: Query) -> Job {
        Job { version: self.version(), path: self.path().into(), record: self.project.record(), query,
            debug: self.debug.clone(), debug_generation: self.debug_generation, hex_grid: false }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Job {
    version: Version,
    path: PathBuf,
    record: Record,
    query: Query,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    debug: Option<DebugBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    debug_generation: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hex_grid: bool,
}

impl Job {
    pub fn with_hex_grid(mut self) -> Self {
        self.hex_grid = true;
        self
    }

    pub(crate) fn matches_answer(&self, answer: &Answer) -> bool {
        self.version == answer.version && self.debug_generation == answer.debug_generation && self.query == answer.query
    }

    pub fn run(self, registry: &Registry) -> Result<Answer> {
        let project = Project::restore_with(self.path, self.record, registry.loaders())?;
        let report = if self.hex_grid {
            registry.read_hex_grid(&project, &self.query)?
        } else {
            registry.read_bound(&project, self.debug.as_ref(), &self.query)?
        };
        Ok(Answer { version: self.version, debug_generation: self.debug_generation, query: self.query, report })
    }
}
