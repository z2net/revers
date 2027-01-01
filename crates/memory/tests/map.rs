use std::sync::Arc;

use contracts::{Address, Loader, Memory, MemoryError, Region, Source, Space};
use memory::{ImageLoader, Map};

fn region(start: u64, size: u64, file_start: u64, file_size: u64) -> Region {
    Region {
        name: "segment".into(), start: Address::va(start), size, file_start, file_size,
        read: true, write: false, execute: true,
    }
}

#[test]
fn last_byte_and_large_virtual_tail_do_not_wrap_or_allocate() {
    let bytes = Arc::new(vec![42]);
    let last = Address::va(u64::MAX);
    let map = Map::new(bytes.clone(), vec![region(1, u64::MAX, 0, 1)]).unwrap();
    let mut out = [7];
    map.read(last, &mut out).unwrap();
    assert_eq!(out, [0]);
    assert_eq!(map.file_offset(last), Err(MemoryError::Unbacked(last)));
    assert_eq!(last.advance(1), Err(MemoryError::Overflow));
    assert!(Map::new(bytes, vec![region(u64::MAX, 2, 0, 1)]).is_err());
}

#[test]
fn bad_maps_are_rejected_before_use() {
    let bytes = Arc::new(vec![1, 2]);
    assert!(Map::new(bytes.clone(), vec![region(3, 4, 0, 2), region(6, 1, 0, 1)]).is_err());
    assert!(Map::new(bytes.clone(), vec![region(0, 2, 1, 2)]).is_err());
    assert!(Map::new(bytes, vec![region(0, 1, 0, 2)]).is_err());
}

#[test]
fn reads_span_zeros_and_neighbors_transactionally() {
    let bytes = Arc::new(vec![5, 7, 8]);
    let map = Map::new(bytes, vec![region(3, 1, 0, 1), region(0, 3, 1, 2)]).unwrap();
    let mut out = [0; 4];
    map.read(Address::va(0), &mut out).unwrap();
    assert_eq!(out, [7, 8, 0, 5]);
    assert_eq!(map.file_offset(Address::file(0)), Ok(0));
    assert_eq!(map.file_offset(Address::va(0)), Ok(1));
    assert_eq!(map.read(Address::va(1), &mut out), Err(MemoryError::Unmapped(Address::va(4))));
    assert_eq!(out, [7, 8, 0, 5]);
    let other = Address { space: Space::Other(1), offset: 0 };
    assert!(map.read(other, &mut out).is_err());
    map.read(other, &mut []).unwrap();
}

#[test]
fn container_and_raw_are_explicit_and_distinct() {
    let bytes = Arc::new(vec![0x90, 0xc3]);
    assert!(ImageLoader.load("tiny", bytes.clone(), &Source::Container).is_err());
    let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4000 };
    let (info, map) = ImageLoader.load("tiny", bytes, &source).unwrap();
    assert_eq!(info.entry, Some(0x4000));
    assert_eq!(map.file_offset(Address::va(0x4001)), Ok(1));
    let path = std::env::current_exe().unwrap();
    let image = Arc::new(std::fs::read(path).unwrap());
    let (info, mapped) = ImageLoader.load("map-test", image.clone(), &Source::Container).unwrap();
    let entry = Address::va(info.entry.unwrap());
    let mut byte = [0];
    mapped.read(entry, &mut byte).unwrap();
    assert_eq!(byte[0], image[mapped.file_offset(entry).unwrap() as usize]);
}
