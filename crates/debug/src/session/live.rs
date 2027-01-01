use std::sync::atomic::{AtomicU64, Ordering};

use async_channel::Sender;

use super::*;
use crate::live::{LIVE_BLOCK_BYTES, LiveBlock, LiveRange, decode_live_block};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveStop {
    session: u64,
    pub number: u64,
    execution_epoch: u64,
}

impl LiveStop {
    pub fn same_session(self, other: Self) -> bool { self.session == other.session }

    pub fn can_refine(self, previous: Self) -> bool {
        self.same_session(previous) && self.number > previous.number && self.execution_epoch >= previous.number
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveReadId(u64);

pub(super) struct LiveMemory {
    session: u64,
    operation: Option<Operation>,
}

struct Operation {
    id: LiveReadId,
    stop: LiveStop,
    scope: LiveRange,
    pending: Option<Pending>,
}

struct Pending {
    seq: u64,
    range: LiveRange,
    reply: Sender<Result<LiveBlock>>,
}

impl Default for LiveMemory {
    fn default() -> Self {
        Self { session: NEXT_ID.fetch_add(1, Ordering::Relaxed), operation: None }
    }
}

impl LiveMemory {
    pub(super) fn busy(&self) -> bool { self.operation.is_some() }
}

impl Session {
    pub fn live_stop(&self) -> Result<LiveStop> {
        ensure!(self.capabilities.supports_read_memory_request, "This adapter cannot read memory");
        ensure!(self.launch_accepted && self.configured && self.control.is_none(), "Wait for a live stop");
        let stop = self.active_stop().context("The target is not stopped")?;
        ensure!(stop.all_threads, "All threads must be stopped to read live memory");
        Ok(LiveStop { session: self.live_memory.session, number: stop.id, execution_epoch: self.execution_epoch })
    }

    pub fn start_live_memory(&mut self, scope: LiveRange) -> Result<(LiveReadId, LiveStop)> {
        let stop = self.live_stop()?;
        ensure!(!self.live_memory.busy() && !self.dump_busy(), "A memory operation is already in progress");
        ensure!(!self.requests.values().any(|(_, request)| matches!(request,
            Request::Memory(key, ..) if key.stop == stop.number)), "A PC memory read is already in progress");
        let id = LiveReadId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        self.live_memory.operation = Some(Operation { id, stop, scope, pending: None });
        Ok((id, stop))
    }

    pub fn request_live_memory(&mut self, id: LiveReadId, range: LiveRange, reply: Sender<Result<LiveBlock>>) -> Result<()> {
        let stop = self.live_stop()?;
        let operation = self.live_memory.operation.as_mut().filter(|op| op.id == id && op.stop.number == stop.number)
            .context("The live memory operation is stale")?;
        ensure!(operation.pending.is_none(), "A live memory block is already pending");
        ensure!(operation.scope.contains(range), "Memory read exceeds the selected range");
        ensure!(range.length() <= LIVE_BLOCK_BYTES as u64, "Memory read exceeds the adapter message budget");
        operation.pending = Some(Pending { seq: self.next, range, reply });
        self.request("readMemory", json!({
            "memoryReference":format!("{:#x}", range.start()),"offset":0,"count":range.length()
        }), Request::LiveMemory(id));
        Ok(())
    }

    pub fn finish_live_memory(&mut self, id: LiveReadId) -> Result<LiveStop> {
        let stop = self.live_stop()?;
        let operation = self.live_memory.operation.as_ref().filter(|op| op.id == id && op.stop.number == stop.number)
            .context("The live memory operation is stale")?;
        ensure!(operation.pending.is_none(), "A live memory block is already pending");
        self.live_memory.operation = None;
        Ok(stop)
    }

    pub fn cancel_live_memory(&mut self, id: LiveReadId) {
        if self.live_memory.operation.as_ref().is_some_and(|operation| operation.id == id) {
            self.invalidate_live_memory("Live memory operation canceled");
        }
    }

    pub(super) fn receive_live_memory(&mut self, id: LiveReadId, seq: u64, message: Value) {
        let Ok(stop) = self.live_stop() else { return };
        let Some(operation) = self.live_memory.operation.as_mut()
            .filter(|op| op.id == id && op.stop.number == stop.number)
        else { return };
        if operation.pending.as_ref().is_some_and(|pending| pending.seq == seq) {
            let pending = operation.pending.take().unwrap();
            let _ = pending.reply.try_send(decode_live_block(pending.range, &message));
        }
    }

    pub(super) fn invalidate_live_memory(&mut self, reason: &str) {
        if let Some(pending) = self.live_memory.operation.take().and_then(|op| op.pending) {
            self.requests.remove(&pending.seq);
            self.outgoing.retain(|message| message["seq"].as_u64() != Some(pending.seq));
            let _ = pending.reply.try_send(Err(anyhow::anyhow!("{reason}")));
        }
    }
}
