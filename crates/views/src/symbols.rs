use std::path::PathBuf;

use gpui_kit::*;
use revers_api::Document;

use crate::{AnalysisAction, AnalysisPanel};

impl AnalysisPanel {
    pub(super) fn pick_pdb(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.document.as_ref().filter(|doc| doc.can_attach_pdb()) else { return };
        if self.pdb_task.is_some() || !self.ready() || self.saving() {
            return;
        }
        let version = document.version();
        let generation = document.debug_generation();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: false, prompt: Some("Select a matching PDB".into()),
        });
        self.pdb_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.pdb_task = None;
                let Some(document) = panel.document.as_ref() else { return };
                if document.version() != version || document.debug_generation() != generation {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            panel.load_pdb(path, window, cx);
                        }
                    }
                    Ok(Err(error)) => panel.fail(error.to_string(), cx),
                    _ => cx.notify(),
                }
            });
        }));
        cx.notify();
    }

    fn load_pdb(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = &self.document else { return };
        let request = match document.pdb_request(path) {
            Ok(request) => request,
            Err(error) => return self.fail(error.to_string(), cx),
        };
        let version = document.version();
        let generation = document.debug_generation();
        let work = cx.background_spawn(async move { request.run() });
        self.pdb_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.pdb_task = None;
                let Some(document) = panel.document.as_mut() else { return };
                if document.version() != version || document.debug_generation() != generation {
                    cx.notify();
                    return;
                }
                match result.and_then(|attachment| document.attach_pdb(attachment)) {
                    Ok(()) => panel.refresh(window, cx),
                    Err(error) => panel.fail(format!("{error:#}"), cx),
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn detach_pdb(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(document) = self.document.as_mut().filter(|document| document.has_pdb()) {
            self.pdb_task = None;
            document.detach_pdb();
            self.refresh(window, cx);
        }
    }

    pub(super) fn open_report_source(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let source = self.report.as_ref().and_then(|report| report.rows.get(index)).and_then(|row| row.source.as_ref());
        if let Some(source) = source {
            cx.emit(AnalysisAction::OpenSource(source.clone()));
        }
    }

    pub fn source_open_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.fail(error, cx);
    }

    pub(super) fn pdb_available(&self) -> bool {
        self.document.as_ref().is_some_and(Document::can_attach_pdb)
    }

    pub(super) fn pdb_active(&self) -> bool {
        self.document.as_ref().is_some_and(Document::has_pdb)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, fs, path::PathBuf, rc::Rc};

    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, px, size};
    use revers_api::{Address, Document, Report, Row, Source, SourceLocation};

    use super::{AnalysisAction, AnalysisPanel};

    #[gpui_kit::test]
    fn a_source_row_emits_a_location_only_when_clicked(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image");
        fs::write(&path, [0x90, 0xc3]).unwrap();
        let document = Document::open(&path, Some(Source::Raw {
            language: "x86:LE:64:default".into(), base: 0x1000,
        })).unwrap();
        let version = document.version();
        let location = SourceLocation { path: PathBuf::from("src/example.c"), line: 6 };
        let at = Address::va(0x1000);
        cx.update(|cx| gpui_kit::init(cx));
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut entity = None;
        let mut subscription = None;
        let window = cx.open_window(size(px(680.), px(480.)), |window, cx| {
            let panel = cx.new(|cx| {
                let mut panel = AnalysisPanel::new(window, cx);
                panel.document = Some(document);
                let mut query = panel.query().clone();
                query.at = at;
                query.kind = "listing".into();
                panel.navigation.push(query.clone());
                query.kind = "source_lines".into();
                panel.navigation.push(query);
                panel.report = Some(Report {
                    rows: vec![Row::new(Some(at), "example.c:6", "DWARF").source(location.clone())],
                    ..Report::default()
                });
                panel
            });
            let sent = events.clone();
            subscription = Some(cx.subscribe(&panel, move |_, _, event, _| {
                if let AnalysisAction::OpenSource(source) = event {
                    sent.borrow_mut().push(source.clone());
                }
            }));
            entity = Some(panel.clone());
            Root::new(panel, window, cx)
        });
        let panel = entity.unwrap();
        let _subscription = subscription;
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(events.borrow().is_empty());
            window.click(("row-source", 0_usize), cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, _, cx| {
            assert_eq!(events.borrow().as_slice(), &[location]);
            assert_eq!(panel.read(cx).query().at, at);
            assert_eq!(panel.read(cx).version(), Some(version));
        }).unwrap();
    }
}
