use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender, bounded};

use crate::{LiveBlock, LiveComparison, LiveMatches, LivePattern, LiveProgress, LiveRange, LiveStop, find_live, refine_live};

pub enum LiveWork {
    Browse(LiveRange),
    Find { range: LiveRange, probe: usize, pattern: LivePattern },
    Refine { previous: Arc<LiveMatches>, probe: usize, comparison: LiveComparison },
}

pub enum LiveOutput {
    Page(LiveBlock),
    Matches(Arc<LiveMatches>),
}

pub enum LiveEvent {
    Read(LiveRange, Sender<Result<LiveBlock>>),
    Progress(LiveProgress),
    Finished(Result<LiveOutput>),
}

impl LiveWork {
    pub fn worker(self, stop: LiveStop, cancel: Arc<AtomicBool>) -> (impl FnOnce() + Send, Receiver<LiveEvent>) {
        let (events, receiver) = bounded(1);
        let run = move || {
            let fetch = |range| {
                let (reply, result) = bounded(1);
                events.send_blocking(LiveEvent::Read(range, reply)).map_err(|_| anyhow::anyhow!("Live Memory closed"))?;
                result.recv_blocking().context("Live memory read ended without a reply")?
            };
            let update = |progress| {
                let _ = events.try_send(LiveEvent::Progress(progress));
            };
            let result = match self {
                Self::Browse(range) => fetch(range).map(LiveOutput::Page),
                Self::Find { range, probe, pattern } => find_live(range, stop, probe, pattern, &cancel, fetch, update)
                    .map(|hits| LiveOutput::Matches(Arc::new(hits))),
                Self::Refine { previous, probe, comparison } => refine_live(&previous, stop, probe, comparison, &cancel, fetch, update)
                    .map(|hits| LiveOutput::Matches(Arc::new(hits))),
            };
            let _ = events.send_blocking(LiveEvent::Finished(result));
        };
        (run, receiver)
    }
}
