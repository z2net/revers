use std::mem::size_of;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use contracts::{ImageInfo, Memory};
use memory::{FileBytes, ImageLoader};
use object::macho::{self, MachHeader32, MachHeader64};
use object::read::macho::{FatArch, MachHeader, MachOFatFile32, MachOFatFile64};
use object::{Endianness, FileKind, ReadRef};

use super::{LoadProvider, LoaderImage};

pub(super) const NAME: &str = "universal-macho";
pub(super) struct UniversalMachO;

impl LoadProvider for UniversalMachO {
    fn name(&self) -> &'static str { NAME }
    fn version(&self) -> u32 { 1 }
    fn requires(&self) -> &'static [&'static str] { &["object"] }

    fn candidates(&self, original: &[u8]) -> Result<Option<Vec<LoaderImage>>> {
        if original.starts_with(&macho::FAT_MAGIC.to_be_bytes()) {
            let fat = MachOFatFile32::parse(original)?;
            return Ok(Some(slices(fat.arches(), original.len() as u64)?));
        }
        if original.starts_with(&macho::FAT_MAGIC_64.to_be_bytes()) {
            let fat = MachOFatFile64::parse(original)?;
            return Ok(Some(slices(fat.arches(), original.len() as u64)?));
        }
        Ok(None)
    }

    fn load(&self, _: &str, file: FileBytes, image: &LoaderImage) -> Result<(ImageInfo, Arc<dyn Memory>)> {
        let range = image.file_range()?;
        {
            let reader = file.reader_in(range.clone())?;
            let (cpu, subtype) = match FileKind::parse(&reader)? {
                FileKind::MachO32 => cpu::<MachHeader32<Endianness>, _>(&reader)?,
                FileKind::MachO64 => cpu::<MachHeader64<Endianness>, _>(&reader)?,
                _ => anyhow::bail!("Selected slice {} is not a thin Mach-O image", image.index),
            };
            ensure!(identity(cpu, subtype) == image.identity,
                "Selected slice {} CPU type or subtype differs from the Universal Mach-O table", image.index);
        }
        Ok(ImageLoader.load_object_range(file, range)?)
    }
}

fn slices<F: FatArch>(arches: &[F], file_size: u64) -> Result<Vec<LoaderImage>> {
    let table_end = (size_of::<macho::FatHeader>() + std::mem::size_of_val(arches)) as u64;
    let mut ranges = Vec::with_capacity(arches.len());
    let mut images = Vec::with_capacity(arches.len());
    for (index, arch) in arches.iter().enumerate() {
        let (offset, size) = arch.file_range();
        let end = offset.checked_add(size).context("Universal Mach-O slice range overflows")?;
        let alignment = 1_u64.checked_shl(arch.align()).context("Invalid Universal Mach-O slice alignment")?;
        ensure!(size > 0 && offset >= table_end && end <= file_size && offset % alignment == 0,
            "Invalid Universal Mach-O slice range or alignment at index {index}");
        ranges.push((offset, end));
        images.push(LoaderImage {
            index, architecture: format!("{:?}", arch.architecture()), offset, size,
            identity: identity(arch.cputype(), arch.cpusubtype()),
        });
    }
    ranges.sort_unstable();
    ensure!(ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0), "Universal Mach-O slices overlap");
    Ok(images)
}

fn cpu<'data, M: MachHeader, R: ReadRef<'data>>(reader: R) -> Result<(u32, u32)> {
    let header = M::parse(reader, 0)?;
    let endian = header.endian()?;
    Ok((header.cputype(endian), header.cpusubtype(endian)))
}

fn identity(cpu: u32, subtype: u32) -> String {
    format!("{cpu:08x}:{:08x}", subtype & !macho::CPU_SUBTYPE_MASK)
}
