use std::ops::Range;

use anyhow::{Context, Result, ensure};
use contracts::Address;
use object::{BinaryFormat, Object, ObjectKind, ObjectSection, ObjectSymbol, ObjectSymbolTable, ReadRef, Relocation,
    RelocationEncoding, RelocationKind, RelocationTarget, SectionFlags, SectionKind, SymbolSection};

use crate::{SymbolFact, display_name};

pub struct Native<'a, R: ReadRef<'a>> {
    pub(crate) object: object::File<'a, R>,
    reader: R,
    range: Range<u64>,
}

#[derive(Debug)]
pub struct SectionFact {
    pub index: usize,
    pub name: String,
    pub kind: String,
    pub size: u64,
    pub address: Option<u64>,
    pub backing: Option<Range<u64>>,
}

#[derive(Debug)]
pub struct RelocationFact {
    pub at: Address,
    pub file: Option<u64>,
    pub section: String,
    pub kind: String,
    pub encoding: String,
    pub bits: u8,
    pub addend: i64,
    pub implicit_addend: bool,
    pub target: String,
    pub target_address: Option<u64>,
    pub bytes: Option<Vec<u8>>,
    pub value: Option<u64>,
}

impl<'a, R: ReadRef<'a>> Native<'a, R> {
    pub fn parse(reader: R, range: Range<u64>) -> Result<Self> {
        let length = reader.len().ok().context("Cannot read object length")?;
        ensure!(range.end.checked_sub(range.start) == Some(length), "Object range length mismatch");
        Ok(Self { object: object::File::parse(reader)?, reader, range })
    }

    pub fn symbols(&self) -> impl Iterator<Item = SymbolFact> + '_ {
        self.object.symbols().filter_map(|s| self.symbol_fact(s, "Symbol table"))
            .chain(self.object.dynamic_symbols().filter_map(|s| self.symbol_fact(s, "Dynamic symbols")))
    }

    pub fn section_headers(&self) -> impl Iterator<Item = SectionFact> + '_ {
        self.object.sections().map(|section| SectionFact {
            index: section.index().0, name: section.name().unwrap_or("").into(),
            kind: format!("{:?}", section.kind()), size: section.size(),
            address: self.section_address(&section),
            backing: section.file_range().and_then(|(start, size)| self.physical(start, size)),
        })
    }

    pub fn relocations(&self) -> impl Iterator<Item = RelocationFact> + '_ {
        let elf_virtual = self.object.format() == BinaryFormat::Elf && self.object.kind() != ObjectKind::Relocatable;
        self.object.sections().flat_map(move |section| {
            let label = section.name().unwrap_or("");
            let backing = section.file_range();
            let address = self.section_address(&section);
            let section_base = section.address();
            section.relocations().filter_map(move |(offset, relocation)| {
                let offset = if elf_virtual { offset.checked_sub(section_base)? } else { offset };
                if offset >= section.size() {
                    return None;
                }
                let file = backing.and_then(|(start, size)| Some((start.checked_add(offset)?, size.checked_sub(offset)?)))
                    .filter(|&(_, remaining)| remaining > 0);
                let base = address.and_then(|address| address.checked_add(offset));
                self.relocation(relocation, base, file, label, false)
            })
        }).chain(self.object.dynamic_relocations().into_iter().flatten().filter_map(|(address, relocation)| {
            let section = self.object.sections().find(|section| self.section_address(section)
                .is_some_and(|base| address >= base && address - base < section.size()));
            let file = section.as_ref().and_then(|section| {
                let delta = address.checked_sub(section.address())?;
                let (start, size) = section.file_range()?;
                let remaining = size.checked_sub(delta)?;
                (remaining > 0).then_some((start.checked_add(delta)?, remaining))
            });
            let label = section.as_ref().and_then(|section| section.name().ok()).unwrap_or("Dynamic");
            self.relocation(relocation, Some(address), file, label, true)
        }))
    }

    fn symbol_fact(&self, symbol: impl ObjectSymbol<'a>, origin: &str) -> Option<SymbolFact> {
        let original = symbol.name().ok()?.to_owned();
        if original.is_empty() {
            return None;
        }
        let section = symbol.section_index().map(|index| index.0);
        Some(SymbolFact {
            display: display_name(&original), original,
            kind: if symbol.is_undefined() { "Undefined".into() } else { format!("{:?}", symbol.kind()) },
            scope: format!("{:?}", symbol.scope()), origin: origin.into(),
            address: self.symbol_address(&symbol), section,
            size: (symbol.size() > 0).then_some(symbol.size()), type_id: None,
        })
    }

    fn section_address(&self, section: &impl ObjectSection<'a>) -> Option<u64> {
        if self.object.kind() == ObjectKind::Relocatable || section.size() == 0 {
            return None;
        }
        let mapped = match section.flags() {
            SectionFlags::Elf { sh_flags } => sh_flags & u64::from(object::elf::SHF_ALLOC) != 0,
            SectionFlags::Coff { characteristics } => characteristics
                & (object::pe::IMAGE_SCN_MEM_READ | object::pe::IMAGE_SCN_MEM_WRITE | object::pe::IMAGE_SCN_MEM_EXECUTE) != 0,
            SectionFlags::MachO { .. } => section.segment_name().ok().flatten() != Some("__DWARF")
                && section.kind() != SectionKind::Debug,
            _ => false,
        };
        mapped.then_some(section.address())
    }

    fn symbol_address(&self, symbol: &impl ObjectSymbol<'a>) -> Option<u64> {
        let SymbolSection::Section(index) = symbol.section() else { return None };
        let section = self.object.section_by_index(index).ok()?;
        let base = self.section_address(&section)?;
        let address = symbol.address();
        (address.checked_sub(base)? < section.size()).then_some(address)
    }

    fn physical(&self, start: u64, size: u64) -> Option<Range<u64>> {
        let start = self.range.start.checked_add(start)?;
        let end = start.checked_add(size)?;
        (end <= self.range.end).then_some(start..end)
    }

    fn relocation(
        &self, relocation: Relocation, address: Option<u64>, file: Option<(u64, u64)>, section: &str, dynamic: bool,
    ) -> Option<RelocationFact> {
        let bits = relocation.size();
        let byte_count = u64::from(bits).div_ceil(8);
        let file_address = file.and_then(|(offset, _)| self.physical(offset, 1)).map(|range| range.start);
        let at = address.map(Address::va).or_else(|| file_address.map(Address::file))?;
        let (target, target_address) = match relocation.target() {
            RelocationTarget::Symbol(index) => {
                let symbol = if dynamic {
                    self.object.dynamic_symbol_table().and_then(|table| table.symbol_by_index(index).ok())
                } else {
                    self.object.symbol_by_index(index).ok()
                };
                symbol.map_or((format!("Symbol #{}", index.0), None), |s| {
                    let name = s.name().ok().filter(|name| !name.is_empty()).or_else(|| {
                        let section = self.object.section_by_index(s.section_index()?).ok()?;
                        section.name().ok()
                    }).map_or_else(|| format!("Symbol #{}", index.0), str::to_owned);
                    (name, self.symbol_address(&s))
                })
            }
            RelocationTarget::Section(index) => self.object.section_by_index(index).ok()
                .map_or((format!("Section #{}", index.0), None), |s| {
                    (s.name().unwrap_or("").to_owned(), self.section_address(&s))
                }),
            target => (format!("{target:?}"), None),
        };
        let raw = file.and_then(|(offset, available)| {
            (byte_count > 0 && byte_count <= available).then(|| self.reader.read_bytes_at(offset, byte_count).ok())
                .flatten()
        });
        let value = if raw.is_some() && bits > 0 && relocation.kind() == RelocationKind::Absolute
            && relocation.encoding() == RelocationEncoding::Generic && !relocation.has_implicit_addend()
        {
            target_address.and_then(|value| value.checked_add_signed(relocation.addend()))
                .filter(|&value| bits == 64 || bits < 64 && value < (1_u64 << bits))
        } else {
            None
        };
        Some(RelocationFact {
            at, file: file_address, section: section.into(), kind: format!("{:?} {:?}", relocation.kind(),
                relocation.flags()), encoding: format!("{:?}", relocation.encoding()), bits,
            addend: relocation.addend(), implicit_addend: relocation.has_implicit_addend(),
            target, target_address, bytes: raw.map(<[u8]>::to_vec), value,
        })
    }

    pub(crate) fn codeview(&self) -> Result<([u8; 16], u32, u64)> {
        let info = self.object.pdb_info()?.context("The image has no PE CodeView RSDS identity")?;
        Ok((info.guid(), info.age(), self.object.relative_address_base()))
    }

    pub(crate) fn mapped_ranges(&self) -> impl Iterator<Item = Range<u64>> + '_ {
        self.object.sections().filter_map(|section| {
            let start = self.section_address(&section)?;
            Some(start..start.checked_add(section.size())?)
        })
    }
}
