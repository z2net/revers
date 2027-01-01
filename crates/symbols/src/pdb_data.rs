use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use object::{Object, ObjectSection, ReadRef};
use pdb::{AddressMap, FallibleIterator, PDB, PdbInternalSectionOffset, SymbolData, SymbolIter};

use crate::{DebugFacts, DebugQuery, Native, SourceLine, SymbolFact, display_name, pdb_types};

impl<'a, R: ReadRef<'a>> Native<'a, R> {
    pub fn verify_pdb(&self, bytes: &[u8]) -> Result<()> {
        self.checked_pdb(bytes).map(|_| ())
    }

    fn checked_pdb<'b>(&self, bytes: &'b [u8]) -> Result<(PDB<'b, Cursor<&'b [u8]>>, u64)> {
        let (guid, age, base) = self.codeview()?;
        let mut pdb = PDB::open(Cursor::new(bytes))?;
        let information = pdb.pdb_information()?;
        let dbi = pdb.debug_information()?;
        ensure!(age != 0 && information.guid.to_bytes_le() == guid && information.age >= age
            && dbi.age().is_none_or(|dbi_age| dbi_age == age), "PDB GUID or age differs from the PE CodeView identity");
        if let Some(headers) = pdb.sections()? {
            for (index, header) in headers.iter().enumerate() {
                let section = self.object.section_by_index(object::SectionIndex(index + 1))?;
                ensure!(base.checked_add(u64::from(header.virtual_address)) == Some(section.address()),
                    "PDB section table differs from the PE image");
            }
        }
        Ok((pdb, base))
    }

    pub fn pdb(&self, bytes: &[u8], query: DebugQuery) -> Result<DebugFacts> {
        let (mut pdb, base) = self.checked_pdb(bytes)?;
        let mut facts = DebugFacts::default();
        if query == DebugQuery::Types {
            facts.types = pdb_types::types(&pdb.type_information()?)?;
            return Ok(facts);
        }
        let map = pdb.address_map()?;
        let ranges: Vec<_> = self.mapped_ranges().collect();
        let address = |offset: PdbInternalSectionOffset| {
            let at = base.checked_add(u64::from(offset.to_rva(&map)?.0))?;
            ranges.iter().any(|range| range.contains(&at)).then_some(at)
        };
        let strings = (query == DebugQuery::Lines).then(|| pdb.string_table()).transpose()?;
        if query == DebugQuery::Symbols {
            let global = pdb.global_symbols()?;
            read_symbols(global.iter(), "Global", address, &mut facts.symbols)?;
        }
        let dbi = pdb.debug_information()?;
        let mut modules = dbi.modules()?;
        while let Some(module) = modules.next()? {
            let Some(info) = pdb.module_info(&module)? else { continue };
            if let Some(strings) = &strings {
                let program = match info.line_program() {
                    Ok(program) => program,
                    Err(pdb::Error::UnimplementedFeature("C11 line programs")) => continue,
                    Err(error) => return Err(error.into()),
                };
                let mut lines = program.lines();
                let mut files = BTreeMap::<u32, Arc<str>>::new();
                while let Some(line) = lines.next()? {
                    let Some(length) = line.length.filter(|&length| length != 0) else { continue };
                    if line.line_start == 0 {
                        continue;
                    }
                    let Some(end_offset) = line.offset.offset.checked_add(length) else { continue };
                    let end = PdbInternalSectionOffset { offset: end_offset, ..line.offset };
                    let (Some(first), Some(end)) = (line.offset.to_internal_rva(&map), end.to_internal_rva(&map)) else {
                        continue;
                    };
                    let path = match files.entry(line.file_index.0) {
                        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            let file = program.get_file_info(line.file_index)?;
                            entry.insert(Arc::from(file.name.to_string_lossy(strings)?.as_ref()))
                        }
                    };
                    source_ranges(&map, first, end, base, line.line_start, path, &ranges, &mut facts.lines);
                }
            } else {
                read_symbols(info.symbols()?, &module.module_name(), address, &mut facts.symbols)?;
            }
        }
        Ok(facts)
    }
}

fn source_ranges(
    map: &AddressMap<'_>, first: pdb::PdbInternalRva, last: pdb::PdbInternalRva, base: u64,
    line: u32, path: &Arc<str>, ranges: &[std::ops::Range<u64>], out: &mut Vec<SourceLine>,
) {
    for rva in map.rva_ranges(first..last) {
        let (Some(start), Some(end)) = (base.checked_add(u64::from(rva.start.0)), base.checked_add(u64::from(rva.end.0)))
            else { continue };
        if start < end && ranges.iter().any(|range| range.contains(&start) && end <= range.end) {
            out.push(SourceLine { start, end, path: path.clone(), line, origin: "PDB" });
        }
    }
}

fn read_symbols(
    mut symbols: SymbolIter<'_>, scope: &str, address: impl Fn(PdbInternalSectionOffset) -> Option<u64>,
    out: &mut Vec<SymbolFact>,
) -> Result<()> {
    while let Some(symbol) = symbols.next()? {
        let (original, kind, offset, size, type_id) = match symbol.parse() {
            Ok(SymbolData::Public(s)) => (s.name, if s.function || s.code { "Text" } else { "Data" }, s.offset, None, None),
            Ok(SymbolData::Data(s)) => (s.name, "Data", s.offset, None, Some(pdb_types::id(s.type_index))),
            Ok(SymbolData::Procedure(s)) => (s.name, "Text", s.offset, Some(u64::from(s.len)),
                (!matches!(symbol.raw_kind(), 0x1146 | 0x1147 | 0x1156)).then(|| pdb_types::id(s.type_index))),
            Ok(_) | Err(pdb::Error::UnimplementedSymbolKind(_)) => continue,
            Err(error) => return Err(error).context("Cannot parse PDB symbol"),
        };
        let original = original.to_string().into_owned();
        out.push(SymbolFact {
            display: display_name(&original), original, kind: kind.into(), scope: scope.into(), origin: "PDB".into(),
            address: address(offset), section: (offset.section > 0).then_some(usize::from(offset.section)),
            size: size.filter(|&size| size > 0), type_id,
        });
    }
    Ok(())
}
