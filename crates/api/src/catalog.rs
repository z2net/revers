use anyhow::{Context, Result, ensure};
use contracts::{Memory, MemoryError, Region};
use project::Project;
use revers_scan::ExactMatcher;
use std::ops::Range;

use crate::{Address, HEX_ROW_BYTES, HexByte, HexGrid, HexRange, HexRow, HexStop, Query, Report, Row, Space, parse_bytes};

fn access(region: &Region) -> String {
    [("R", region.read), ("W", region.write), ("X", region.execute)].into_iter()
        .map(|(flag, present)| if present { flag } else { "-" }).collect()
}

pub fn metadata(project: &Project, q: &Query) -> Result<Report> {
    let snapshot = project.snapshot();
    let image = snapshot.value();
    let info = &image.info;
    let edits = &image.edits;
    let range = image.file_range();
    let order = if project.is_file_only() {
        "Not applicable"
    } else if info.little_endian {
        "Little endian"
    } else {
        "Big endian"
    };
    let report = match q.kind.as_str() {
        "overview" => Report::page(q, [
            Row::new(None, "Format", &info.format),
            Row::new(None, "Architecture", &info.architecture),
            Row::new(None, "Byte order", order),
            Row::new(Some(Address::file(range.start)),
                if project.loader_choice().is_some() && !project.is_file_only() { "Image size" } else { "File size" },
                format!("{} bytes", range.end - range.start)),
            Row::new(info.entry.map(Address::va), "Entry", info.entry.map_or("Unknown".into(), |v| format!("{v:#x}"))),
            Row::new(None, "BLAKE3", project.original_digest()),
            Row::new(None, "Edited bytes", edits.patches.len().to_string()),
        ].into_iter().chain(crate::providers::provenance(project))),
        "regions" => Report::page(q, image.memory.regions().iter().filter(|r| q.matches(&r.name)).map(|r| {
            let detail = format!("{}  {:#x} bytes, {:#x} backed", access(r), r.size, r.file_size);
            Row::new(Some(r.start), &r.name, detail).to((r.file_size > 0).then(|| Address::file(r.file_start)))
        })),
        "imports" => Report::page(q, info.imports.iter()
            .filter(|i| q.matches(&i.name) || q.matches(&i.library))
            .map(|i| Row::new(None, &i.name, &i.library))),
        "exports" => Report::page(q, info.exports.iter().filter(|(_, name)| q.matches(name))
            .map(|(address, name)| Row::new(Some(Address::va(*address)), name, "Export"))),
        "changes" => Report::page(q, edits.patches.iter().map(|(&offset, byte)| {
            let prior = project.original()[offset as usize];
            Row::new(Some(Address::file(offset)), format!("{prior:02X} → {byte:02X}"), "Working copy")
                .to(virtual_address(image.memory.as_ref(), offset))
        })),
        "notes" => Report::page(q, edits.notes.iter().filter(|(_, note)| {
            q.matches(&note.name) || q.matches(&note.comment) || q.matches(&note.type_name)
        }).map(|(&address, note)| {
            let mark = if note.bookmark { "★ " } else { "" };
            Row::new(Some(Address::va(address)), format!("{mark}{} {}", note.type_name, note.name), &note.comment)
        })),
        _ => anyhow::bail!("Unknown metadata report"),
    };
    Ok(report)
}

fn virtual_address(memory: &dyn Memory, offset: u64) -> Option<Address> {
    let mut candidates = memory.regions().iter().filter_map(|r| {
        let delta = offset.checked_sub(r.file_start)?;
        (delta < r.file_size).then(|| r.start.advance(delta).ok()).flatten()
    });
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

pub fn bytes(project: &Project, q: &Query) -> Result<Report> {
    let snapshot = project.snapshot();
    let image = snapshot.value();
    let memory = image.memory.as_ref();
    if q.kind == "hex" || q.kind == "original" {
        return hex(project.original(), memory, image.file_range(), q, false);
    }
    let bytes = image.file();
    let range = image.file_range();
    let base = range.start as usize;
    let range = base..range.end as usize;
    let row = |offset: usize, text: String, detail: String| {
        Row::new(Some(Address::file(offset as u64)), text, detail).to(virtual_address(memory, offset as u64))
    };
    if q.kind == "strings" {
        let filter = q.filter.to_lowercase();
        let mut matcher = (!filter.is_empty()).then(|| ExactMatcher::new(filter.as_bytes()));
        let mut start = None;
        let mut matched = matcher.is_none();
        let chunks = bytes.chunks_in(range).context("Invalid image file range")?;
        let runs = chunks.flatten().copied().chain([0]).enumerate().filter_map(|(offset, byte)| {
            let offset = base + offset;
            if byte.is_ascii_graphic() || byte == b' ' {
                start.get_or_insert(offset);
                if !matched && let Some(matcher) = matcher.as_mut() {
                    matched = matcher.push(byte.to_ascii_lowercase());
                }
                return None;
            }
            let run = start.take().filter(|_| matched).map(|start| start..offset);
            matched = matcher.is_none();
            if let Some(matcher) = matcher.as_mut() {
                matcher.reset();
            }
            run
        });
        return Ok(byte_page(q, runs, |run| {
            let start = run.start;
            let size = run.len();
            let slice = bytes.slice(run).expect("String range came from the working image");
            let text = String::from_utf8(slice.into_owned()).expect("String run is ASCII");
            row(start, text, format!("{size} bytes"))
        }));
    }
    ensure!(!q.filter.is_empty(), "Enter a search value");
    let needle = if q.kind == "find_hex" { parse_bytes(&q.filter)? } else { q.filter.as_bytes().to_vec() };
    let hit = |offset| row(offset, q.filter.clone(), format!("{} bytes", needle.len()));
    if image.edits.patches.is_empty() {
        let finder = memchr::memmem::Finder::new(&needle);
        let mut pos = base;
        let hits = std::iter::from_fn(|| {
            let offset = pos + finder.find(project.original().get(pos..range.end)?)?;
            pos = offset + 1;
            Some(offset)
        });
        return Ok(byte_page(q, hits, hit));
    }
    let mut matcher = ExactMatcher::new(&needle);
    let chunks = bytes.chunks_in(range).context("Invalid image file range")?;
    let hits = chunks.flatten().copied().enumerate().filter_map(|(offset, byte)| {
        matcher.push(byte).then(|| base + offset + 1 - needle.len())
    });
    Ok(byte_page(q, hits, hit))
}

fn byte_page<T>(q: &Query, items: impl Iterator<Item = T>, row: impl FnMut(T) -> Row) -> Report {
    let mut items = items.skip(q.skip);
    let rows = items.by_ref().take(q.count).map(row).collect();
    let next = items.next().map(|_| q.skip + q.count);
    Report { rows, next, ..Report::default() }
}

pub(crate) fn hex_grid(project: &Project, q: &Query) -> Result<Report> {
    let snapshot = project.snapshot();
    let image = snapshot.value();
    hex(project.original(), image.memory.as_ref(), image.file_range(), q, true)
}

fn hex(original: &[u8], memory: &dyn Memory, file: Range<u64>, q: &Query, grid: bool) -> Result<Report> {
    const WIDTH: usize = HEX_ROW_BYTES;
    let mut report = Report::default();
    let mut at = q.at.advance(q.skip.checked_mul(WIDTH).context("Byte range overflow")? as u64)?;
    let start = at;
    let original_only = q.kind == "original";
    let mut typed = grid.then(Vec::new);
    let stop = loop {
        let mut line = [0; WIDTH];
        let mut count = 0;
        let mut stop = HexStop::AddressLimit;
        let mut cells = typed.as_ref().map(|_| Vec::with_capacity(WIDTH));
        for i in 0..WIDTH {
            let Ok(here) = at.advance(i as u64) else { break };
            let read = if original_only {
                memory.file_offset(here).map(|offset| HexByte {
                    value: original[offset as usize], file_offset: Some(offset),
                })
            } else {
                memory.read(here, &mut line[i..=i]).map(|_| HexByte {
                    value: line[i], file_offset: grid.then(|| memory.file_offset(here).ok()).flatten(),
                })
            };
            let byte = match read {
                Ok(byte) => byte,
                Err(error) => {
                    stop = match error {
                        MemoryError::Unbacked(_) => HexStop::Unbacked(here),
                        _ if here.space == Space::File && here.offset >= file.end => HexStop::FileEnd(here),
                        _ => HexStop::Unmapped(here),
                    };
                    break;
                }
            };
            line[i] = byte.value;
            count += 1;
            if let Some(cells) = cells.as_mut() {
                cells.push(byte);
            }
        }
        if count == 0 {
            ensure!(grid || !report.rows.is_empty(), "No {} bytes at {at:?}", q.kind);
            break stop;
        }
        if report.rows.len() == q.count {
            report.next = Some(q.skip + q.count);
            break HexStop::More;
        }
        let line = &line[..count];
        let ascii: String = line.iter().map(|&b| if b.is_ascii_graphic() { b as char } else { '.' }).collect();
        let target = match at.space {
            Space::File => virtual_address(memory, at.offset),
            _ => memory.file_offset(at).ok().map(Address::file),
        };
        report.rows.push(Row::new(Some(at), hex_bytes(line), ascii).to(target));
        if let Some((rows, cells)) = typed.as_mut().zip(cells) {
            rows.push(HexRow { at, cells });
        }
        if count < WIDTH {
            break stop;
        }
        let Ok(next) = at.advance(WIDTH as u64) else { break HexStop::AddressLimit };
        at = next;
    };
    if let Some(rows) = typed {
        let mut ranges = hex_ranges(memory, &file, start.space, original_only);
        let before = ranges.clone().filter_map(|mut range| {
            let last = start.offset.checked_sub(1)?;
            if range.start.offset > last {
                return None;
            }
            range.last.offset = range.last.offset.min(last);
            Some(range)
        }).max_by_key(|range| range.last);
        let after_gap = match stop {
            HexStop::Unmapped(past) | HexStop::Unbacked(past) => {
                ranges.find(|range| range.start > past).map(|range| range.start)
            }
            _ => None,
        };
        report.hex_grid = Some(HexGrid { rows, stop, before, after_gap });
    }
    Ok(report)
}

pub(crate) fn hex_ranges<'a>(
    memory: &'a dyn Memory, file: &Range<u64>, space: Space, original: bool,
) -> impl Iterator<Item = HexRange> + Clone + 'a {
    let file = (space == Space::File && !file.is_empty()).then(|| HexRange {
        start: Address::file(file.start), last: Address::file(file.end - 1),
    });
    let mapped = memory.regions().iter().filter_map(move |region| {
        if region.start.space != space {
            return None;
        }
        let size = if original { region.file_size } else { region.size };
        let last = region.start.advance(size.checked_sub(1)?).ok()?;
        Some(HexRange { start: region.start, last })
    });
    file.into_iter().chain(mapped)
}

pub fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use contracts::Source;
    use std::sync::Arc;

    #[test]
    fn hex_grid_stops_at_gaps_and_can_find_mapped_bytes_on_either_side() {
        let bytes = Arc::new(vec![b'A', b'B', b'C']);
        let region = |at, file_start, size| Region {
            name: "data".into(), start: Address::va(at), size, file_start, file_size: 1,
            read: true, write: false, execute: false,
        };
        let map = memory::Map::new(bytes.clone(), vec![
            region(0x10, 0, 1), region(0x11, 2, 2), region(u64::MAX, 1, 1),
        ]).unwrap();
        let mut query = Query { kind: "hex".into(), at: Address::va(0x10), filter: String::new(), count: 1, skip: 0 };
        let grid = hex(&bytes, &map, 0..3, &query, true).unwrap().hex_grid.unwrap();
        assert_eq!(grid.rows[0].cells, [
            HexByte { value: b'A', file_offset: Some(0) },
            HexByte { value: b'C', file_offset: Some(2) },
            HexByte { value: 0, file_offset: None },
        ]);
        assert_eq!(grid.stop, HexStop::Unmapped(Address::va(0x13)));
        assert_eq!(grid.after_gap, Some(Address::va(u64::MAX)));
        query.kind = "original".into();
        let grid = hex(&bytes, &map, 0..3, &query, true).unwrap().hex_grid.unwrap();
        assert_eq!(grid.rows[0].cells.len(), 2);
        assert_eq!(grid.stop, HexStop::Unbacked(Address::va(0x12)));
        query.at = Address::va(u64::MAX);
        let grid = hex(&bytes, &map, 0..3, &query, true).unwrap().hex_grid.unwrap();
        assert_eq!(grid.stop, HexStop::AddressLimit);
        assert_eq!(grid.before.unwrap().last, Address::va(0x11));
        assert_eq!(grid.rows[0].cells[0].value, b'B');
    }

    #[test]
    fn working_search_preserves_overlapping_hits_string_boundaries_and_original_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strings.bin");
        std::fs::write(&path, b"aXaba\0ab\0tail").unwrap();
        let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4000 };
        let mut project = Project::open(&path, Some(source)).unwrap();
        project.patch(Address::file(1), b"b").unwrap();
        project.patch(Address::file(5), b" ").unwrap();
        let mut query = Query {
            kind: "find_text".into(), at: Address::file(0), filter: "aba".into(), count: 1, skip: 0,
        };
        let first = bytes(&project, &query).unwrap();
        assert_eq!(first.rows[0].at, Some(Address::file(0)));
        assert_eq!(first.next, Some(1));
        query.skip = first.next.unwrap();
        let second = bytes(&project, &query).unwrap();
        assert_eq!(second.rows[0].at, Some(Address::file(2)));
        assert_eq!(second.next, None);
        query.kind = "find_hex".into();
        query.filter = "61 62 61".into();
        assert_eq!(bytes(&project, &query).unwrap().rows[0].at, Some(Address::file(2)));
        query.kind = "strings".into();
        query.skip = 0;
        query.filter = "BABA AB".into();
        assert_eq!(bytes(&project, &query).unwrap().rows[0].label, "ababa ab");
        query.filter.clear();
        assert_eq!(bytes(&project, &query).unwrap().next, Some(1));
        query.skip = 1;
        assert_eq!(bytes(&project, &query).unwrap().rows[0].label, "tail");
        query.skip = 0;
        query.kind = "hex".into();
        assert!(bytes(&project, &query).unwrap().rows[0].label.starts_with("61 62"));
        query.kind = "original".into();
        assert!(bytes(&project, &query).unwrap().rows[0].label.starts_with("61 58"));
        project.undo().unwrap();
        query.kind = "strings".into();
        assert_eq!(bytes(&project, &query).unwrap().rows[0].label, "ababa");
        project.undo().unwrap();
        assert_eq!(bytes(&project, &query).unwrap().rows[0].label, "aXaba");
    }
}
