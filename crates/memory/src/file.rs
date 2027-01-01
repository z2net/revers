use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

use contracts::{Address, MemoryError};
use elsa::FrozenMap;
use imbl::OrdMap;
use object::ReadRef;

/// File offsets in one immutable revision, backed by the original and a sparse patch map.
#[derive(Clone)]
pub struct FileBytes {
    original: Arc<Vec<u8>>,
    patches: OrdMap<u64, u8>,
}

impl FileBytes {
    pub fn from_original(original: Arc<Vec<u8>>) -> Self {
        Self { original, patches: OrdMap::new() }
    }

    pub fn new(original: Arc<Vec<u8>>, patches: OrdMap<u64, u8>) -> Result<Self, MemoryError> {
        if let Some(&(offset, _)) = patches.get_max()
            && offset >= original.len() as u64
        {
            return Err(MemoryError::Unmapped(Address::file(offset)));
        }
        Ok(Self { original, patches })
    }

    pub fn len(&self) -> usize {
        self.original.len()
    }

    /// Return the original bytes with the same shared backing.
    pub fn original(&self) -> Self {
        Self::from_original(self.original.clone())
    }

    pub fn is_empty(&self) -> bool {
        self.original.is_empty()
    }

    pub fn reader(&self) -> FileReader<'_> {
        FileReader { file: self, range: 0..self.len() as u64, materialized: FrozenMap::new() }
    }

    /// Read object-relative offsets in a bounded window of the original file.
    pub fn reader_in(&self, range: Range<u64>) -> Result<FileReader<'_>, MemoryError> {
        if range.start > range.end || range.end > self.len() as u64 {
            return Err(MemoryError::InvalidRegion("object file range".into()));
        }
        Ok(FileReader { file: self, range, materialized: FrozenMap::new() })
    }

    pub fn chunks(&self) -> impl Iterator<Item = &[u8]> + '_ {
        self.range_chunks(0..self.len())
    }

    pub fn chunks_in(&self, range: Range<usize>) -> Option<impl Iterator<Item = &[u8]> + '_> {
        self.original.get(range.clone())?;
        Some(self.range_chunks(range))
    }

    /// Borrow ordinary file ranges and allocate only when a requested range overlaps a patch.
    pub fn slice(&self, range: Range<usize>) -> Option<Cow<'_, [u8]>> {
        let original = self.original.get(range.clone())?;
        let mut patches = self.patches.range(range.start as u64..range.end as u64).peekable();
        if patches.peek().is_none() {
            return Some(Cow::Borrowed(original));
        }
        let mut bytes = original.to_vec();
        for (&offset, &byte) in patches {
            bytes[offset as usize - range.start] = byte;
        }
        Some(Cow::Owned(bytes))
    }

    pub(crate) fn copy_at(&self, start: usize, output: &mut [u8]) {
        let end = start + output.len();
        output.copy_from_slice(&self.original[start..end]);
        for (&offset, &byte) in self.patches.range(start as u64..end as u64) {
            output[offset as usize - start] = byte;
        }
    }

    fn range_chunks(&self, range: Range<usize>) -> impl Iterator<Item = &[u8]> + '_ {
        let mut patches = self.patches.range(range.start as u64..range.end as u64).peekable();
        let mut start = range.start;
        std::iter::from_fn(move || {
            if start == range.end {
                return None;
            }
            if let Some(&(&offset, _)) = patches.peek() {
                let offset = offset as usize;
                if offset == start {
                    let (_, byte) = patches.next().expect("Matched patch");
                    start += 1;
                    return Some(std::slice::from_ref(byte));
                }
                let bytes = &self.original[start..offset];
                start = offset;
                return Some(bytes);
            }
            let bytes = &self.original[start..range.end];
            start = range.end;
            Some(bytes)
        })
    }
}

/// Borrowed ranges remain available for the entire object parse.
pub struct FileReader<'a> {
    file: &'a FileBytes,
    range: Range<u64>,
    materialized: FrozenMap<(usize, usize), Box<[u8]>>,
}

impl<'a> ReadRef<'a> for &'a FileReader<'_> {
    fn len(self) -> Result<u64, ()> {
        Ok(self.range.end - self.range.start)
    }

    fn read_bytes_at(self, offset: u64, size: u64) -> Result<&'a [u8], ()> {
        let length = self.len()?;
        let end = offset.checked_add(size).filter(|&end| end <= length).ok_or(())?;
        let start = (self.range.start + offset) as usize;
        let end = (self.range.start + end) as usize;
        if self.file.patches.is_empty() {
            return self.file.original.get(start..end).ok_or(());
        }
        let key = (start, end);
        if let Some(bytes) = self.materialized.get(&key) {
            return Ok(bytes);
        }
        match self.file.slice(start..end).ok_or(())? {
            Cow::Borrowed(bytes) => Ok(bytes),
            Cow::Owned(bytes) => Ok(self.materialized.insert(key, bytes.into_boxed_slice())),
        }
    }

    fn read_bytes_at_until(self, range: Range<u64>, delimiter: u8) -> Result<&'a [u8], ()> {
        if range.start > range.end || range.end > self.len()? {
            return Err(());
        }
        let base = (self.range.start + range.start) as usize;
        let mut start = base;
        let end = (self.range.start + range.end) as usize;
        for chunk in self.file.range_chunks(start..end) {
            if let Some(index) = memchr::memchr(delimiter, chunk) {
                return self.read_bytes_at(range.start, (start + index - base) as u64);
            }
            start += chunk.len();
        }
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::{Object, ObjectSegment};

    #[test]
    fn object_window_borrows_and_bounds_relative_reads() {
        let original = Arc::new(b"preabc\0rest\0".to_vec());
        let file = FileBytes::new(original.clone(), [(4_u64, b'x')].into_iter().collect()).unwrap();
        let window = file.reader_in(3..9).unwrap();
        let read = &window;
        assert_eq!(read.len(), Ok(6));
        assert_eq!(read.read_bytes_at(0, 3), Ok(&b"axc"[..]));
        assert_eq!(read.read_bytes_at_until(0..6, 0), Ok(&b"axc"[..]));
        assert_eq!(read.read_bytes_at(4, 2).unwrap().as_ptr(), original[7..].as_ptr());
        assert!(read.read_bytes_at(6, 1).is_err());
        assert!(read.read_bytes_at(u64::MAX, 1).is_err());
        assert!(read.read_bytes_at_until(4..7, 0).is_err());
        assert!(file.reader_in(9..u64::MAX).is_err());
    }

    #[test]
    fn untouched_reads_borrow_the_original_and_patched_reads_reuse_one_slice() {
        let original = Arc::new(b"untouched\0old\0rest".to_vec());
        let file = FileBytes::new(original.clone(), [(10_u64, b'm')].into_iter().collect()).unwrap();
        let reader = file.reader();
        let unchanged = (&reader).read_bytes_at(0, 9).unwrap();
        assert_eq!(unchanged, b"untouched");
        assert_eq!(unchanged.as_ptr(), original.as_ptr());
        assert_eq!(reader.materialized.len(), 0);
        let changed = (&reader).read_bytes_at(10, 3).unwrap();
        assert_eq!(changed, b"mld");
        let again = (&reader).read_bytes_at(10, 3).unwrap();
        assert_eq!(changed.as_ptr(), again.as_ptr());
        assert_eq!(reader.materialized.len(), 1);
        assert_eq!(reader.materialized.get(&(10, 13)).unwrap().len(), 3);
        assert!((&reader).read_bytes_at(u64::MAX, 2).is_err());
        assert!((&reader).read_bytes_at(original.len() as u64 + 1, 0).is_err());
    }

    #[test]
    fn delimited_reads_observe_added_and_removed_delimiters() {
        let original = Arc::new(b"abc\0def\0ghi".to_vec());
        let file = FileBytes::new(original, [(3_u64, b'-'), (6, 0)].into_iter().collect()).unwrap();
        let reader = file.reader();
        assert_eq!((&reader).read_bytes_at_until(0..11, 0).unwrap(), b"abc-de");
        assert_eq!((&reader).read_bytes_at_until(6..8, 0).unwrap(), b"");
        assert!((&reader).read_bytes_at_until(8..11, 0).is_err());
        assert!((&reader).read_bytes_at_until(0..12, 0).is_err());
        assert!((&reader).read_bytes_at_until(0..6, 0).is_err());
        assert_eq!(file.chunks().flatten().copied().collect::<Vec<_>>(), b"abc-de\0\0ghi");
    }

    #[test]
    fn elf_metadata_materializes_only_the_patched_requested_header() {
        let mut original = vec![0; 1024 * 1024];
        original[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        original[16..18].copy_from_slice(&2_u16.to_le_bytes());
        original[18..20].copy_from_slice(&62_u16.to_le_bytes());
        original[20..24].copy_from_slice(&1_u32.to_le_bytes());
        original[24..32].copy_from_slice(&0x400100_u64.to_le_bytes());
        original[32..40].copy_from_slice(&64_u64.to_le_bytes());
        original[52..54].copy_from_slice(&64_u16.to_le_bytes());
        original[54..56].copy_from_slice(&56_u16.to_le_bytes());
        original[56..58].copy_from_slice(&1_u16.to_le_bytes());
        original[64..68].copy_from_slice(&1_u32.to_le_bytes());
        original[68..72].copy_from_slice(&5_u32.to_le_bytes());
        original[72..80].copy_from_slice(&256_u64.to_le_bytes());
        original[80..88].copy_from_slice(&0x400100_u64.to_le_bytes());
        original[96..104].copy_from_slice(&6_u64.to_le_bytes());
        original[104..112].copy_from_slice(&6_u64.to_le_bytes());
        original[112..120].copy_from_slice(&1_u64.to_le_bytes());
        let original = Arc::new(original);
        for (replacement, entry, expected) in [
            (None, 0x400100, (0, 0)), (Some((257_u64, 42_u8)), 0x400100, (0, 0)),
            (Some((24, 5)), 0x400105, (1, 64)),
        ] {
            let patches: OrdMap<u64, u8> = replacement.into_iter().collect();
            let file = FileBytes::new(original.clone(), patches).unwrap();
            let reader = file.reader();
            for _ in 0..2 {
                let parsed = object::File::parse(&reader).unwrap();
                assert_eq!(parsed.entry(), entry);
                assert_eq!(parsed.segments().next().unwrap().file_range(), (256, 6));
                assert!(parsed.imports().unwrap().is_empty());
                assert!(parsed.exports().unwrap().is_empty());
            }
            let materialized = reader.materialized.into_map();
            let size: usize = materialized.values().map(|bytes| bytes.len()).sum();
            assert_eq!((materialized.len(), size), expected);
        }
    }
}
