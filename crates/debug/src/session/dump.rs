use std::mem;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::PreparedDump;

const BLOCK_BYTES: u64 = (MAX_FRAME_BYTES / 2) as u64;
const MAX_DAP_INTEGER: i128 = 9_007_199_254_740_991;
static NEXT_DUMP: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DumpId(u64);

#[derive(Clone, Copy)]
pub struct DumpProgress {
    pub address: u64,
    pub offset: i64,
    pub length: u64,
    pub written: u64,
}

pub struct DumpChunk {
    pub(crate) id: DumpId,
    pub file_offset: u64,
    pub bytes: Vec<u8>,
}

enum Stage {
    Ready,
    Requested { seq: u64, count: u64 },
    Read(DumpChunk),
    Writing(u64),
    Failed(String),
}

pub(super) struct Dump {
    id: DumpId,
    context: ContextId,
    reference: u64,
    progress: DumpProgress,
    stage: Stage,
}

impl Session {
    fn dump_context(&self) -> Result<ContextId> {
        ensure!(self.capabilities.supports_read_memory_request, "This adapter cannot read memory");
        ensure!(self.launch_accepted && self.configured && self.control.is_none(), "Wait for a live stop");
        let stop = self.active_stop().context("The target is not stopped")?;
        ensure!(stop.all_threads, "All threads must be stopped to save memory");
        stop.active_frame().context("Select a live frame")?;
        Ok(ContextId { stop: stop.id, generation: stop.generation })
    }

    pub fn can_dump_memory(&self) -> bool {
        self.dump_context().is_ok() && !self.live_memory.busy()
    }

    pub fn begin_memory_dump(&mut self, reference: u64, offset: i64, length: u64) -> Result<DumpId> {
        let context = self.dump_context()?;
        ensure!(!self.live_memory.busy(), "Live Memory is busy");
        ensure!(self.dump.as_ref().is_none_or(|dump| matches!(dump.stage, Stage::Failed(_))),
            "A memory dump is already in progress");
        ensure!(length > 0, "Enter a positive byte count");
        let address = reference.checked_add_signed(offset).context("The start address overflows")?;
        address.checked_add(length - 1).context("The end address overflows")?;
        let last_block = (length - 1) / BLOCK_BYTES * BLOCK_BYTES;
        let initial = i128::from(offset);
        ensure!(initial >= -MAX_DAP_INTEGER && initial + i128::from(last_block) <= MAX_DAP_INTEGER,
            "The range exceeds the adapter's offset limits");

        let id = DumpId(NEXT_DUMP.fetch_add(1, Ordering::Relaxed));
        self.dump = Some(Dump {
            id, context, reference, progress: DumpProgress { address, offset, length, written: 0 },
            stage: Stage::Ready,
        });
        Ok(id)
    }

    pub(super) fn dump_busy(&self) -> bool {
        self.dump.as_ref().is_some_and(|dump| !matches!(dump.stage, Stage::Failed(_)))
    }

    pub fn memory_dump_progress(&self, id: DumpId) -> Result<DumpProgress> {
        let dump = self.dump.as_ref().filter(|dump| dump.id == id).context("This memory dump is no longer active")?;
        if let Stage::Failed(error) = &dump.stage {
            anyhow::bail!("{error}");
        }
        ensure!(self.dump_context()? == dump.context, "The active debug frame changed");
        Ok(dump.progress)
    }

    pub fn request_dump_chunk(&mut self, id: DumpId) -> Result<()> {
        let progress = self.memory_dump_progress(id)?;
        let dump = self.dump.as_mut().unwrap();
        ensure!(matches!(dump.stage, Stage::Ready), "A memory dump block is pending");
        ensure!(progress.written < progress.length, "The memory range has already been read");
        let count = (progress.length - progress.written).min(BLOCK_BYTES);
        let offset = i64::try_from(i128::from(progress.offset) + i128::from(progress.written))?;
        let reference = format!("{:#x}", dump.reference);
        dump.stage = Stage::Requested { seq: self.next, count };
        self.request("readMemory", json!({"memoryReference":reference,"offset":offset,"count":count}), Request::Dump(id));
        Ok(())
    }

    pub(super) fn receive_dump_chunk(&mut self, id: DumpId, seq: u64, message: Value) {
        let Ok(progress) = self.memory_dump_progress(id) else { return };
        let dump = self.dump.as_mut().unwrap();
        let Stage::Requested { seq: pending, count } = dump.stage else { return };
        if seq == pending {
            let address = progress.address + progress.written;
            dump.stage = match decode_block(address, count, &message) {
                Ok(bytes) => Stage::Read(DumpChunk { id, file_offset: progress.written, bytes }),
                Err(error) => Stage::Failed(format!("{error:#}")),
            };
        }
    }

    pub fn take_dump_chunk(&mut self, id: DumpId) -> Result<Option<DumpChunk>> {
        self.memory_dump_progress(id)?;
        let dump = self.dump.as_mut().unwrap();
        if !matches!(dump.stage, Stage::Read(_)) {
            return Ok(None);
        }
        let Stage::Read(chunk) = mem::replace(&mut dump.stage, Stage::Ready) else { unreachable!() };
        dump.stage = Stage::Writing(chunk.bytes.len() as u64);
        Ok(Some(chunk))
    }

    pub fn dump_chunk_written(&mut self, id: DumpId) -> Result<DumpProgress> {
        self.memory_dump_progress(id)?;
        let dump = self.dump.as_mut().unwrap();
        let Stage::Writing(count) = dump.stage else { anyhow::bail!("No memory dump block awaits writing") };
        dump.progress.written += count;
        dump.stage = Stage::Ready;
        Ok(dump.progress)
    }

    pub fn publish_memory_dump(&mut self, id: DumpId, file: PreparedDump) -> Result<(DumpProgress, PathBuf)> {
        let progress = self.memory_dump_progress(id)?;
        ensure!(progress.written == progress.length && file.matches(id, progress.length), "The memory dump is incomplete");
        self.dump = None;
        Ok((progress, file.publish()?))
    }

    pub fn cancel_memory_dump(&mut self, id: DumpId) {
        if self.dump.as_ref().is_some_and(|dump| dump.id == id) {
            self.invalidate_dump("Memory dump canceled");
            self.dump = None;
        }
    }

    pub(super) fn invalidate_dump(&mut self, reason: &str) {
        let Some(dump) = &mut self.dump else { return };
        if matches!(dump.stage, Stage::Failed(_)) {
            return;
        }
        if let Stage::Requested { seq, .. } = dump.stage {
            self.requests.remove(&seq);
            self.outgoing.retain(|message| message["seq"].as_u64() != Some(seq));
        }
        dump.stage = Stage::Failed(reason.into());
    }
}

fn decode_block(address: u64, count: u64, message: &Value) -> Result<Vec<u8>> {
    ensure!(message["command"] == "readMemory", "The adapter replied with a different command");
    ensure!(message["success"].as_bool() == Some(true), "readMemory: {}",
        message["message"].as_str().unwrap_or("Adapter rejected the request"));
    let body = &message["body"];
    let actual = body["address"].as_str().and_then(module_base).context("The adapter returned no numeric address")?;
    ensure!(actual == address, "The adapter returned {actual:#x}, expected {address:#x}");
    if let Some(unreadable) = body.get("unreadableBytes") {
        let unreadable = unreadable.as_u64().context("The adapter returned an invalid unreadable byte count")?;
        ensure!(unreadable == 0, "Memory at {address:#x} includes {unreadable} unreadable bytes");
    }
    let text = body["data"].as_str().context("The adapter returned no memory data")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(text).context("The adapter returned invalid memory data")?;
    ensure!(bytes.len() as u64 == count, "The adapter returned {} of {count} bytes at {address:#x}", bytes.len());
    Ok(bytes)
}
