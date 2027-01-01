use anyhow::{Result, ensure};
use contracts::{Address, Memory};
use imbl::OrdMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Note {
    pub name: String,
    pub comment: String,
    pub type_name: String,
    pub bookmark: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edits {
    pub notes: OrdMap<u64, Note>,
    pub patches: OrdMap<u64, u8>,
}

impl Edits {
    pub(crate) fn validate(&self, memory: &dyn Memory) -> Result<()> {
        let mut names = HashSet::new();
        for (&address, note) in &self.notes {
            memory.read(Address::va(address), &mut [0])?;
            if !note.name.is_empty() {
                ensure!(note.name.trim() == note.name && !note.name.contains(char::is_control), "Invalid symbol name");
                ensure!(names.insert(&note.name), "Duplicate symbol: {}", note.name);
            }
        }
        Ok(())
    }
}
