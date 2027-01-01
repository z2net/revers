use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use serde_json::Value;

use crate::binding::module_base;
use crate::transport::MAX_FRAME_BYTES;

pub const LIVE_ROW_BYTES: usize = 16;
pub const LIVE_BLOCK_BYTES: usize = MAX_FRAME_BYTES / 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveRange {
    start: u64,
    length: u64,
}

impl LiveRange {
    pub fn new(start: u64, length: u64) -> Result<Self> {
        ensure!(length > 0, "Enter a positive byte count");
        start.checked_add(length - 1).context("The end address overflows")?;
        Ok(Self { start, length })
    }

    pub fn start(self) -> u64 { self.start }

    pub fn length(self) -> u64 { self.length }

    pub fn contains(self, other: Self) -> bool {
        other.start.checked_sub(self.start)
            .is_some_and(|offset| offset < self.length && other.length <= self.length - offset)
    }

    pub fn end_exclusive(self) -> u128 { u128::from(self.start) + u128::from(self.length) }
}

pub struct LiveBlock {
    pub range: LiveRange,
    pub bytes: Vec<u8>,
    pub unreadable: u64,
}

impl LiveBlock {
    pub fn unreadable_in_range(&self) -> u64 {
        self.unreadable.min(self.range.length - self.bytes.len() as u64)
    }

    pub fn omitted(&self) -> u64 {
        self.range.length - self.bytes.len() as u64 - self.unreadable_in_range()
    }
}

pub(crate) fn decode_live_block(range: LiveRange, message: &Value) -> Result<LiveBlock> {
    ensure!(message["command"] == "readMemory", "The adapter replied with a different command");
    ensure!(message["success"].as_bool() == Some(true), "readMemory: {}",
        message["message"].as_str().unwrap_or("Adapter rejected the request"));
    let body = &message["body"];
    let address = body["address"].as_str().and_then(module_base).context("The adapter returned no numeric address")?;
    ensure!(address == range.start, "The adapter returned {address:#x}, expected {:#x}", range.start);
    let bytes = match body.get("data") {
        Some(data) => base64::engine::general_purpose::STANDARD
            .decode(data.as_str().context("The adapter returned an invalid memory payload")?)
            .context("The adapter returned invalid memory data")?,
        None => Vec::new(),
    };
    ensure!(bytes.len() as u64 <= range.length, "The adapter exceeded the requested memory range");
    let unreadable = match body.get("unreadableBytes") {
        Some(value) => value.as_u64().context("The adapter returned an invalid unreadable byte count")?,
        None => 0,
    };
    Ok(LiveBlock { range, bytes, unreadable })
}
