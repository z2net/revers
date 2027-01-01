use std::sync::Arc;
use gpui_kit::*;
use revers_api::{Answer, Query, Version, WorkerProcess};

use crate::{AnalysisPanel, hex::{is_hex, valid_answer}};

pub(super) struct Request {
    process: Arc<WorkerProcess>,
    _delivery: Task<()>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.process.cancel();
    }
}

fn accepts(generation: u64, current: Option<Version>, query: &Query,
    sent: (u64, Version), answer: &Answer,
) -> bool {
    generation == sent.0 && current == Some(sent.1) && answer.version == sent.1
        && query == &answer.query
}

impl AnalysisPanel {
    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request = None;
        self.generation = self.generation.wrapping_add(1);
        self.report = None;
        self.accepted_stamp = None;
        self.detail_row = None;
        self.report_scroll = gpui_kit::component::VirtualListScrollHandle::new();
        self.hex.refresh();
        self.status.clear();
        self.error = None;
        let Some(document) = &self.document else {
            cx.notify();
            return;
        };
        let generation = self.generation;
        let version = document.version();
        let debug_generation = document.debug_generation();
        let stamp = revers_api::export::ExportStamp::capture(document);
        let job = document.job(self.query().clone());
        let job = if is_hex(&self.query().kind) { job.with_hex_grid() } else { job };
        #[cfg(not(feature = "test-support"))]
        let process = WorkerProcess::new();
        #[cfg(feature = "test-support")]
        let process = self.test_worker_executable.as_ref().map_or_else(WorkerProcess::new, |path| {
            WorkerProcess::for_executable(path.clone())
        });
        let process = Arc::new(process);
        let worker = process.clone();
        let work = cx.background_spawn(async move { worker.run(job) });
        let delivery = cx.spawn_in(window, async move |this, cx| {
            let response = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.generation != generation || this.version() != Some(version)
                    || this.document.as_ref().and_then(|document| document.debug_generation()) != debug_generation
                {
                    return;
                }
                this.request = None;
                match response {
                    Ok(answer) if answer.debug_generation == debug_generation
                        && accepts(this.generation, this.version(), this.query(),
                        (generation, version), &answer)
                        && valid_answer(&answer.query, &answer.report)
                        && this.document.as_ref().is_some_and(|document| stamp.verify(document).is_ok()) =>
                    {
                        if !answer.report.text.is_empty() {
                            let lang = if this.query().kind == "decompile" { "c" } else { "text" };
                            let saved = this.navigation.code_position(version, debug_generation);
                            this.code.update(cx, |code, cx| {
                                code.set_highlighter(lang, cx);
                                code.set_value(answer.report.text.clone(), window, cx);
                                if let Some(position) = saved {
                                    position.restore(&answer.report.text, code, cx);
                                }
                            });
                            this.text_report = true;
                        } else {
                            this.text_report = false;
                        }
                        this.report = Some(answer.report);
                        if this.report.as_ref().is_some_and(|report| {
                            report.hex_grid.as_ref().is_none_or(|grid| !grid.rows.is_empty())
                        }) {
                            this.accepted_stamp = Some(stamp);
                        }
                        this.restore_hex_selection(window, cx);
                    }
                    Ok(_) => this.fail("The analysis worker returned a mismatched report", cx),
                    Err(error) => this.fail(format!("{error:#}"), cx),
                }
                cx.notify();
            });
        });
        self.request = Some(Request { process, _delivery: delivery });
        cx.notify();
    }

    pub(super) fn cancel_report(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.request = None;
        self.generation = self.generation.wrapping_add(1);
        self.status = "Analysis cancelled".into();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use revers_api::{Address, Report};
    use uuid::Uuid;

    use super::*;

    #[::core::prelude::v1::test]
    fn rejects_late_generations_foreign_versions_and_mismatched_queries() {
        let version = Version { instance: Uuid::new_v4(), revision: 3 };
        let query = Query { kind: "listing".into(), at: Address::va(16), filter: String::new(), count: 128, skip: 0 };
        let mut answer = Answer { version, debug_generation: None, query: query.clone(), report: Report::default() };
        assert!(accepts(5, Some(version), &query, (5, version), &answer));
        assert!(!accepts(6, Some(version), &query, (5, version), &answer));
        let reopened = Version { instance: Uuid::new_v4(), ..version };
        assert!(!accepts(5, Some(reopened), &query, (5, version), &answer));
        let after_undo = Version { revision: 5, ..version };
        assert!(!accepts(5, Some(after_undo), &query, (5, version), &answer));
        answer.query.at = Address::file(16);
        assert!(!accepts(5, Some(version), &query, (5, version), &answer));
    }
}
