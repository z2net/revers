use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use revers_scan::{BytePattern, IntegerWidth, StreamMatcher};

use crate::live_results::{INDEX_BATCH, MatchesWriter, Record};
use crate::{LIVE_BLOCK_BYTES, LiveBlock, LiveMatches, LiveRange, LiveStop};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiveFormat {
    #[default]
    Hex,
    Utf8,
    U8,
    U16,
    U32,
    U64,
}

impl LiveFormat {
    pub fn parse(self, value: &str) -> Result<LivePattern> {
        let pattern = match self {
            Self::Hex => BytePattern::hex(value)?,
            Self::Utf8 => BytePattern::utf8(value)?,
            _ => {
                let value = value.trim();
                let number = match value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
                    Some(digits) => u64::from_str_radix(digits, 16),
                    None => value.parse(),
                }.context("Enter an unsigned decimal or hexadecimal value")?;
                let width = match self {
                    Self::U8 => IntegerWidth::One,
                    Self::U16 => IntegerWidth::Two,
                    Self::U32 => IntegerWidth::Four,
                    Self::U64 => IntegerWidth::Eight,
                    _ => unreachable!(),
                };
                BytePattern::unsigned_le(number, width)?
            }
        };
        ensure!(pattern.len() <= LIVE_BLOCK_BYTES, "The pattern exceeds the memory block budget");
        Ok(LivePattern { format: self, pattern })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hex => "Hex",
            Self::Utf8 => "UTF-8",
            Self::U8 => "U8",
            Self::U16 => "U16 LE",
            Self::U32 => "U32 LE",
            Self::U64 => "U64 LE",
        }
    }

    pub fn display(self, bytes: &[u8], width: usize) -> String {
        if matches!(self, Self::U8 | Self::U16 | Self::U32 | Self::U64) && bytes.len() <= 8 && bytes.len() == width {
            let mut value = [0; 8];
            value[..bytes.len()].copy_from_slice(bytes);
            return u64::from_le_bytes(value).to_string();
        }
        if self == Self::Utf8 && let Ok(text) = std::str::from_utf8(bytes)
            && !text.chars().any(|character| character.is_control())
        {
            return if bytes.len() < width { format!("{text} …") } else { text.to_owned() };
        }
        let mut value = bytes.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" ");
        if bytes.len() < width {
            value.push_str(" …");
        }
        value
    }
}

pub struct LivePattern {
    pub format: LiveFormat,
    pattern: BytePattern,
}

impl LivePattern {
    pub fn width(&self) -> usize { self.pattern.len() }
}

pub enum LiveComparison {
    Equal(LivePattern),
    Changed,
    Unchanged,
}

impl LiveComparison {
    fn matches(&self, before: &[u8], after: &[u8]) -> bool {
        match self {
            Self::Equal(value) => value.pattern.matches(after),
            Self::Changed => before != after,
            Self::Unchanged => before == after,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct LiveProgress {
    pub examined: u64,
    pub total: u64,
    pub read: u64,
    pub unreadable: u64,
    pub omitted: u64,
    pub unavailable: u64,
    pub matches: u64,
    pub refining: bool,
}

pub fn find_live(
    range: LiveRange,
    stop: LiveStop,
    probe: usize,
    pattern: LivePattern,
    cancel: &AtomicBool,
    mut fetch: impl FnMut(LiveRange) -> Result<LiveBlock>,
    mut update: impl FnMut(LiveProgress),
) -> Result<LiveMatches> {
    let width = pattern.width();
    ensure!(width as u64 <= range.length(), "The pattern is larger than the selected range");
    let mut writer = MatchesWriter::new()?;
    let mut progress = LiveProgress { total: range.length(), ..Default::default() };
    let mut last_update = Instant::now();
    let mut matcher = StreamMatcher::new(&pattern.pattern);
    let mut tail = Vec::new();
    update(progress);
    read_range(range, probe, cancel, &mut fetch, |block, gap| {
        let start = block.range.start();
        let origin = start - tail.len() as u64;
        let carried = tail.len();
        let mut bytes = std::mem::take(&mut tail);
        bytes.extend_from_slice(&block.bytes);
        let mut failure = None;
        let result = matcher.push(start, &bytes[carried..], cancel, |address| {
            let offset = (address - origin) as usize;
            let Some(value) = bytes.get(offset..offset + width) else {
                failure = Some(anyhow::anyhow!("The search returned an address outside its observed bytes"));
                return ControlFlow::Break(());
            };
            if let Err(error) = writer.add(address, 0, value) {
                failure = Some(error);
                return ControlFlow::Break(());
            }
            if last_update.elapsed() >= Duration::from_millis(100) {
                let examined = address - range.start() + width as u64;
                let read = progress.read + examined.saturating_sub(progress.examined);
                update(LiveProgress { examined, read, matches: writer.count, ..progress });
                last_update = Instant::now();
            }
            ControlFlow::Continue(())
        });
        if let Some(error) = failure { return Err(error); }
        let _ = result?;
        check_cancel(cancel)?;
        if gap != 0 {
            matcher.reset();
        } else {
            tail.extend_from_slice(&bytes[bytes.len().saturating_sub(width - 1)..]);
        }
        advance_progress(&mut progress, &block, gap)?;
        progress.examined = progress.read + progress.unreadable + progress.omitted;
        progress.matches = writer.count;
        if last_update.elapsed() >= Duration::from_millis(100) {
            update(progress);
            last_update = Instant::now();
        }
        Ok(())
    })?;
    check_cancel(cancel)?;
    update(progress);
    writer.finish(range, stop, pattern.format, width, progress, None)
}

pub fn refine_live(
    previous: &LiveMatches,
    stop: LiveStop,
    probe: usize,
    comparison: LiveComparison,
    cancel: &AtomicBool,
    mut fetch: impl FnMut(LiveRange) -> Result<LiveBlock>,
    mut update: impl FnMut(LiveProgress),
) -> Result<LiveMatches> {
    ensure!(stop.can_refine(previous.stop), "Resume and stop the same program before refining");
    let width = previous.width;
    if let LiveComparison::Equal(value) = &comparison {
        ensure!(value.format == previous.format && value.width() == width, "Use the same value format and width when refining");
    }
    let mut writer = MatchesWriter::new()?;
    let mut progress = LiveProgress { total: previous.progress.matches, refining: true, ..Default::default() };
    let mut last_update = Instant::now();
    update(progress);
    while progress.examined < progress.total {
        check_cancel(cancel)?;
        let records = previous.records(progress.examined, INDEX_BATCH)?;
        let mut remaining = records.as_slice();
        while let Some(first) = remaining.first() {
            check_cancel(cancel)?;
            let mut end = u128::from(first.address) + width as u128;
            let mut count = 1;
            for record in &remaining[1..] {
                let start = u128::from(record.address);
                let next_end = start + width as u128;
                if start > end || next_end - u128::from(first.address) > LIVE_BLOCK_BYTES as u128 {
                    break;
                }
                end = next_end;
                count += 1;
            }
            let range = LiveRange::new(first.address, (end - u128::from(first.address)) as u64)?;
            let before = previous.current_bytes(first.current, range.length() as usize)?;
            let mut observed = Vec::<Observed>::new();
            read_range(range, probe, cancel, &mut fetch, |block, gap| {
                advance_progress(&mut progress, &block, gap)?;
                if !block.bytes.is_empty() {
                    if let Some(last) = observed.last_mut()
                        && u128::from(last.start) + last.bytes.len() as u128 == u128::from(block.range.start())
                    {
                        last.bytes.extend_from_slice(&block.bytes);
                    } else {
                        observed.push(Observed { start: block.range.start(), bytes: block.bytes });
                    }
                }
                Ok(())
            })?;
            for record in &remaining[..count] {
                check_cancel(cancel)?;
                let offset = (record.address - first.address) as usize;
                ensure!(record.current.checked_sub(first.current) == Some(offset as u64),
                    "The stored memory result values do not match their addresses");
                if let Some(after) = observed_bytes(&observed, record, width) {
                    if comparison.matches(&before[offset..offset + width], after) {
                        writer.add(record.address, record.current, after)?;
                    }
                } else {
                    progress.unavailable += 1;
                }
                progress.examined += 1;
                progress.matches = writer.count;
                if last_update.elapsed() >= Duration::from_millis(100) {
                    update(progress);
                    last_update = Instant::now();
                }
            }
            remaining = &remaining[count..];
        }
    }
    check_cancel(cancel)?;
    update(progress);
    writer.finish(previous.range, stop, previous.format, width, progress, Some(previous))
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "Live memory operation canceled");
    Ok(())
}

fn read_range(
    range: LiveRange,
    probe: usize,
    cancel: &AtomicBool,
    fetch: &mut impl FnMut(LiveRange) -> Result<LiveBlock>,
    mut on_block: impl FnMut(LiveBlock, u64) -> Result<()>,
) -> Result<()> {
    ensure!((1..=LIVE_BLOCK_BYTES).contains(&probe), "The memory probe is outside the block budget");
    let origin = u128::from(range.start());
    let mut at = origin;
    let mut recovering = false;
    while at < range.end_exclusive() {
        check_cancel(cancel)?;
        let budget = if recovering { probe } else { LIVE_BLOCK_BYTES };
        let end = (at + budget as u128).min(range.end_exclusive());
        let request = LiveRange::new(at as u64, (end - at) as u64)?;
        let block = fetch(request)?;
        ensure!(block.range == request && block.bytes.len() as u64 <= request.length(), "Unexpected live memory block");
        let known_end = at + block.bytes.len() as u128;
        let reported = u128::from(block.unreadable);
        let uncertain = known_end < end && (reported == 0 || reported == end - known_end);
        let next = if reported != 0 && !uncertain {
            (known_end + reported).min(range.end_exclusive())
        } else if known_end == end {
            end
        } else {
            let boundary = origin + ((known_end - origin) / probe as u128 + 1) * probe as u128;
            boundary.min(end)
        };
        recovering = uncertain || (recovering && block.bytes.is_empty());
        on_block(block, (next - known_end) as u64)?;
        at = next;
    }
    Ok(())
}

fn advance_progress(progress: &mut LiveProgress, block: &LiveBlock, gap: u64) -> Result<()> {
    progress.read = progress.read.checked_add(block.bytes.len() as u64).context("The memory read counter overflowed")?;
    let unreadable = gap.min(block.unreadable);
    progress.unreadable = progress.unreadable.checked_add(unreadable).context("The unreadable byte counter overflowed")?;
    progress.omitted = progress.omitted.checked_add(gap - unreadable).context("The unknown byte counter overflowed")?;
    Ok(())
}

struct Observed {
    start: u64,
    bytes: Vec<u8>,
}

fn observed_bytes<'a>(observed: &'a [Observed], record: &Record, width: usize) -> Option<&'a [u8]> {
    let region = observed.get(observed.partition_point(|region| region.start <= record.address).checked_sub(1)?)?;
    let offset = usize::try_from(record.address - region.start).ok()?;
    region.bytes.get(offset..offset.checked_add(width)?)
}
