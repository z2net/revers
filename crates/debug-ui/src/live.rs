mod render;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use revers_debug::{
    LIVE_BLOCK_BYTES, LIVE_ROW_BYTES, LiveBlock, LiveComparison, LiveEvent, LiveFormat, LiveMatch, LiveMatches,
    LiveOutput, LiveProgress, LiveRange, LiveReadId, LiveStop, LiveValuePage, LiveWork,
};

use super::*;

const ROW_HEIGHT: f32 = 23.;

#[derive(Clone, Copy)]
struct View {
    scope: LiveRange,
    offset: u64,
    page_bytes: usize,
    first_page_bytes: u64,
    highlight: Option<LiveRange>,
}

impl View {
    fn page(self) -> Result<LiveRange, anyhow::Error> {
        let page_bytes = if self.offset == 0 { self.first_page_bytes } else { self.page_bytes as u64 };
        let length = (self.scope.length() - self.offset).min(page_bytes);
        LiveRange::new(self.scope.start() + self.offset, length)
    }

    fn adjacent(mut self, forward: bool) -> Option<Self> {
        if forward {
            let page_bytes = if self.offset == 0 { self.first_page_bytes } else { self.page_bytes as u64 };
            self.offset = self.offset.checked_add(page_bytes)?;
            (self.offset < self.scope.length()).then_some(self)
        } else if self.offset != 0 {
            self.offset = self.offset.saturating_sub(self.page_bytes as u64);
            Some(self)
        } else { None }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    Equal,
    Changed,
    Unchanged,
}

struct Job {
    id: LiveReadId,
    stop: LiveStop,
    view: Option<View>,
    cancel: Arc<AtomicBool>,
    progress: Option<LiveProgress>,
}

struct Results {
    set: Arc<LiveMatches>,
    first: u64,
    rows: Vec<LiveMatch>,
    pending: bool,
    detail: Option<LiveValuePage>,
}

pub(super) struct LiveMemory {
    pub(super) scroll: ScrollHandle,
    toggle_focus: FocusHandle,
    expanded: bool,
    address: Entity<InputState>,
    length: Entity<InputState>,
    query: Entity<InputState>,
    format: LiveFormat,
    compare: Compare,
    view: Option<(View, LiveBlock, LiveStop)>,
    job: Option<Job>,
    results: Option<Results>,
    status: String,
}

impl LiveMemory {
    pub(super) fn new(window: &mut Window, cx: &mut Context<DebugPanel>) -> Self {
        Self {
            scroll: ScrollHandle::new(), toggle_focus: cx.focus_handle(), expanded: false,
            address: cx.new(|cx| InputState::new(window, cx).placeholder("0x…")),
            length: cx.new(|cx| InputState::new(window, cx).placeholder("Bytes")),
            query: cx.new(|cx| InputState::new(window, cx).placeholder("Value")),
            format: LiveFormat::Hex, compare: Compare::Equal, view: None, job: None, results: None,
            status: String::new(),
        }
    }

    fn rows_per_page(&self) -> usize {
        ((self.scroll.bounds().size.height.as_f32() / ROW_HEIGHT) as usize).clamp(1, LIVE_BLOCK_BYTES / LIVE_ROW_BYTES)
    }

    fn page_bytes(&self) -> usize { self.rows_per_page() * LIVE_ROW_BYTES }

    fn range(&self, cx: &App) -> anyhow::Result<LiveRange> {
        let address = self.address.read(cx).value();
        let digits = address.trim().strip_prefix("0x").or_else(|| address.trim().strip_prefix("0X"))
            .context("Enter a hexadecimal runtime address")?;
        let start = u64::from_str_radix(digits, 16).context("Enter a hexadecimal runtime address")?;
        let length = self.length.read(cx).value().trim().parse().context("Enter a byte count")?;
        LiveRange::new(start, length)
    }
}

impl Drop for LiveMemory {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl DebugPanel {
    pub fn show_live_memory_from_keyboard(&mut self, cx: &mut Context<Self>) {
        if self.current_live_stop().is_ok() && !self.live.expanded {
            self.live.expanded = true;
            cx.notify();
        }
    }

    pub fn refine_live_memory_from_keyboard(&mut self, cx: &mut Context<Self>) {
        if self.live.expanded && self.live.job.is_none() && self.current_live_stop().is_ok_and(|stop| {
            self.live.results.as_ref().is_some_and(|results| stop.can_refine(results.set.stop))
        }) {
            self.refine_live(cx);
        }
    }

    fn current_live_stop(&self) -> anyhow::Result<LiveStop> {
        ensure!(self.historical.is_none(), "Select the live stop to read memory");
        ensure!(self.connection.is_some(), "Launch your program to read its memory");
        self.session.as_ref().context("Launch your program to read its memory")?.live_stop()
    }

    fn use_live_pc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(reference) = self.session.as_ref().and_then(Session::active_stop).and_then(|stop| stop.active_frame())
            .and_then(|frame| frame.instruction_pointer_reference.as_ref())
        {
            self.live.address.update(cx, |input, cx| input.set_value(reference.clone(), window, cx));
        }
    }

    fn browse_live(&mut self, cx: &mut Context<Self>) {
        let page_bytes = self.live.page_bytes();
        match self.live.range(cx) {
            Ok(scope) => self.show_live_view(View {
                scope, offset: 0, page_bytes, first_page_bytes: page_bytes as u64, highlight: None,
            }, cx),
            Err(error) => self.live_error(error, cx),
        }
    }

    fn show_live_view(&mut self, view: View, cx: &mut Context<Self>) {
        match view.page() {
            Ok(page) => self.start_live_work(view.scope, LiveWork::Browse(page), Some(view), cx),
            Err(error) => self.live_error(error, cx),
        }
    }

    fn find_live(&mut self, cx: &mut Context<Self>) {
        let work = (|| {
            let range = self.live.range(cx)?;
            let pattern = self.live.format.parse(&self.live.query.read(cx).value())?;
            ensure!(pattern.width() as u64 <= range.length(), "The pattern is larger than the selected range");
            Ok::<_, anyhow::Error>((range, LiveWork::Find { range, probe: self.live.page_bytes(), pattern }))
        })();
        match work {
            Ok((range, work)) => self.start_live_work(range, work, None, cx),
            Err(error) => self.live_error(error, cx),
        }
    }

    fn refine_live(&mut self, cx: &mut Context<Self>) {
        let work = (|| {
            let stop = self.current_live_stop()?;
            let previous = self.live.results.as_ref().context("Find values before refining")?.set.clone();
            ensure!(stop.can_refine(previous.stop), "Resume and stop the same program before refining");
            let comparison = match self.live.compare {
                Compare::Equal => {
                    let value = previous.format.parse(&self.live.query.read(cx).value())?;
                    ensure!(value.width() == previous.width, "Use the same value width when refining");
                    LiveComparison::Equal(value)
                }
                Compare::Changed => LiveComparison::Changed,
                Compare::Unchanged => LiveComparison::Unchanged,
            };
            Ok::<_, anyhow::Error>((previous.range, LiveWork::Refine { previous, probe: self.live.page_bytes(), comparison }))
        })();
        match work {
            Ok((scope, work)) => self.start_live_work(scope, work, None, cx),
            Err(error) => self.live_error(error, cx),
        }
    }

    fn goto_live_match(&mut self, address: u64, cx: &mut Context<Self>) {
        let result = (|| {
            let stop = self.current_live_stop()?;
            let set = &self.live.results.as_ref().context("No memory search results")?.set;
            ensure!(stop.same_session(set.stop), "The memory search belongs to another session");
            let highlight = LiveRange::new(address, set.width as u64)?;
            ensure!(set.range.contains(highlight), "The result is outside its original range");
            let page_bytes = self.live.page_bytes();
            let offset = address - set.range.start();
            let remainder = offset % page_bytes as u64;
            let first_page_bytes = if remainder == 0 { page_bytes as u64 } else { remainder };
            Ok::<_, anyhow::Error>(View { scope: set.range, offset, page_bytes, first_page_bytes, highlight: Some(highlight) })
        })();
        match result {
            Ok(view) => self.show_live_view(view, cx),
            Err(error) => self.live_error(error, cx),
        }
    }

    fn start_live_work(&mut self, scope: LiveRange, work: LiveWork, view: Option<View>, cx: &mut Context<Self>) {
        if self.live.job.is_some() {
            return;
        }
        let started = self.current_live_stop().and_then(|_| self.session.as_mut().unwrap().start_live_memory(scope));
        let (id, stop) = match started {
            Ok(started) => started,
            Err(error) => return self.live_error(error, cx),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let (run, events) = work.worker(stop, cancel.clone());
        if let Err(error) = std::thread::Builder::new().name("revers-live-memory".into()).spawn(run) {
            self.session.as_mut().unwrap().cancel_live_memory(id);
            return self.live_error(anyhow::Error::new(error).context("Cannot start the live memory worker"), cx);
        }
        self.live.job = Some(Job { id, stop, view, cancel, progress: None });
        self.live.status.clear();
        cx.spawn(async move |entity, cx| {
            while let Ok(event) = events.recv().await {
                if !entity.update(cx, |panel, cx| panel.live_event(id, event, cx)).unwrap_or(false) {
                    break;
                }
            }
        }).detach();
        cx.notify();
    }

    fn live_event(&mut self, id: LiveReadId, event: LiveEvent, cx: &mut Context<Self>) -> bool {
        if self.live.job.as_ref().is_none_or(|job| job.id != id) {
            return false;
        }
        match event {
            LiveEvent::Read(range, reply) => {
                let result = self.current_live_stop().and_then(|_| {
                    self.session.as_mut().unwrap().request_live_memory(id, range, reply.clone())
                });
                if let Err(error) = result { let _ = reply.try_send(Err(error)); }
                self.flush();
                self.refresh_live(cx);
            }
            LiveEvent::Progress(progress) => {
                self.live.job.as_mut().unwrap().progress = Some(progress);
                cx.notify();
            }
            LiveEvent::Finished(result) => {
                let job = self.live.job.take().unwrap();
                let result = result.and_then(|outcome| {
                    self.current_live_stop()?;
                    self.session.as_mut().unwrap().finish_live_memory(id)?;
                    Ok(outcome)
                });
                match result {
                    Ok(LiveOutput::Page(page)) => {
                        let view = job.view.unwrap();
                        if view.highlight.is_some() {
                            self.live.scroll.set_offset(point(px(0.), px(0.)));
                        }
                        self.live.view = Some((view, page, job.stop));
                    }
                    Ok(LiveOutput::Matches(set)) => {
                        self.live.results = Some(Results { set, first: 0, rows: Vec::new(), pending: false, detail: None });
                        self.result_page(0, cx);
                    }
                    Err(error) => {
                        if let Some(session) = self.session.as_mut() { session.cancel_live_memory(id); }
                        self.live_error(error, cx);
                    }
                }
                cx.notify();
                return false;
            }
        }
        self.live.job.is_some()
    }

    fn result_page(&mut self, first: u64, cx: &mut Context<Self>) {
        let count = self.live.rows_per_page();
        let Some(results) = &mut self.live.results else { return };
        if results.pending {
            return;
        }
        results.pending = true;
        results.detail = None;
        let set = results.set.clone();
        let from = set.clone();
        let task = cx.background_spawn(async move { from.page(first, count) });
        cx.spawn(async move |entity, cx| {
            let data = task.await;
            let _ = entity.update(cx, |panel, cx| {
                let Some(results) = panel.live.results.as_mut().filter(|results| Arc::ptr_eq(&results.set, &set)) else {
                    return;
                };
                results.pending = false;
                match data {
                    Ok(rows) => { results.first = first; results.rows = rows; }
                    Err(error) => panel.live_error(error, cx),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn result_value_page(&mut self, index: u64, offset: usize, cx: &mut Context<Self>) {
        let Some(results) = &mut self.live.results else { return };
        if results.pending { return }
        results.pending = true;
        let set = results.set.clone();
        let reading = set.clone();
        let task = cx.background_spawn(async move { reading.value_page(index, offset) });
        cx.spawn(async move |entity, cx| {
            let data = task.await;
            let _ = entity.update(cx, |panel, cx| {
                let Some(results) = panel.live.results.as_mut().filter(|results| Arc::ptr_eq(&results.set, &set)) else {
                    return;
                };
                results.pending = false;
                match data {
                    Ok(page) => results.detail = Some(page),
                    Err(error) => panel.live_error(error, cx),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn cancel_live(&mut self, reason: &str, cx: &mut Context<Self>) {
        if let Some(job) = self.live.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
            if let Some(session) = &mut self.session {
                session.cancel_live_memory(job.id);
            }
            self.live.status = reason.into();
            cx.notify();
        }
    }

    pub(super) fn clear_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_live("Debug session closed", cx);
        self.live.view = None;
        self.live.results = None;
        self.live.status.clear();
        self.live.address.update(cx, |input, cx| input.set_value("", window, cx));
        self.live.length.update(cx, |input, cx| input.set_value("", window, cx));
    }

    pub(super) fn refresh_live(&mut self, cx: &mut Context<Self>) {
        let current = self.current_live_stop();
        if self.live.view.as_ref().is_some_and(|(_, _, old)| current.as_ref().ok()
            .is_none_or(|stop| !stop.same_session(*old) || stop.number != old.number))
        {
            self.live.view = None;
        }
        if self.live.job.as_ref().is_some_and(|job| current.as_ref().ok()
            .is_none_or(|stop| !stop.same_session(job.stop) || stop.number != job.stop.number))
        {
            self.cancel_live("Live memory stopped because the debug context changed", cx);
        }
        if self.connection.is_none() {
            self.live.results = None;
        }
    }

    fn live_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.live.status = format!("{error:#}");
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::View;
    use revers_debug::LiveRange;

    #[test]
    fn a_result_at_an_arbitrary_address_keeps_reversible_page_edges() -> anyhow::Result<()> {
        let view = View {
            scope: LiveRange::new(0x1000, 40)?, offset: 23, page_bytes: 16, first_page_bytes: 7, highlight: None,
        };
        let first = view.adjacent(false).unwrap().adjacent(false).unwrap();
        assert_eq!(first.page()?, LiveRange::new(0x1000, 7)?);
        assert!(first.adjacent(false).is_none());
        let selected = first.adjacent(true).unwrap().adjacent(true).unwrap();
        assert_eq!(selected.page()?, LiveRange::new(0x1017, 16)?);
        let last = selected.adjacent(true).unwrap();
        assert_eq!(last.page()?, LiveRange::new(0x1027, 1)?);
        assert!(last.adjacent(true).is_none());
        assert_eq!(last.adjacent(false).unwrap().page()?, selected.page()?);
        Ok(())
    }
}
