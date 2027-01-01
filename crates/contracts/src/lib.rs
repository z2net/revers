mod address;
mod analysis;
mod image;

pub use address::{Address, Memory, MemoryError, Region, Space};
pub use analysis::{Analyzer, Call, Flow, Instruction, Symbol};
pub use image::{ImageInfo, Import, Loader, Source};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Memory(#[from] MemoryError),
    #[error("Invalid image: {0}")]
    Format(String),
    #[error("Analysis failed: {0}")]
    Analysis(String),
}

pub type Result<T> = std::result::Result<T, Error>;
