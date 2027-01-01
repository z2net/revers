use std::sync::Arc;

use contracts::{Address, Memory, MemoryError, Region, Space};
use memory::{BitOrder, FileBytes, Map, Mapping, ProjectedMemory, ProjectionError, ProjectionRegion, ViewContents,
    ViewSource};

fn other(id: u32, offset: u64) -> Address {
    Address { space: Space::Other(id), offset }
}

fn mapped(start: Address, size: u64, source: Address, mapping: Mapping) -> ProjectionRegion {
    ProjectionRegion { name: format!("{start:?}"), start, size, contents: ViewContents::Mapped { source, mapping } }
}

fn base() -> (Map, FileBytes) {
    let raw = Arc::new(vec![1, 0x80, 3, 4, 5, 6, 7, 8]);
    let file = FileBytes::new(raw, [(0_u64, 0xf1)].into_iter().collect()).unwrap();
    let map = Map::from_file(file.clone(), vec![Region {
        name: "Data".into(), start: Address::va(0x1000), size: 10, file_start: 0, file_size: 8,
        read: true, write: false, execute: false,
    }]).unwrap();
    (map, file)
}

#[test]
fn separates_equal_offsets_and_validates_references_before_publishing() {
    let (base, file) = base();
    let left = mapped(other(1, 0), 2, Address::file(0), Mapping::Overlay);
    let right = mapped(other(2, 0), 2, Address::file(4), Mapping::Overlay);
    let overlay = ProjectedMemory::new(&base, &file, ViewSource::Working, vec![right, left.clone()]).unwrap();
    assert_eq!(overlay.inspect(other(1, 0)).unwrap().value, 0xf1);
    assert_eq!(overlay.inspect(other(2, 0)).unwrap().value, 5);
    assert_eq!(overlay.file_offset(other(1, 0)), Err(MemoryError::Unbacked(other(1, 0))));
    let overlap = mapped(other(1, 1), 2, Address::file(4), Mapping::Overlay);
    assert!(ProjectedMemory::new(&base, &file, ViewSource::Working, vec![left, overlap]).is_err());
    let first = mapped(other(1, 0), 1, other(2, 0), Mapping::Overlay);
    let second = mapped(other(2, 0), 1, other(1, 0), Mapping::Overlay);
    assert!(ProjectedMemory::new(&base, &file, ViewSource::Working, vec![first.clone()]).is_err());
    let failure = ProjectedMemory::new(&base, &file, ViewSource::Working, vec![first, second]);
    assert!(failure.err().unwrap().to_string().contains("cycle"));

    let reserved = Map::from_file(file.clone(), vec![Region {
        name: "Existing provider".into(), start: other(100, 0), size: 2, file_start: 4, file_size: 2,
        read: true, write: false, execute: false,
    }]).unwrap();
    let reused = mapped(other(100, 4), 1, Address::file(0), Mapping::Overlay);
    assert!(ProjectedMemory::new(&reserved, &file, ViewSource::Working, vec![reused]).is_err());
    let delegated = mapped(other(3, 0), 1, other(100, 0), Mapping::Overlay);
    let view = ProjectedMemory::new(&reserved, &file, ViewSource::Working, vec![delegated]).unwrap();
    assert_eq!(view.inspect(other(3, 0)).unwrap().address, other(100, 0));
}

#[test]
fn grouped_chain_crosses_skipped_ranges_and_keeps_precise_source() {
    let (base, file) = base();
    let regions = vec![
        mapped(other(1, 0), 2, Address::file(0), Mapping::Overlay),
        mapped(other(1, 4), 2, Address::file(4), Mapping::Overlay),
        mapped(other(2, 0x80), 4, other(1, 0), Mapping::Grouped { take: 2, stride: 4 }),
        mapped(other(3, 0), 3, other(2, 0x81), Mapping::Overlay),
    ];
    let view = ProjectedMemory::new(&base, &file, ViewSource::Original, regions.clone()).unwrap();
    let mut group = [0; 4];
    view.read(other(2, 0x80), &mut group).unwrap();
    assert_eq!(group, [1, 0x80, 5, 6]);
    let last = view.inspect(other(3, 2)).unwrap();
    assert_eq!((last.address, last.file_offset, last.value), (Address::file(5), Some(5), 6));
    assert_eq!(view.inspect(other(3, 3)), Err(ProjectionError::Memory(MemoryError::Unmapped(other(3, 3)))));
    let crossing_hole = mapped(other(7, 0), 5, other(1, 0), Mapping::Overlay);
    let mut invalid = regions;
    invalid.push(crossing_hole);
    assert!(ProjectedMemory::new(&base, &file, ViewSource::Original, invalid).is_err());
}

#[test]
fn reports_physical_bit_indices_for_both_orders_and_compositions() {
    let (base, file) = base();
    let definitions = vec![
        mapped(other(1, 0), 16, Address::va(0x1000), Mapping::Bits(BitOrder::LeastSignificantFirst)),
        mapped(other(2, 0), 16, Address::va(0x1000), Mapping::Bits(BitOrder::MostSignificantFirst)),
        mapped(other(3, 0), 8, other(1, 0), Mapping::Bits(BitOrder::LeastSignificantFirst)),
    ];
    let view = ProjectedMemory::new(&base, &file, ViewSource::Original, definitions).unwrap();
    let low = view.inspect(other(1, 0)).unwrap();
    let high = view.inspect(other(2, 0)).unwrap();
    assert_eq!((low.value, low.bit, low.file_offset), (1, Some(0), Some(0)));
    assert_eq!((high.value, high.bit, high.file_offset), (0, Some(7), Some(0)));
    assert_eq!(view.inspect(other(1, 7)).unwrap().address, Address::va(0x1000));
    let next = view.inspect(other(2, 8)).unwrap();
    assert_eq!((next.value, next.address, next.bit), (1, Address::va(0x1001), Some(7)));
    let generated = view.inspect(other(3, 1)).unwrap();
    assert_eq!(generated.value, 0);
    assert!(generated.zero_from_projection);
}

#[test]
fn keeps_unavailable_ranges_distinct_and_never_partially_fills_the_output() {
    let (base, file) = base();
    let definitions = vec![
        mapped(other(1, 0), 2, Address::va(0x1007), Mapping::Overlay),
        ProjectionRegion { name: "Not initialized".into(), start: other(1, 2), size: 1,
            contents: ViewContents::Uninitialized },
        ProjectionRegion { name: "Not observed".into(), start: other(1, 3), size: 1,
            contents: ViewContents::Unavailable("not captured".into()) },
        mapped(other(2, u64::MAX), 1, Address::file(0), Mapping::Overlay),
    ];
    for source in [ViewSource::Original, ViewSource::Working] {
        let view = ProjectedMemory::new(&base, &file, source, definitions.clone()).unwrap();
        let zero = view.inspect(other(1, 1)).unwrap();
        assert_eq!((zero.value, zero.file_offset), (0, None));
        assert_eq!(view.inspect(other(1, 2)), Err(ProjectionError::Uninitialized(other(1, 2))));
        assert_eq!(view.inspect(other(1, 3)), Err(ProjectionError::Unavailable {
            at: other(1, 3), reason: "not captured".into(),
        }));
        let mut output = [0xff; 3];
        assert!(view.read(other(1, 0), &mut output).is_err());
        assert_eq!(output, [0xff; 3]);
        let mut max = [0];
        view.read(other(2, u64::MAX), &mut max).unwrap();
        assert_eq!(max[0], if source == ViewSource::Original { 1 } else { 0xf1 });
        assert!(view.read(other(2, u64::MAX), &mut output).is_err());
        assert_eq!(output, [0xff; 3]);
    }
}

#[test]
fn rejects_overflow_and_invalid_grouping_and_resolves_deep_graphs_iteratively() {
    let (base, file) = base();
    for (at, source, mapping) in [
        (other(1, u64::MAX), Address::file(0), Mapping::Overlay),
        (other(1, 0), Address::file(u64::MAX), Mapping::Overlay),
        (other(1, 0), Address::file(0), Mapping::Grouped { take: 0, stride: 1 }),
        (other(1, 0), Address::file(0), Mapping::Grouped { take: 2, stride: 1 }),
    ] {
        assert!(ProjectedMemory::new(&base, &file, ViewSource::Original, vec![mapped(at, 2, source, mapping)]).is_err());
    }
    let mut chain: Vec<_> = (0..4096).map(|id| mapped(other(id, 0), 1, other(id + 1, 0), Mapping::Overlay)).collect();
    chain.push(mapped(other(4096, 0), 1, Address::file(0), Mapping::Overlay));
    let view = ProjectedMemory::new(&base, &file, ViewSource::Working, chain).unwrap();
    assert_eq!(view.inspect(other(0, 0)).unwrap().value, 0xf1);
}
