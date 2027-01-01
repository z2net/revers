use std::collections::BTreeSet;
use std::ops::Range;

use contracts::{Address, Memory, MemoryError, Region, Space};
use serde::{Deserialize, Serialize};

use crate::FileBytes;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewSource {
    Original,
    #[default]
    Working,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BitOrder {
    LeastSignificantFirst,
    MostSignificantFirst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mapping {
    Overlay,
    Grouped { take: u64, stride: u64 },
    Bits(BitOrder),
}

impl Mapping {
    fn location(self, source: Address, offset: u64) -> Result<(Address, Option<u8>), MemoryError> {
        let (delta, bit) = match self {
            Self::Overlay => (offset, None),
            Self::Grouped { take, stride } if 0 < take && take <= stride => {
                let delta = (offset / take).checked_mul(stride).and_then(|base| base.checked_add(offset % take))
                    .ok_or(MemoryError::Overflow)?;
                (delta, None)
            }
            Self::Grouped { .. } => return Err(MemoryError::InvalidRegion("Expected 0 < take ≤ stride".into())),
            Self::Bits(order) => {
                let index = (offset % 8) as u8;
                let bit = if order == BitOrder::LeastSignificantFirst { index } else { 7 - index };
                (offset / 8, Some(bit))
            }
        };
        Ok((source.advance(delta)?, bit))
    }

    fn first_selected(self, base: u64, start: u64, end: u64) -> Option<u64> {
        match self {
            Self::Grouped { take, stride } => {
                let remainder = (start - base) % stride;
                if remainder < take { Some(start) } else { start.checked_add(stride - remainder).filter(|n| *n <= end) }
            }
            _ => Some(start),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewContents {
    Mapped { source: Address, mapping: Mapping },
    Uninitialized,
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionRegion {
    pub name: String,
    pub start: Address,
    pub size: u64,
    pub contents: ViewContents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observation {
    pub value: u8,
    pub address: Address,
    pub file_offset: Option<u64>,
    pub bit: Option<u8>,
    pub zero_from_projection: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProjectionError {
    #[error(transparent)]
    Memory(#[from] MemoryError),
    #[error("Projected byte at {0:?} is uninitialized")]
    Uninitialized(Address),
    #[error("Projected byte at {at:?} is unavailable: {reason}")]
    Unavailable { at: Address, reason: String },
}

impl From<ProjectionError> for MemoryError {
    fn from(error: ProjectionError) -> Self {
        match error {
            ProjectionError::Memory(error) => error,
            other => Self::InvalidRegion(other.to_string()),
        }
    }
}

struct Dependency {
    source: Address,
    end: Address,
    mapping: Mapping,
    candidates: Range<usize>,
}

/// Read-only, request-local projections. Base file storage is shared with the originating snapshot.
pub struct ProjectedMemory<'a> {
    base: &'a dyn Memory,
    file: FileBytes,
    source: ViewSource,
    descriptions: Vec<ProjectionRegion>,
    ends: Vec<Address>,
    spaces: BTreeSet<Space>,
    regions: Vec<Region>,
}

impl<'a> ProjectedMemory<'a> {
    pub fn new(base: &'a dyn Memory, file: &FileBytes, source: ViewSource, mut descriptions: Vec<ProjectionRegion>)
        -> Result<Self, MemoryError>
    {
        descriptions.sort_unstable_by_key(|region| region.start);
        let base_spaces: BTreeSet<_> = base.regions().iter().map(|region| region.start.space).collect();
        let mut spaces = BTreeSet::new();
        let mut ends = Vec::new();
        let mut regions = base.regions().to_vec();
        for region in &descriptions {
            if !matches!(region.start.space, Space::Other(_)) || base_spaces.contains(&region.start.space)
                || region.size == 0 || ends.last().is_some_and(|end| region.start <= *end)
            {
                return Err(MemoryError::InvalidRegion(format!("Invalid or overlapping projection {}", region.name)));
            }
            spaces.insert(region.start.space);
            ends.push(region.start.advance(region.size - 1)?);
            regions.push(Region {
                name: region.name.clone(), start: region.start, size: region.size, file_start: 0, file_size: 0,
                read: matches!(region.contents, ViewContents::Mapped { .. }), write: false, execute: false,
            });
        }
        let file = match source { ViewSource::Original => file.original(), ViewSource::Working => file.clone() };
        regions.sort_unstable_by_key(|region| region.start);
        let view = Self { base, file, source, descriptions, ends, spaces, regions };
        view.validate(&base_spaces)?;
        Ok(view)
    }

    pub fn description_at(&self, address: Address) -> Option<&ProjectionRegion> {
        let index = self.descriptions.partition_point(|region| region.start <= address).checked_sub(1)?;
        (self.descriptions[index].start.space == address.space && address <= self.ends[index])
            .then(|| &self.descriptions[index])
    }

    fn validate(&self, base_spaces: &BTreeSet<Space>) -> Result<(), MemoryError> {
        let mut dependencies = Vec::with_capacity(self.descriptions.len());
        for region in &self.descriptions {
            let ViewContents::Mapped { source, mapping } = region.contents else {
                dependencies.push(None);
                continue;
            };
            let (end, _) = mapping.location(source, region.size - 1)?;
            if !matches!(source.space, Space::Other(_)) || base_spaces.contains(&source.space) {
                dependencies.push(None);
                continue;
            }
            let first = self.ends.partition_point(|last| *last < source);
            let last = self.descriptions.partition_point(|region| region.start <= end);
            let candidates = first..last;
            let mut cursor = Some(source.offset);
            for parent in candidates.clone() {
                let start = self.descriptions[parent].start.offset;
                if let Some(cursor) = cursor && cursor < start
                    && let Some(missing) = mapping.first_selected(source.offset, cursor, start - 1)
                {
                    return Err(MemoryError::InvalidRegion(format!("Missing parent at {:?}",
                        Address { offset: missing, ..source })));
                }
                cursor = self.ends[parent].offset.checked_add(1).filter(|next| *next <= end.offset);
            }
            if let Some(cursor) = cursor
                && let Some(missing) = mapping.first_selected(source.offset, cursor, end.offset)
            {
                return Err(MemoryError::InvalidRegion(format!("Missing parent at {:?}",
                    Address { offset: missing, ..source })));
            }
            dependencies.push(Some(Dependency { source, end, mapping, candidates }));
        }
        // Keep only ranges of candidate edges. Even a dense graph needs memory proportional to its descriptions.
        let mut marks = vec![0_u8; dependencies.len()];
        let mut stack = Vec::new();
        for root in 0..dependencies.len() {
            if marks[root] != 0 { continue; }
            marks[root] = 1;
            stack.push((root, 0));
            while let Some((index, cursor)) = stack.last_mut() {
                let parent = dependencies[*index].as_ref().and_then(|edge| {
                    let start = edge.candidates.start.max(*cursor);
                    (start..edge.candidates.end).find(|&parent| {
                        let start = self.descriptions[parent].start.offset.max(edge.source.offset);
                        let end = self.ends[parent].offset.min(edge.end.offset);
                        start <= end && edge.mapping.first_selected(edge.source.offset, start, end).is_some()
                    })
                });
                if let Some(parent) = parent {
                    *cursor = parent + 1;
                    match marks[parent] {
                        0 => {
                            marks[parent] = 1;
                            stack.push((parent, 0));
                        }
                        1 => return Err(MemoryError::InvalidRegion(format!("Projection cycle at {}",
                            self.descriptions[parent].name))),
                        _ => {}
                    }
                } else {
                    marks[*index] = 2;
                    stack.pop();
                }
            }
        }
        Ok(())
    }

    pub fn inspect(&self, mut address: Address) -> Result<Observation, ProjectionError> {
        let mut bit = None;
        let mut zero_from_projection = false;
        while let Some(region) = self.description_at(address) {
            match &region.contents {
                ViewContents::Mapped { source, mapping } => {
                    let (next, projected_bit) = mapping.location(*source, address.offset - region.start.offset)?;
                    if let Some(projected_bit) = projected_bit {
                        zero_from_projection |= bit.is_some_and(|previous| previous != 0);
                        bit = Some(projected_bit);
                    }
                    address = next;
                }
                ViewContents::Uninitialized => return Err(ProjectionError::Uninitialized(address)),
                ViewContents::Unavailable(reason) => {
                    return Err(ProjectionError::Unavailable { at: address, reason: reason.clone() });
                }
            }
        }
        if self.spaces.contains(&address.space) {
            return Err(MemoryError::Unmapped(address).into());
        }
        let mut bytes = [0];
        let file_offset = match self.base.file_offset(address) {
            Ok(offset) => {
                let index = usize::try_from(offset).ok().filter(|index| *index < self.file.len())
                    .ok_or(MemoryError::Unmapped(address))?;
                self.file.copy_at(index, &mut bytes);
                Some(offset)
            }
            Err(MemoryError::Unbacked(_)) => {
                self.base.read(address, &mut bytes)?;
                None
            }
            Err(error) => return Err(error.into()),
        };
        let value = if zero_from_projection { 0 } else { bit.map_or(bytes[0], |bit| (bytes[0] >> bit) & 1) };
        Ok(Observation { value, address, file_offset, bit, zero_from_projection })
    }
}

impl Memory for ProjectedMemory<'_> {
    fn regions(&self) -> &[Region] {
        &self.regions
    }

    fn file_offset(&self, at: Address) -> Result<u64, MemoryError> {
        if self.spaces.contains(&at.space) {
            self.description_at(at).ok_or(MemoryError::Unmapped(at))?;
            return Err(MemoryError::Unbacked(at));
        }
        self.base.file_offset(at)
    }

    fn read(&self, at: Address, output: &mut [u8]) -> Result<(), MemoryError> {
        if self.source == ViewSource::Working && !self.spaces.contains(&at.space) {
            return self.base.read(at, output);
        }
        let mut bytes = Vec::with_capacity(output.len());
        for index in 0..output.len() {
            bytes.push(self.inspect(at.advance(index as u64)?)?.value);
        }
        output.copy_from_slice(&bytes);
        Ok(())
    }
}
