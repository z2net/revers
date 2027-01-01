use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use project::Image;
use revers_scan::{BytePattern, ScanError, StreamMatcher};

use crate::{Address, ByteSearchLayer, HexRange, Space, Version, catalog::hex_ranges};

const CHUNK_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteSearchDirection {
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ByteSearchHit {
    pub address: Address,
    pub len: usize,
    pub wrapped: bool,
}

pub struct ByteSearchSnapshot {
    pub(crate) version: Version,
    pub(crate) image: Image,
    pub(crate) space: Space,
    pub(crate) layer: ByteSearchLayer,
}

impl ByteSearchSnapshot {
    pub fn version(&self) -> Version {
        self.version
    }

    /// Find a match after the anchor in the selected direction, wrapping once if necessary.
    pub fn find(
        &self, pattern: &BytePattern, from: Option<u64>, direction: ByteSearchDirection, cancel: &AtomicBool,
    ) -> Result<Option<ByteSearchHit>> {
        check_cancel(cancel)?;
        let memory = self.image.memory.as_ref();
        let file = self.image.file_range();
        let mut ranges: Vec<_> = hex_ranges(memory, &file, self.space, self.layer == ByteSearchLayer::Original)
            .collect();
        ranges.sort_unstable_by_key(|range| range.start);
        ensure!(ranges.windows(2).all(|pair| pair[0].last < pair[1].start), "Search ranges overlap");

        let forward = direction == ByteSearchDirection::Next;
        let passes = match (from, forward) {
            (None, _) => [Some((0, u64::MAX)), None],
            (Some(at), true) => [at.checked_add(1).map(|start| (start, u64::MAX)), Some((0, at))],
            (Some(at), false) => [at.checked_sub(1).map(|last| (0, last)), Some((at, u64::MAX))],
        };
        for (pass, bounds) in passes.into_iter().enumerate() {
            let Some((lo, hi)) = bounds else { continue };
            let hi = hi.saturating_add((pattern.len() - 1) as u64);
            let ranges = ranges.iter().copied();
            let address = if forward {
                self.scan(ranges, (lo, hi), StreamMatcher::new(pattern), forward, cancel)?
            } else {
                self.scan(ranges.rev(), (lo, hi), StreamMatcher::reversed(pattern), forward, cancel)?
            };
            check_cancel(cancel)?;
            if let Some(offset) = address {
                let address = Address { space: self.space, offset };
                return Ok(Some(ByteSearchHit { address, len: pattern.len(), wrapped: pass == 1 }));
            }
        }
        Ok(None)
    }

    fn scan(
        &self, ranges: impl Iterator<Item = HexRange>, (lo, hi): (u64, u64), mut matcher: StreamMatcher<'_>,
        forward: bool, cancel: &AtomicBool,
    ) -> Result<Option<u64>> {
        let original = self.image.file().original();
        let memory = self.image.memory.as_ref();
        let mut buffer = vec![0; CHUNK_BYTES];
        for range in ranges {
            check_cancel(cancel)?;
            let mut first = range.start.offset.max(lo);
            let mut last = range.last.offset.min(hi);
            while first <= last {
                check_cancel(cancel)?;
                let count = (last - first).min((CHUNK_BYTES - 1) as u64) + 1;
                let offset = if forward { first } else { last - (count - 1) };
                let at = Address { space: self.space, offset };
                let count = count as usize;
                let borrowed;
                let bytes = match self.layer {
                    ByteSearchLayer::Working => {
                        memory.read(at, &mut buffer[..count])?;
                        &buffer[..count]
                    }
                    ByteSearchLayer::Original => {
                        let physical = usize::try_from(memory.file_offset(at)?)?;
                        let end = physical.checked_add(count).context("Search file range overflows")?;
                        borrowed = original.slice(physical..end).context("Search range outside the original file")?;
                        &borrowed
                    }
                };
                let mut hit = None;
                if matcher.push(offset, bytes, cancel, |address| {
                    hit = Some(address);
                    ControlFlow::Break(())
                })?.is_break() {
                    return Ok(hit);
                }
                if forward {
                    let Some(next) = first.checked_add(count as u64) else { break };
                    first = next;
                } else {
                    let Some(next) = offset.checked_sub(1) else { break };
                    last = next;
                }
            }
        }
        Ok(None)
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), ScanError::Cancelled);
    Ok(())
}
