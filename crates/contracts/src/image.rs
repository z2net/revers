use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Memory, Result};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Container,
    Raw { language: String, base: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Import {
    pub library: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImageInfo {
    pub format: String,
    pub architecture: String,
    pub entry: Option<u64>,
    pub little_endian: bool,
    pub file_size: u64,
    pub imports: Vec<Import>,
    pub exports: Vec<(u64, String)>,
}

pub trait Loader {
    fn load(&self, name: &str, bytes: Arc<Vec<u8>>, source: &Source) -> Result<(ImageInfo, Arc<dyn Memory>)>;
}
