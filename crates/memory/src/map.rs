use std::ops::Range;
use std::sync::Arc;

use contracts::{Address, Memory, MemoryError, Region, Space};

use crate::FileBytes;

pub struct Map {
    bytes: FileBytes,
    file: Region,
    regions: Vec<Region>,
}

impl Map {
    pub fn new(bytes: Arc<Vec<u8>>, regions: Vec<Region>) -> Result<Self, MemoryError> {
        Self::from_file(FileBytes::from_original(bytes), regions)
    }

    pub fn from_file(bytes: FileBytes, regions: Vec<Region>) -> Result<Self, MemoryError> {
        let range = 0..bytes.len() as u64;
        Self::from_file_range(bytes, range, regions)
    }

    pub fn from_file_range(
        bytes: FileBytes, range: Range<u64>, mut regions: Vec<Region>,
    ) -> Result<Self, MemoryError> {
        if range.start > range.end || range.end > bytes.len() as u64 {
            return Err(MemoryError::InvalidRegion("file".into()));
        }
        let size = range.end - range.start;
        let file = Region {
            name: "file".into(), start: Address::file(range.start), size, file_start: range.start, file_size: size,
            read: true, write: false, execute: false,
        };
        regions.sort_unstable_by_key(|r| r.start);
        let mut previous_end = None;
        for region in &regions {
            let backing_end = region.file_start.checked_add(region.file_size).ok_or(MemoryError::Overflow)?;
            if region.start.space == Space::File || region.size == 0 || region.file_size > region.size
                || region.file_start < range.start || backing_end > range.end
                || previous_end.is_some_and(|last| region.start <= last)
            {
                return Err(MemoryError::InvalidRegion(region.name.clone()));
            }
            previous_end = Some(region.start.advance(region.size - 1)?);
        }
        Ok(Self { bytes, file, regions })
    }

    fn locate(&self, at: Address) -> Result<(&Region, u64), MemoryError> {
        let region = if at.space == Space::File {
            &self.file
        } else {
            let index = self.regions.partition_point(|r| r.start <= at);
            self.regions[..index].last().ok_or(MemoryError::Unmapped(at))?
        };
        let offset = region.offset(at).ok_or(MemoryError::Unmapped(at))?;
        Ok((region, offset))
    }

    fn visit(
        &self, start: Address, len: usize, mut part: impl FnMut(usize, usize, usize, usize),
    ) -> Result<(), MemoryError> {
        let mut done = 0;
        while done < len {
            let at = start.advance(done as u64)?;
            let (region, offset) = self.locate(at)?;
            let count = (region.size - offset).min((len - done) as u64);
            let backed = region.file_size.saturating_sub(offset).min(count);
            let pos = (region.file_start + offset.min(region.file_size)) as usize;
            part(done, count as usize, pos, backed as usize);
            done += count as usize;
        }
        Ok(())
    }
}

impl Memory for Map {
    fn regions(&self) -> &[Region] {
        &self.regions
    }

    fn file_offset(&self, at: Address) -> Result<u64, MemoryError> {
        let (region, offset) = self.locate(at)?;
        if offset >= region.file_size {
            return Err(MemoryError::Unbacked(at));
        }
        Ok(region.file_start + offset)
    }

    fn read(&self, at: Address, output: &mut [u8]) -> Result<(), MemoryError> {
        self.visit(at, output.len(), |_, _, _, _| {})?;
        self.visit(at, output.len(), |start, count, pos, backed| {
            self.bytes.copy_at(pos, &mut output[start..start + backed]);
            output[start + backed..start + count].fill(0);
        })
    }
}
