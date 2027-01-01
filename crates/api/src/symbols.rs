use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use project::{Image, Project};
use revers_symbols::{DebugQuery, Native, SymbolFact};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Address, Query, Report, Row, Source, SourceLocation, Space, Version, catalog::hex_bytes};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct DebugBinding {
    pub(crate) path: PathBuf,
    pub(crate) digest: String,
}

impl DebugBinding {
    fn read(&self) -> Result<Vec<u8>> {
        let bytes = fs::read(&self.path).context("Cannot read the selected PDB")?;
        ensure!(blake3::hash(&bytes).to_hex().as_str() == self.digest, "Selected PDB changed. Select it again.");
        Ok(bytes)
    }
}

pub struct PdbRequest {
    pub(crate) version: Version,
    pub(crate) generation: Option<Uuid>,
    pub(crate) image: Image,
    pub(crate) path: PathBuf,
}

pub struct PdbAttachment {
    pub(crate) version: Version,
    pub(crate) generation: Option<Uuid>,
    pub(crate) binding: DebugBinding,
}

impl PdbRequest {
    pub fn run(self) -> Result<PdbAttachment> {
        let path = self.path.canonicalize().context("Cannot locate the selected PDB")?;
        let bytes = fs::read(&path).context("Cannot read the selected PDB")?;
        let reader = self.image.object_reader()?;
        Native::parse(&reader, self.image.file_range())?.verify_pdb(&bytes)?;
        let binding = DebugBinding { path, digest: blake3::hash(&bytes).to_hex().to_string() };
        Ok(PdbAttachment { version: self.version, generation: self.generation, binding })
    }
}

pub(crate) fn file_facts(project: &Project, q: &Query) -> Result<Report> {
    if project.is_file_only() {
        return Ok(unavailable("File tables are unavailable for file bytes"));
    }
    if matches!(project.record().source, Source::Raw { .. }) {
        return Ok(unavailable("File tables are unavailable in raw mode"));
    }
    let snapshot = project.snapshot();
    let image = snapshot.value();
    let reader = image.object_reader()?;
    let native = Native::parse(&reader, image.file_range())?;
    let report = match q.kind.as_str() {
        "file_symbols" => symbol_report(q, image, native.symbols()),
        "sections" => Report::page(q, native.section_headers()
            .filter(|section| q.matches(&section.name) || q.matches(&section.kind)).map(|section| {
                let backing = section.backing.as_ref().map(|range| Address::file(range.start));
                let at = section.address.map(Address::va);
                let bytes = section.backing.map_or("no file backing".into(), |range| {
                    format!("File:{:#x}..{:#x}", range.start, range.end)
                });
                Row::new(at.or(backing), section.name, format!("#{} · {} · {:#x} bytes · {bytes}", section.index,
                    section.kind, section.size)).to(at.and(backing))
            })),
        "relocations" => Report::page(q, native.relocations()
            .filter(|relocation| q.matches(&relocation.target) || q.matches(&relocation.section)
                || q.matches(&relocation.kind)).map(|relocation| {
                let bytes = relocation.bytes.as_ref().map_or_else(|| "Unavailable".into(), |bytes| hex_bytes(bytes));
                let width = if relocation.bits == 0 { "width unavailable".into() } else { format!("{} bits", relocation.bits) };
                let file = relocation.file.map_or("No file backing".into(), |offset| format!("File:{offset:#x}"));
                let value = relocation.value.map_or("Unavailable".into(), |value| format!("{value:#x}"));
                let addend = if relocation.implicit_addend { "implicit" } else { "explicit" };
                Row::new(Some(relocation.at), relocation.target, format!(
                    "{} · {} · {} · {width} · {addend} addend {} · {file} · Bytes {bytes} · Value {value}",
                    relocation.section, relocation.kind, relocation.encoding, relocation.addend,
                )).to(relocation.target_address.map(Address::va))
            })),
        _ => anyhow::bail!("Unknown file facts report"),
    };
    Ok(report)
}

pub(crate) fn debug_facts(project: &Project, binding: Option<&DebugBinding>, q: &Query) -> Result<Report> {
    if project.is_file_only() {
        return Ok(unavailable("Debug tables are unavailable for file bytes"));
    }
    if matches!(project.record().source, Source::Raw { .. }) {
        return Ok(unavailable("Debug tables are unavailable in raw mode"));
    }
    let snapshot = project.snapshot();
    let image = snapshot.value();
    let reader = image.object_reader()?;
    let native = Native::parse(&reader, image.file_range())?;
    let kind = match q.kind.as_str() {
        "debug_symbols" => DebugQuery::Symbols,
        "types" => DebugQuery::Types,
        "source_lines" => DebugQuery::Lines,
        _ => anyhow::bail!("Unknown debug facts report"),
    };
    let (facts, origin) = if let Some(binding) = binding {
        (native.pdb(&binding.read()?, kind)?, "PDB")
    } else {
        let Some(facts) = native.dwarf(kind)? else {
            return Ok(unavailable("No embedded DWARF. Select a matching local PDB for a PE image."));
        };
        (facts, "DWARF")
    };
    let page = match kind {
        DebugQuery::Symbols => symbol_report(q, image, facts.symbols),
        DebugQuery::Types => Report::page(q, facts.types.into_iter().filter(|ty| {
            q.matches(&ty.name) || q.matches(&ty.id) || q.matches(&ty.scope)
                || ty.original.as_ref().is_some_and(|name| q.matches(name))
        }).map(|ty| {
            let size = ty.size.map_or("size unavailable".into(), |size| format!("{size:#x} bytes"));
            let references = ty.references.iter().map(|r| format!("{} → {}", r.name, r.target)).collect::<Vec<_>>();
            let name = if ty.name.is_empty() { ty.kind.clone() } else { ty.name };
            let original = ty.original.filter(|original| original != &name)
                .map_or_else(String::new, |original| format!(" · Original {original}"));
            Row::new(None, name, format!("{} · {} · {} · {size}{original} · {}", ty.id, ty.kind, ty.scope,
                references.join(", ")))
        })),
        DebugQuery::Lines => Report::page(q, facts.lines.into_iter().filter(|line| {
            (q.at.space != Space::Virtual || (line.start..line.end).contains(&q.at.offset)) && q.matches(&line.path)
        }).map(|line| {
            let label = format!("{}:{}", line.path, line.line);
            Row::new(Some(Address::va(line.start)), label, format!("{} · VA:{:#x}..{:#x}", line.origin,
                line.start, line.end)).source(SourceLocation { path: PathBuf::from(line.path.as_ref()), line: line.line })
        })),
    };
    if kind == DebugQuery::Lines && page.rows.is_empty() {
        return Ok(unavailable(&format!("{origin} has no source interval for this address and filter")));
    }
    Ok(page)
}

fn unavailable(message: &str) -> Report {
    Report { diagnostic: Some(message.into()), ..Report::default() }
}

fn symbol_report(q: &Query, image: &Image, symbols: impl IntoIterator<Item = SymbolFact>) -> Report {
    Report::page(q, symbols.into_iter().filter_map(|s| {
        let user = s.address.and_then(|at| image.edits.notes.get(&at)).filter(|note| !note.name.is_empty());
        let name = user.map_or(&s.display, |note| &note.name);
        if !q.matches(name) && !q.matches(&s.original) && !q.matches(&s.scope) && !q.matches(&s.kind) {
            return None;
        }
        let size = s.size.map_or("size unavailable".into(), |size| format!("{size:#x} bytes"));
        let section = s.section.map_or("no section".into(), |section| format!("section #{section}"));
        let ty = s.type_id.map_or(String::new(), |ty| format!(" · type {ty}"));
        let user = user.map_or("", |_| " · User name");
        Some(Row::new(s.address.map(Address::va), name, format!(
            "{} · {} · {} · {section} · {size}{ty}{user} · Original {} · Display {}",
            s.origin, s.scope, s.kind, s.original, s.display,
        )))
    }))
}
