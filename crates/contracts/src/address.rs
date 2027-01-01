use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Space {
    File,
    Virtual,
    Other(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Address {
    pub space: Space,
    pub offset: u64,
}

impl Address {
    pub fn va(offset: u64) -> Self {
        Self { space: Space::Virtual, offset }
    }

    pub fn file(offset: u64) -> Self {
        Self { space: Space::File, offset }
    }

    pub fn advance(self, distance: u64) -> Result<Self, MemoryError> {
        let offset = self.offset.checked_add(distance).ok_or(MemoryError::Overflow)?;
        Ok(Self { offset, ..self })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub name: String,
    pub start: Address,
    pub size: u64,
    pub file_start: u64,
    pub file_size: u64,
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl Region {
    pub fn offset(&self, at: Address) -> Option<u64> {
        if at.space != self.start.space {
            return None;
        }
        at.offset.checked_sub(self.start.offset).filter(|&offset| offset < self.size)
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MemoryError {
    #[error("Address range overflow")]
    Overflow,
    #[error("No mapped byte at {0:?}")]
    Unmapped(Address),
    #[error("Address has no file backing: {0:?}")]
    Unbacked(Address),
    #[error("Invalid region: {0}")]
    InvalidRegion(String),
}

pub trait Memory: Send + Sync {
    fn regions(&self) -> &[Region];
    fn file_offset(&self, at: Address) -> Result<u64, MemoryError>;
    /// Either fill the entire output or leave it unchanged.
    fn read(&self, at: Address, output: &mut [u8]) -> Result<(), MemoryError>;
}
