use std::ops::Range;
use std::sync::Arc;

use contracts::{Address, Error, ImageInfo, Import, Loader, Memory, MemoryError, Region, Result, Source};
use object::{Object, ObjectSegment, ReadRef, SegmentFlags, elf, macho, pe};

use crate::{FileBytes, Map};

pub struct ImageLoader;

impl Loader for ImageLoader {
    fn load(&self, name: &str, bytes: Arc<Vec<u8>>, source: &Source) -> Result<(ImageInfo, Arc<dyn Memory>)> {
        self.load_file(name, FileBytes::from_original(bytes), source)
    }
}

impl ImageLoader {
    pub fn load_file(&self, name: &str, bytes: FileBytes, source: &Source) -> Result<(ImageInfo, Arc<dyn Memory>)> {
        if bytes.is_empty() {
            return Err(Error::Format("Empty image".into()));
        }
        let (info, regions) = match source {
            Source::Container => container(&bytes.reader(), bytes.len() as u64)?,
            Source::Raw { language, base } => raw(name, bytes.len() as u64, language, *base)?,
        };
        Ok((info, Arc::new(Map::from_file(bytes, regions)?)))
    }

    pub fn load_object_range(&self, bytes: FileBytes, range: Range<u64>) -> Result<(ImageInfo, Arc<dyn Memory>)> {
        let reader = bytes.reader_in(range.clone())?;
        let (info, mut regions) = container(&reader, range.end - range.start)?;
        for region in &mut regions {
            region.file_start = region.file_start.checked_add(range.start).ok_or(MemoryError::Overflow)?;
        }
        Ok((info, Arc::new(Map::from_file_range(bytes, range, regions)?)))
    }
}

fn raw(name: &str, size: u64, language: &str, base: u64) -> Result<(ImageInfo, Vec<Region>)> {
    let little_endian = match language.split(':').nth(1) {
        Some("LE") => true,
        Some("BE" | "LEBE") => false,
        _ => return Err(Error::Format("Expected a processor language ID with LE, BE or LEBE byte order".into())),
    };
    let info = ImageInfo {
        format: "Raw".into(), architecture: language.into(), entry: Some(base), little_endian,
        file_size: size, imports: Vec::new(), exports: Vec::new(),
    };
    let region = Region {
        name: name.into(), start: Address::va(base), size, file_start: 0, file_size: size,
        read: true, write: false, execute: true,
    };
    Ok((info, vec![region]))
}

fn container<'data, R: ReadRef<'data>>(bytes: R, file_size: u64) -> Result<(ImageInfo, Vec<Region>)> {
    let invalid = |e: object::Error| Error::Format(e.to_string());
    let file = object::File::parse(bytes).map_err(invalid)?;
    let mut regions = Vec::new();
    for segment in file.segments().filter(|s| s.size() > 0) {
        let (read, write, execute) = permissions(segment.flags());
        let (file_start, file_size) = segment.file_range();
        let name = segment.name().map_err(invalid)?.unwrap_or("LOAD");
        if name == "__PAGEZERO" && !read && !write && !execute {
            continue;
        }
        regions.push(Region {
            name: name.into(), start: Address::va(segment.address()), size: segment.size(),
            file_start, file_size, read, write, execute,
        });
    }
    if regions.is_empty() {
        return Err(Error::Format("No loadable segments".into()));
    }
    let imports = file.imports().map_err(invalid)?.iter().map(|import| Import {
        library: String::from_utf8_lossy(import.library()).into_owned(),
        name: String::from_utf8_lossy(import.name()).into_owned(),
    }).collect();
    let exports = file.exports().map_err(invalid)?.iter().map(|export| {
        (export.address(), String::from_utf8_lossy(export.name()).into_owned())
    }).collect();
    let entry = regions.iter().any(|r| r.offset(Address::va(file.entry())).is_some()).then_some(file.entry());
    let info = ImageInfo {
        format: format!("{:?}", file.format()), architecture: format!("{:?}", file.architecture()),
        entry, little_endian: file.is_little_endian(), file_size, imports, exports,
    };
    Ok((info, regions))
}

fn permissions(flags: SegmentFlags) -> (bool, bool, bool) {
    let (bits, r, w, x) = match flags {
        SegmentFlags::Coff { characteristics } => {
            (characteristics, pe::IMAGE_SCN_MEM_READ, pe::IMAGE_SCN_MEM_WRITE, pe::IMAGE_SCN_MEM_EXECUTE)
        }
        SegmentFlags::Elf { p_flags } => (p_flags, elf::PF_R, elf::PF_W, elf::PF_X),
        SegmentFlags::MachO { initprot, .. } => {
            (initprot, macho::VM_PROT_READ, macho::VM_PROT_WRITE, macho::VM_PROT_EXECUTE)
        }
        _ => return (false, false, false),
    };
    (bits & r != 0, bits & w != 0, bits & x != 0)
}
