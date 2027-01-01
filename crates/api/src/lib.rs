mod byte_search;
mod catalog;
mod document;
pub mod export;
mod graph;
mod listing;
mod projection;
mod providers;
mod report;
mod symbols;
mod worker;

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use project::{LoaderRegistry, Project};

pub use analysis::{RawCompiler, RawLanguage, embedded_languages};
pub use byte_search::{ByteSearchDirection, ByteSearchHit, ByteSearchSnapshot};
pub use contracts::{Address, Source, Space};
pub use document::{Change, Document, Job, Version};
pub use project::Note;
pub use projection::{BitOrder, Mapping, PROJECTION_REPORT, ProjectionRegion, ProjectionRequest, ViewContents,
    ViewSource};
pub use projection::ViewSource as ByteSearchLayer;
pub use revers_scan::BytePattern;
pub use providers::{LOADER_CONTRACT_VERSION, LoadProvider, LoaderChoice, LoaderImage, OpenSelection, SelectionRequired};
pub use report::{Answer, HexByte, HexGrid, HexRange, HexRow, HexStop, Query, Report, Row, RowFact,
    SourceLocation, TextOrigin};
pub use symbols::{PdbAttachment, PdbRequest};
pub use worker::WorkerProcess;

pub type Handler = fn(&Project, &Query) -> Result<Report>;
type DebugHandler = fn(&Project, Option<&symbols::DebugBinding>, &Query) -> Result<Report>;
pub const HEX_ROW_BYTES: usize = 16;

enum Registered {
    Standard(Handler),
    Debug(DebugHandler),
}

#[derive(Default)]
pub struct Registry(BTreeMap<&'static str, Registered>, LoaderRegistry);

impl Registry {
    pub fn standard() -> Self {
        let mut registry = Self::default();
        for name in ["overview", "regions", "imports", "exports", "notes", "changes"] {
            registry.0.insert(name, Registered::Standard(catalog::metadata));
        }
        for name in ["hex", "original", "strings", "find", "find_hex"] {
            registry.0.insert(name, Registered::Standard(catalog::bytes));
        }
        for name in ["listing", "pcode", "effects", "decompile", "functions", "symbols", "discover"] {
            registry.0.insert(name, Registered::Standard(listing::analyze));
        }
        for name in ["file_symbols", "sections", "relocations"] {
            registry.0.insert(name, Registered::Standard(symbols::file_facts));
        }
        for name in ["debug_symbols", "types", "source_lines"] {
            registry.0.insert(name, Registered::Debug(symbols::debug_facts));
        }
        registry.0.insert("calls", Registered::Standard(graph::calls));
        registry.0.insert("xrefs", Registered::Standard(graph::calls));
        registry.0.insert("blocks", Registered::Standard(graph::blocks));
        registry.0.insert(PROJECTION_REPORT, Registered::Standard(projection::report));
        registry
    }

    pub fn register(&mut self, name: &'static str, requires: &[&str], handler: Handler) -> Result<()> {
        ensure!(!name.is_empty() && !self.0.contains_key(name), "Invalid or duplicate report: {name}");
        for &dependency in requires {
            ensure!(self.0.contains_key(dependency), "Required report missing: {dependency}");
        }
        self.0.insert(name, Registered::Standard(handler));
        Ok(())
    }

    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.keys().copied()
    }

    pub fn register_loader(&mut self, provider: impl LoadProvider + 'static) -> Result<()> {
        self.1.register(provider)
    }

    pub(crate) fn loaders(&self) -> &LoaderRegistry {
        &self.1
    }

    pub fn read(&self, project: &Project, query: &Query) -> Result<Report> {
        self.read_bound(project, None, query)
    }

    pub(crate) fn read_bound(&self, project: &Project, debug: Option<&symbols::DebugBinding>, query: &Query) -> Result<Report> {
        let handler = self.0.get(query.kind.as_str()).context("Unknown report")?;
        Self::validate_page(query)?;
        match handler {
            Registered::Standard(handler) => handler(project, query),
            Registered::Debug(handler) => handler(project, debug, query),
        }
    }

    pub(crate) fn read_hex_grid(&self, project: &Project, query: &Query) -> Result<Report> {
        ensure!(matches!(query.kind.as_str(), "hex" | "original") && self.0.contains_key(query.kind.as_str()),
            "The byte grid requires a registered byte report");
        Self::validate_page(query)?;
        catalog::hex_grid(project, query)
    }

    fn validate_page(query: &Query) -> Result<()> {
        ensure!(query.count > 0, "The page must contain at least one row");
        query.skip.checked_add(query.count).context("Page range overflow")?;
        Ok(())
    }
}

pub fn parse_number(text: &str) -> Result<u64> {
    let text = text.trim();
    let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
    Ok(u64::from_str_radix(digits, 16).context("Expected a hexadecimal address")?)
}

pub fn parse_bytes(text: &str) -> Result<Vec<u8>> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    ensure!(!digits.is_empty() && digits.len().is_multiple_of(2) && digits.is_ascii(), "Expected hex byte pairs");
    (0..digits.len()).step_by(2).map(|i| Ok(u8::from_str_radix(&digits[i..i + 2], 16)?)).collect()
}
