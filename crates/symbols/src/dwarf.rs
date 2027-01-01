use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use anyhow::{Result, ensure};
use gimli::{self as dw, AttributeValue, Dwarf, EndianSlice, RunTimeEndian, Unit};
use object::{CompressionFormat, Object, ObjectKind, ObjectSection, ReadRef};

use crate::{DebugFacts, DebugQuery, Native, SourceLine, SymbolFact, TypeFact, TypeReference, display_name};

type DwarfReader<'a> = EndianSlice<'a, RunTimeEndian>;

impl<'a, R: ReadRef<'a>> Native<'a, R> {
    pub fn dwarf(&self, query: DebugQuery) -> Result<Option<DebugFacts>> {
        let file = &self.object;
        if file.section_by_name(".debug_info").is_none() {
            return Ok(None);
        }
        ensure!(file.kind() != ObjectKind::Relocatable, "DWARF addresses require a linked image");
        let sections = dw::DwarfSections::load(|id| -> Result<Cow<'_, [u8]>> {
            let Some(section) = file.section_by_name(id.name()) else { return Ok(Cow::Borrowed(&[])) };
            let data = section.compressed_data()?;
            ensure!(data.format == CompressionFormat::None, "Compressed DWARF section {} is unavailable", id.name());
            Ok(Cow::Borrowed(data.data))
        })?;
        let endian = if file.is_little_endian() { RunTimeEndian::Little } else { RunTimeEndian::Big };
        let dwarf = sections.borrow(|data| EndianSlice::new(data, endian));
        let ranges: Vec<_> = self.mapped_ranges().collect();
        let mut units = dwarf.units();
        let mut facts = DebugFacts::default();
        while let Some(header) = units.next()? {
            let unit = dwarf.unit(header)?;
            match query {
                DebugQuery::Lines => read_lines(&dwarf, &unit, &ranges, &mut facts.lines)?,
                DebugQuery::Symbols | DebugQuery::Types => read_entries(&dwarf, &unit, &ranges, query, &mut facts)?,
            }
        }
        Ok(Some(facts))
    }
}

fn read_lines(
    dwarf: &Dwarf<DwarfReader<'_>>, unit: &Unit<DwarfReader<'_>>, ranges: &[Range<u64>], out: &mut Vec<SourceLine>,
) -> Result<()> {
    let Some(program) = unit.line_program.clone() else { return Ok(()) };
    let mut rows = program.rows();
    let mut files = BTreeMap::<u64, Arc<str>>::new();
    let mut current: Option<(u64, Option<(Arc<str>, u32)>)> = None;
    let mut sequence_start = out.len();
    let mut ordered = true;
    while let Some((header, row)) = rows.next_row()? {
        let end = row.address();
        if let Some((start, location)) = current.take() {
            ordered &= start <= end;
            if ordered && start < end && let Some((path, line)) = location
                && ranges.iter().any(|range| range.contains(&start) && end <= range.end)
            {
                out.push(SourceLine { start, end, path, line, origin: "DWARF" });
            }
        }
        if row.end_sequence() {
            if !ordered {
                out.truncate(sequence_start);
            }
            sequence_start = out.len();
            ordered = true;
            continue;
        }
        let file = row.file_index();
        let line = row.line().and_then(|line| u32::try_from(line.get()).ok());
        let location = if let (Some(line), Some(entry)) = (line, header.file(file)) {
            let path = match files.entry(file) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(vacant) => {
                    let name = dwarf.attr_string(unit, entry.path_name())?.to_string_lossy().into_owned();
                    let directory = entry.directory(header).map(|d| dwarf.attr_string(unit, d)).transpose()?;
                    let mut path = String::new();
                    if let Some(comp_dir) = &unit.comp_dir {
                        append_path(&mut path, comp_dir.to_string_lossy().as_ref());
                    }
                    if let Some(directory) = directory {
                        append_path(&mut path, directory.to_string_lossy().as_ref());
                    }
                    append_path(&mut path, &name);
                    vacant.insert(Arc::from(path))
                }
            };
            Some((path.clone(), line))
        } else {
            None
        };
        current = Some((end, location));
    }
    out.truncate(sequence_start);
    Ok(())
}

fn append_path(path: &mut String, part: &str) {
    if part.is_empty() {
        return;
    }
    if part.starts_with(['/', '\\']) || part.as_bytes().get(1) == Some(&b':') {
        path.clear();
    }
    if !path.is_empty() && !path.ends_with(['/', '\\']) {
        path.push('/');
    }
    path.push_str(part);
}

fn read_entries(
    dwarf: &Dwarf<DwarfReader<'_>>, unit: &Unit<DwarfReader<'_>>, ranges: &[Range<u64>], query: DebugQuery,
    out: &mut DebugFacts,
) -> Result<()> {
    let mut parents: Vec<(Option<String>, Option<usize>)> = Vec::new();
    let mut entries = unit.entries();
    while let Some(entry) = entries.next_dfs()? {
        let depth = usize::try_from(entry.depth())?;
        parents.truncate(depth);
        let tag = entry.tag();
        let name = entry.attr_value(dw::DW_AT_name).map(|name| dwarf.attr_string(unit, name))
            .transpose()?.map(|s| s.to_string_lossy().into_owned());
        let referenced = match entry.attr_value(dw::DW_AT_type) {
            Some(AttributeValue::UnitRef(offset)) => offset.to_debug_info_offset(unit).map(|offset| id(offset.0)),
            Some(AttributeValue::DebugInfoRef(offset)) => Some(id(offset.0)),
            _ => None,
        };
        let scope = || parents.iter().filter_map(|(name, _)| name.as_deref()).collect::<Vec<_>>().join("::");
        let mut kind = None;
        if query == DebugQuery::Types {
            if let Some(parent) = parents.last().and_then(|(_, index)| *index)
                && let Some(target) = &referenced
                && matches!(tag, dw::DW_TAG_member | dw::DW_TAG_inheritance | dw::DW_TAG_formal_parameter)
            {
                out.types[parent].references.push(TypeReference { name: name.clone().unwrap_or_else(|| tag.to_string()),
                    target: target.clone() });
            }
            if tag.to_string().ends_with("_type") || tag == dw::DW_TAG_typedef {
                let Some(offset) = entry.offset().to_debug_info_offset(unit) else { continue };
                let id = id(offset.0);
                let references = referenced.into_iter().map(|target| TypeReference { name: "type".into(), target })
                    .collect();
                kind = Some(out.types.len());
                out.types.push(TypeFact {
                    id, original: name.clone(), name: name.clone().unwrap_or_default(),
                    kind: tag.to_string(), scope: format!("DWARF {}", scope()),
                    size: entry.attr_value(dw::DW_AT_byte_size).and_then(|value| value.udata_value()), references,
                });
            }
        } else if matches!(tag, dw::DW_TAG_subprogram | dw::DW_TAG_variable)
            && let Some(name) = &name
        {
            let original = entry.attr_value(dw::DW_AT_linkage_name).map(|attr| dwarf.attr_string(unit, attr))
                .transpose()?.map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
            let (address, size) = if tag == dw::DW_TAG_subprogram {
                let mut pc = dwarf.die_ranges(unit, entry)?;
                let first = pc.next()?;
                let size = if pc.next()?.is_none() { first.and_then(|r| r.end.checked_sub(r.begin)) } else { None };
                (first.map(|r| r.begin), size)
            } else {
                (static_address(dwarf, unit, entry.attr_value(dw::DW_AT_location))?, None)
            };
            let address = address.filter(|at| ranges.iter().any(|range| range.contains(at)));
            out.symbols.push(SymbolFact {
                display: display_name(&original), original, kind: if tag == dw::DW_TAG_subprogram { "Text" } else { "Data" }.into(),
                scope: scope(), origin: "DWARF".into(), address, section: None, size, type_id: referenced,
            });
        }
        let scope_name = matches!(tag, dw::DW_TAG_compile_unit | dw::DW_TAG_namespace | dw::DW_TAG_class_type
            | dw::DW_TAG_structure_type | dw::DW_TAG_union_type | dw::DW_TAG_subprogram).then_some(name).flatten();
        parents.push((scope_name, kind));
    }
    Ok(())
}

fn static_address(
    dwarf: &Dwarf<DwarfReader<'_>>, unit: &Unit<DwarfReader<'_>>, value: Option<AttributeValue<DwarfReader<'_>>>,
) -> Result<Option<u64>> {
    let Some(AttributeValue::Exprloc(expression)) = value else { return Ok(None) };
    let mut ops = expression.operations(unit.encoding());
    let address = match ops.next()? {
        Some(dw::Operation::Address { address }) => Some(address),
        Some(dw::Operation::AddressIndex { index }) => Some(dwarf.address(unit, index)?),
        _ => None,
    };
    Ok(address.filter(|_| ops.next().is_ok_and(|op| op.is_none())))
}

fn id(offset: usize) -> String {
    format!("dwarf:{offset:#x}")
}
