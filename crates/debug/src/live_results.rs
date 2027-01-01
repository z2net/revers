use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};

use crate::{LIVE_BLOCK_BYTES, LIVE_ROW_BYTES, LiveFormat, LiveProgress, LiveRange, LiveStop};

pub(crate) const RECORD_BYTES: usize = 24;
pub(crate) const INDEX_BATCH: usize = LIVE_BLOCK_BYTES / RECORD_BYTES;

pub struct LiveMatch {
    pub address: u64,
    pub previous: Option<Vec<u8>>,
    pub current: Vec<u8>,
}

pub struct LiveValuePage {
    pub index: u64,
    pub offset: usize,
    pub value: LiveMatch,
}

pub struct LiveMatches {
    rows: StoredBytes,
    current: Arc<StoredBytes>,
    previous: Option<Arc<StoredBytes>>,
    pub range: LiveRange,
    pub stop: LiveStop,
    pub format: LiveFormat,
    pub width: usize,
    pub progress: LiveProgress,
}

impl LiveMatches {
    pub fn page(&self, first: u64, count: usize) -> Result<Vec<LiveMatch>> {
        let previews = self.width.min(LIVE_ROW_BYTES);
        self.records(first, count)?.iter().map(|record| self.read_value(record, 0, previews)).collect()
    }

    pub fn value_page(&self, index: u64, offset: usize) -> Result<LiveValuePage> {
        ensure!(offset < self.width, "Start byte is outside the memory value");
        let records = self.records(index, 1)?;
        let record = records.first().context("No memory result at this position")?;
        let value = self.read_value(record, offset, LIVE_ROW_BYTES.min(self.width - offset))?;
        Ok(LiveValuePage { index, offset, value })
    }

    fn read_value(&self, record: &Record, offset: usize, count: usize) -> Result<LiveMatch> {
        let read = |file: &StoredBytes, at: u64| {
            file.read(at.checked_add(offset as u64).context("The memory value offset overflows")?, count)
        };
        let previous = self.previous.as_ref().map(|file| read(file, record.previous)).transpose()?;
        let current = read(&self.current, record.current)?;
        Ok(LiveMatch { address: record.address, previous, current })
    }

    pub(crate) fn records(&self, first: u64, count: usize) -> Result<Vec<Record>> {
        ensure!(count <= INDEX_BATCH, "Too many memory search records requested");
        let count = self.progress.matches.saturating_sub(first).min(count as u64) as usize;
        if count == 0 {
            return Ok(Vec::new());
        }
        let position = first.checked_mul(RECORD_BYTES as u64).context("The memory search index overflows")?;
        let bytes = self.rows.read(position, count * RECORD_BYTES)?;
        Ok(bytes.chunks_exact(RECORD_BYTES).map(Record::decode).collect())
    }

    pub(crate) fn current_bytes(&self, offset: u64, count: usize) -> Result<Vec<u8>> {
        self.current.read(offset, count)
    }
}

pub(crate) struct Record {
    pub address: u64,
    pub previous: u64,
    pub current: u64,
}

impl Record {
    fn decode(bytes: &[u8]) -> Self {
        Self {
            address: u64::from_le_bytes(bytes[..8].try_into().unwrap()),
            previous: u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
            current: u64::from_le_bytes(bytes[16..].try_into().unwrap()),
        }
    }
}

struct StoredBytes(Mutex<File>);

impl StoredBytes {
    fn read(&self, offset: u64, count: usize) -> Result<Vec<u8>> {
        ensure!(count <= LIVE_BLOCK_BYTES, "The memory search read exceeds its buffer budget");
        offset.checked_add(count as u64).context("The memory search data offset overflows")?;
        let mut file = self.0.lock().map_err(|_| anyhow::anyhow!("The memory search file is no longer available"))?;
        file.seek(SeekFrom::Start(offset)).context("Cannot seek in the memory search results")?;
        let mut bytes = vec![0; count];
        file.read_exact(&mut bytes).context("Cannot read the memory search results")?;
        Ok(bytes)
    }
}

struct Run {
    address: u64,
    end: u128,
    offset: u64,
}

pub(crate) struct MatchesWriter {
    rows: BufWriter<File>,
    current: BufWriter<File>,
    run: Option<Run>,
    last_address: Option<u64>,
    bytes_written: u64,
    pub count: u64,
}

impl MatchesWriter {
    pub(crate) fn new() -> Result<Self> {
        let rows = tempfile::tempfile().context("Cannot create the temporary memory result index")?;
        let current = tempfile::tempfile().context("Cannot create temporary memory result values")?;
        Ok(Self {
            rows: BufWriter::new(rows), current: BufWriter::new(current), run: None,
            last_address: None, bytes_written: 0, count: 0,
        })
    }

    pub(crate) fn add(&mut self, address: u64, previous: u64, bytes: &[u8]) -> Result<()> {
        ensure!(self.last_address.is_none_or(|last| address > last), "Memory search results are out of address order");
        let count = self.count.checked_add(1).context("Too many memory search results")?;
        count.checked_mul(RECORD_BYTES as u64).context("The memory search index is too large")?;
        let end = u128::from(address) + bytes.len() as u128;
        let (offset, reused) = if let Some(run) = &self.run
            && u128::from(address) <= run.end
        {
            let offset = run.offset.checked_add(address - run.address).context("The memory result offset overflows")?;
            let reused = (run.end - u128::from(address)).min(bytes.len() as u128) as usize;
            (offset, reused)
        } else {
            self.run = Some(Run { address, end, offset: self.bytes_written });
            (self.bytes_written, 0)
        };
        let suffix = &bytes[reused..];
        let total = self.bytes_written.checked_add(suffix.len() as u64).context("Memory search data is too large")?;
        self.current.write_all(suffix).context("Cannot write temporary memory values")?;

        let mut row = [0; RECORD_BYTES];
        row[..8].copy_from_slice(&address.to_le_bytes());
        row[8..16].copy_from_slice(&previous.to_le_bytes());
        row[16..].copy_from_slice(&offset.to_le_bytes());
        self.rows.write_all(&row).context("Cannot write the temporary memory result index")?;
        let run = self.run.as_mut().unwrap();
        run.end = run.end.max(end);
        self.last_address = Some(address);
        self.bytes_written = total;
        self.count = count;
        Ok(())
    }

    pub(crate) fn finish(self, range: LiveRange, stop: LiveStop, format: LiveFormat, width: usize,
        progress: LiveProgress, previous: Option<&LiveMatches>,
    ) -> Result<LiveMatches> {
        let rows = self.rows.into_inner().map_err(|error| error.into_error()).context("Cannot flush the memory result index")?;
        let current = self.current.into_inner().map_err(|error| error.into_error()).context("Cannot flush memory result values")?;
        let previous = previous.map(|set| set.current.clone());
        Ok(LiveMatches {
            rows: StoredBytes(Mutex::new(rows)), current: Arc::new(StoredBytes(Mutex::new(current))),
            previous, range, stop, format, width, progress,
        })
    }
}
