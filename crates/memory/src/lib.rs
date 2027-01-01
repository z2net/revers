//! Read-only file and virtual address spaces.

mod file;
mod loader;
mod map;
mod projection;

pub use file::{FileBytes, FileReader};
pub use loader::ImageLoader;
pub use map::Map;
pub use projection::{BitOrder, Mapping, Observation, ProjectedMemory, ProjectionError, ProjectionRegion,
    ViewContents, ViewSource};
