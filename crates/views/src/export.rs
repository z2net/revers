use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Disableable, IconName, Sizable};
use gpui_kit::*;
use revers_api::export::{ExportContent, ExportStamp};
use revers_api::{Answer, Document, Query, ViewSource};

use crate::AnalysisPanel;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Original,
    Working,
    Page,
    Observations,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Original, Self::Working, Self::Page, Self::Observations];

    fn label(self) -> &'static str {
        match self {
            Self::Original => "Original Binary Copy",
            Self::Working => "Working Binary Copy",
            Self::Page => "Current Report Page (JSON)",
            Self::Observations => "User Observations (SARIF)",
        }
    }

    fn suggested(self) -> &'static str {
        match self {
            Self::Original => "original-copy.bin",
            Self::Working => "working-copy.bin",
            Self::Page => "analysis-page.json",
            Self::Observations => "observations.sarif",
        }
    }
}

struct Ticket {
    stamp: ExportStamp,
    generation: u64,
    query: Query,
}

impl Ticket {
    fn check<'a>(&self, panel: &'a AnalysisPanel) -> Result<&'a Document> {
        ensure!(panel.ready() && panel.pdb_task.is_none() && self.generation == panel.generation
            && self.query == *panel.query(), "The export context changed. Start export again.");
        let document = panel.document.as_ref().context("Open a binary first")?;
        self.stamp.verify(document)?;
        Ok(document)
    }
}

impl AnalysisPanel {
    pub(crate) fn can_export_working(&self) -> bool {
        self.ready() && self.export_task.is_none() && self.pdb_task.is_none()
    }

    pub(crate) fn export_working(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_export(Kind::Working, window, cx);
    }

    pub(super) fn export_menu(&self, panel: &Entity<Self>) -> impl IntoElement {
        let weak = panel.downgrade();
        let page_available = self.report.is_some() && self.accepted_stamp.is_some();
        Button::new("analysis-export").ghost().xsmall().icon(IconName::ExternalLink)
            .accessibility_label("Export").tooltip("Export")
            .disabled(!self.can_export_working())
            .dropdown_menu(move |menu, _, _| Kind::ALL.into_iter().fold(menu, |menu, kind| {
                let panel = weak.clone();
                menu.item(PopupMenuItem::new(kind.label()).disabled(matches!(kind, Kind::Page) && !page_available)
                    .on_click(move |_, window, cx| {
                        let _ = panel.update(cx, |panel, cx| panel.pick_export(kind, window, cx));
                    }))
            }))
    }

    pub(super) fn pick_export(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_export_working() {
            return;
        }
        let Some(document) = &self.document else { return };
        let result = if matches!(kind, Kind::Page) {
            self.accepted_stamp.clone().context("Wait for the current report")
        } else {
            Ok(ExportStamp::capture(document))
        };
        let stamp = match result {
            Ok(stamp) => stamp,
            Err(error) => return self.fail(format!("{error:#}"), cx),
        };
        let ticket = Ticket { stamp, generation: self.generation, query: self.query().clone() };
        let Some(parent) = document.path().parent() else { return };
        let picker = cx.prompt_for_new_path(parent, Some(kind.suggested()));
        self.export_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = picker.await;
            let work = this.update_in(cx, |panel, _, cx| {
                let destination = match result {
                    Ok(Ok(Some(path))) => path,
                    Ok(Err(error)) => {
                        panel.export_task = None;
                        panel.fail(error.to_string(), cx);
                        return None;
                    }
                    _ => {
                        panel.export_task = None;
                        cx.notify();
                        return None;
                    }
                };
                let work: Result<_> = (|| {
                    let document = ticket.check(panel)?;
                    let snapshot = document.export_snapshot();
                    let content = match kind {
                        Kind::Original => ExportContent::Binary(ViewSource::Original),
                        Kind::Working => ExportContent::Binary(ViewSource::Working),
                        Kind::Observations => ExportContent::Observations,
                        Kind::Page => {
                            ensure!(panel.accepted_stamp.as_ref() == Some(&ticket.stamp), "The accepted report changed");
                            ExportContent::Page(Answer {
                                version: ticket.stamp.version, debug_generation: ticket.stamp.debug_generation,
                                query: ticket.query.clone(),
                                report: panel.report.clone().context("The accepted report is unavailable")?,
                            })
                        }
                    };
                    Ok(cx.background_spawn(async move { snapshot.prepare(&destination, content) }))
                })();
                match work {
                    Ok(task) => {
                        panel.export_writing = true;
                        panel.status = "Exporting…".into();
                        panel.error = None;
                        cx.notify();
                        Some(task)
                    }
                    Err(error) => {
                        panel.export_task = None;
                        panel.fail(format!("{error:#}"), cx);
                        None
                    }
                }
            });
            let Ok(Some(work)) = work else { return };
            let prepared = work.await;
            let _ = this.update_in(cx, |panel, _, cx| {
                panel.export_task = None;
                let result = prepared.and_then(|prepared| prepared.publish(ticket.check(panel)?));
                panel.export_writing = false;
                match result {
                    Ok(path) => panel.status = format!("Exported {}", path.display()),
                    Err(error) => {
                        panel.status.clear();
                        panel.fail(format!("{error:#}"), cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, TestAppContext};
    use revers_api::export::ExportStamp;
    use revers_api::{Document, Registry, Source};

    use super::{AnalysisPanel, Kind};

    #[gpui_kit::test]
    fn picker_cancel_and_document_replacement_cannot_publish_an_old_report(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("input.bin");
        fs::write(&binary, [0x90, 0xc3]).unwrap();
        let raw = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0 };
        let document = Document::open(&binary, Some(raw.clone())).unwrap();
        cx.update(gpui_kit::init);
        let mut content = None;
        let handle = cx.add_window(|window, cx| {
            let view = cx.new(|cx| {
                let mut panel = AnalysisPanel::new(window, cx);
                panel.report = Some(document.read(&Registry::standard(), document.version(), panel.query().clone())
                    .unwrap().report);
                panel.accepted_stamp = Some(ExportStamp::capture(&document));
                panel.document = Some(document);
                panel
            });
            content = Some(view.clone());
            Root::new(view, window, cx)
        });
        let panel = content.unwrap();
        let start = |cx: &mut TestAppContext| cx.update_window(handle.into(), |_, window, cx| {
            panel.update(cx, |panel, cx| panel.pick_export(Kind::Page, window, cx));
        }).unwrap();
        start(cx);
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        let destination = directory.path().join("accepted.json");
        start(cx);
        cx.simulate_new_path_selection(|_| Some(destination.clone()));
        cx.run_until_parked();
        let exported: serde_json::Value = serde_json::from_slice(&fs::read(&destination).unwrap()).unwrap();
        assert_eq!(exported["query"]["kind"], "overview");
        start(cx);
        cx.update_window(handle.into(), |_, _, cx| panel.update(cx, |panel, _| {
            panel.document = Some(Document::open(&binary, Some(raw)).unwrap());
        })).unwrap();
        let stale = directory.path().join("stale.json");
        cx.simulate_new_path_selection(|_| Some(stale.clone()));
        cx.run_until_parked();
        assert!(!stale.exists());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }
}
