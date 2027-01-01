use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use object::{BinaryFormat, Object, ObjectSection, ObjectSegment, SectionKind, SegmentFlags};

#[derive(Clone, Debug)]
pub struct Binding {
    pub path: PathBuf,
    pub va: u64,
    pub digest: String,
}

pub(crate) struct Image {
    path: PathBuf,
    digest: String,
    build_id: String,
    base: u64,
    executable: Vec<Range<u64>>,
}

impl Image {
    pub(crate) fn capture(path: &Path) -> Result<Self> {
        Self::from_bytes(dunce::canonicalize(path)?, &std::fs::read(path)?)
    }

    pub(crate) fn from_bytes(path: PathBuf, bytes: &[u8]) -> Result<Self> {
        let object = object::File::parse(bytes)?;
        let (id, base) = match object.format() {
            BinaryFormat::Pe => {
                let info = object.pdb_info()?.context("The executable has no CodeView build ID")?;
                (pe_build_id(info.guid(), info.age()), object.relative_address_base())
            }
            BinaryFormat::Elf | BinaryFormat::MachO => {
                let id = match object.format() {
                    BinaryFormat::MachO => object.mach_uuid()?.map(|id| id.to_vec()),
                    _ => object.build_id()?.map(|id| id.to_vec()),
                }.context("The executable has no build ID")?;
                let mut headers = object.segments().filter(|segment| {
                    let (file, len) = segment.file_range();
                    file == 0 && len > 0
                });
                let header = headers.next().context("No loadable object header")?;
                ensure!(headers.next().is_none(), "Ambiguous object header mapping");
                (id, header.address())
            }
            _ => anyhow::bail!("The object format has no supported runtime mapping"),
        };
        let mut build_id = String::new();
        for byte in id {
            write!(build_id, "{byte:02x}").expect("writing to a String");
        }
        let mut executable: Vec<_> = object.sections().filter(|section| section.kind() == SectionKind::Text)
            .filter_map(|section| Some(section.address()..section.address().checked_add(section.size())?))
            .collect();
        if executable.is_empty() && object.format() == BinaryFormat::Elf {
            executable.extend(object.segments().filter(|segment| {
                matches!(segment.flags(), SegmentFlags::Elf { p_flags } if p_flags & object::elf::PF_X != 0)
            }).filter_map(|segment| Some(segment.address()..segment.address().checked_add(segment.size())?)));
        }
        let digest = blake3::hash(bytes).to_hex().to_string();
        Ok(Self { path, digest, build_id, base, executable })
    }

    pub(crate) fn bind(&self, path: &Path, module_id: &str, load_base: u64, pc: u64) -> Result<Binding> {
        ensure!(dunce::canonicalize(path)? == self.path, "The frame belongs to a different executable");
        self.bind_loaded(module_id, load_base, pc)
    }

    pub(crate) fn bind_loaded(&self, module_id: &str, load_base: u64, pc: u64) -> Result<Binding> {
        let id = module_id.replace('-', "").to_ascii_lowercase();
        ensure!(id == self.build_id, "The loaded module and executable have different build IDs");
        let va = self.base.checked_add(pc.checked_sub(load_base).context("PC precedes its module")?)
            .context("Static address overflow")?;
        ensure!(self.executable.iter().filter(|range| range.contains(&va)).count() == 1,
            "The mapped PC is outside a unique executable range");
        Ok(Binding { path: self.path.clone(), va, digest: self.digest.clone() })
    }
}

fn pe_build_id(mut guid: [u8; 16], age: u32) -> Vec<u8> {
    guid[..4].reverse();
    guid[4..6].reverse();
    guid[6..8].reverse();
    let mut id = guid.to_vec();
    if age != 0 {
        id.extend_from_slice(&age.to_be_bytes());
    }
    id
}

pub(crate) fn hex_address(value: &str) -> Option<u64> {
    let value = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X"))?;
    u64::from_str_radix(value, 16).ok()
}

pub(crate) fn module_base(value: &str) -> Option<u64> {
    hex_address(value).or_else(|| value.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relocation_is_checked_and_requires_the_loaded_build() -> Result<()> {
        let path = dunce::canonicalize(std::env::current_exe()?)?;
        let image = Image { path: path.clone(), digest: "fixture".into(), build_id: "abcd".into(),
            base: 0x400000, executable: vec![0x401000..0x402000] };
        assert_eq!(image.bind(&path, "AB-CD", 0x900000, 0x901000)?.va, 0x401000);
        assert!(image.bind(&path, "other", 0x900000, 0x901000).is_err());
        assert!(image.bind(&path, "AB-CD", 0x900000, 0x900001).is_err());
        assert!(image.bind(&path, "AB-CD", 0x900000, 1).is_err());
        Ok(())
    }
}
    #[test]
    fn codeview_id_matches_the_lldb_byte_order_and_keeps_nonzero_age() {
        let guid = std::array::from_fn(|i| i as u8);
        assert_eq!(pe_build_id(guid, 0), [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15]);
        assert_eq!(pe_build_id(guid, 0x1234)[16..], [0, 0, 0x12, 0x34]);
        assert_ne!(pe_build_id(guid, 1), pe_build_id(guid, 2));
    }

    #[test]
    fn module_load_base_distinguishes_decimal_and_prefixed_hex() {
        assert_eq!(module_base("4096"), Some(4096));
        assert_eq!(module_base("0x4096"), Some(0x4096));
        assert_eq!(module_base("0x1000-0x2000"), None);
        assert_eq!(hex_address("4096"), None);
    }
