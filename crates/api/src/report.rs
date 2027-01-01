use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::{Address, Space, Version};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub kind: String,
    pub at: Address,
    pub filter: String,
    pub count: usize,
    pub skip: usize,
}

impl Query {
    pub fn va(&self) -> Result<u64> {
        ensure!(self.at.space == Space::Virtual, "Select a virtual address first");
        Ok(self.at.offset)
    }

    pub fn matches(&self, name: &str) -> bool {
        self.filter.is_empty() || name.to_lowercase().contains(&self.filter.to_lowercase())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Answer {
    pub version: Version,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug_generation: Option<Uuid>,
    pub query: Query,
    pub report: Report,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    pub at: Option<Address>,
    pub target: Option<Address>,
    pub label: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fact: Option<RowFact>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RowFact {
    Edge { kind: String, site: Address, owners: Vec<Address>, block_end: Option<Address>, origin: Option<String> },
    Instruction { mnemonic: String, operands: String, bytes: Vec<u8>, operations: Vec<String> },
    Projection { value: u8, file_offset: Option<u64>, bit: Option<u8>, zero_from_projection: bool },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceLocation {
    pub path: PathBuf,
    pub line: u32,
}

impl Row {
    pub fn new(at: Option<Address>, label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { at, target: None, label: label.into(), detail: detail.into(), source: None, fact: None }
    }

    pub fn to(mut self, target: Option<Address>) -> Self {
        self.target = target;
        self
    }

    pub fn source(mut self, location: SourceLocation) -> Self {
        self.source = Some(location);
        self
    }

    pub fn fact(mut self, fact: RowFact) -> Self {
        self.fact = Some(fact);
        self
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub rows: Vec<Row>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_origins: Vec<TextOrigin>,
    pub next: Option<usize>,
    pub diagnostic: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hex_grid: Option<HexGrid>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HexGrid {
    pub rows: Vec<HexRow>,
    pub stop: HexStop,
    pub before: Option<HexRange>,
    pub after_gap: Option<Address>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HexRange {
    pub start: Address,
    pub last: Address,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HexRow {
    pub at: Address,
    pub cells: Vec<HexByte>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HexByte {
    pub value: u8,
    pub file_offset: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "at", rename_all = "snake_case")]
pub enum HexStop {
    More,
    FileEnd(Address),
    Unmapped(Address),
    Unbacked(Address),
    AddressLimit,
}

/// Byte offsets in the original UTF-8 report text, with an exclusive end.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TextOrigin {
    pub start: usize,
    pub end: usize,
    pub addresses: Vec<Address>,
}

impl Report {
    pub fn source_addresses(&self, selection: Range<usize>) -> Vec<Address> {
        if self.text.get(selection.clone()).is_none() {
            return Vec::new();
        }
        let start = selection.start;
        let end = selection.end;
        let mut addresses = BTreeSet::new();
        let first = self.text_origins.partition_point(|span| span.end <= start);
        for span in &self.text_origins[first..] {
            if (start == end && span.start > start) || (start < end && span.start >= end) {
                break;
            }
            if span.start < span.end && self.text.get(span.start..span.end).is_some() {
                addresses.extend(span.addresses.iter().copied().filter(|address| address.space == Space::Virtual));
            }
        }
        addresses.into_iter().collect()
    }

    pub fn page(query: &Query, rows: impl IntoIterator<Item = Row>) -> Self {
        let mut iter = rows.into_iter().skip(query.skip);
        let rows = iter.by_ref().take(query.count).collect();
        let next = iter.next().map(|_| query.skip + query.count);
        Self { rows, next, ..Self::default() }
    }
}
use std::collections::BTreeSet;
use std::ops::Range;

