use std::rc::Rc;

use gpui_kit::component::label::Label;
use gpui_kit::component::{h_flex, v_flex, v_virtual_list};
use gpui_kit::*;
use revers_api::{OpenSelection, SelectionRequired};

use crate::{AnalysisPanel, action, open::OpenRequest};

#[cfg(test)]
#[path = "../../api/tests/fixtures/universal.rs"]
mod fixture;

pub(super) struct PendingSelection {
    pub request: OpenRequest,
    pub offer: SelectionRequired,
    pub replace: bool,
    sizes: Rc<Vec<Size<Pixels>>>,
}

const ROW_HEIGHT: f32 = 34.;

impl PendingSelection {
    pub fn new(request: OpenRequest, offer: SelectionRequired, replace: bool) -> Self {
        let sizes = Rc::new(vec![size(px(0.), px(ROW_HEIGHT)); offer.choices.len()]);
        Self { request, offer, replace, sizes }
    }

    pub fn selection(&self, index: usize) -> Option<OpenSelection> {
        Some(OpenSelection { digest: self.offer.digest.clone(), choice: self.offer.choices.get(index)?.clone() })
    }
}

impl AnalysisPanel {
    pub(super) fn image_picker(&self, pending: &PendingSelection, panel: &Entity<Self>) -> impl IntoElement {
        let height = (pending.offer.choices.len().min(5) as f32) * ROW_HEIGHT;
        v_flex().gap_1()
            .child(h_flex().gap_2().flex_wrap()
                .child(Label::new(format!("Select an image in {}", pending.request.path.display())))
                .child(action(panel, "cancel-image-selection", "Cancel", true, Self::cancel_open)))
            .child(v_virtual_list(panel.clone(), "loader-image-list", pending.sizes.clone(), |panel, range, _, cx| {
                let Some(pending) = &panel.image_selection else { return Vec::new() };
                let panel = cx.entity();
                range.filter_map(|index| {
                    let choice = pending.offer.choices.get(index)?;
                    let image = &choice.image;
                    let label = format!("#{} File:{:#x} · {}", image.index, image.offset, image.architecture);
                    let description = format!("{label} · {} v{} · {} · {:#x} bytes",
                        choice.provider, choice.version, image.identity, image.size);
                    Some(h_flex().id(("loader-image-row", index)).gap_2().h(px(ROW_HEIGHT)).w_full().min_w_0()
                        .child(action(&panel, ("select-loader-image", index), "Open", true,
                            move |panel, window, cx| panel.select_image(index, window, cx)).tooltip(description))
                        .child(div().min_w_0().truncate().child(Label::new(label))))
                }).collect()
            }).h(px(height)).w_full())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, VisualTestContext, px, size};
    use revers_api::{Document, Registry, Source};

    use super::{AnalysisPanel, fixture};

    #[gpui_kit::test]
    fn image_picker_keeps_the_current_document_on_cancel_and_source_loss(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let raw = directory.path().join("raw");
        let universal = directory.path().join("universal");
        let original = fixture::fat(true);
        fs::write(&raw, b"\x90\xc3").unwrap();
        fs::write(&universal, &original).unwrap();
        let current = Document::open(&raw, Some(Source::Raw {
            language: "x86:LE:64:default".into(), base: fixture::VA,
        })).unwrap();
        let version = current.version();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(350.), px(480.)), |window, cx| {
            let panel = cx.new(|cx| {
                let mut panel = AnalysisPanel::new(window, cx);
                panel.document = Some(current);
                panel
            });
            entity = Some(panel.clone());
            Root::new(panel, window, cx)
        });
        let panel = entity.unwrap();
        VisualTestContext::from_window(window.into(), cx).simulate_accessibility_activation();
        let start = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                panel.update(cx, |panel, cx| panel.open(universal.clone(), window, cx));
            }).unwrap();
            cx.run_until_parked();
        };
        start(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find(("select-loader-image", 0_usize)).visible());
            assert!(window.find(("select-loader-image", 1_usize)).visible());
            let tree = window.debug_a11y_tree_json().expect("Accessibility tree after activation");
            for offset in [fixture::FIRST, fixture::SECOND] {
                assert!(tree.contains(&format!("File:{offset:#x}")), "Image missing from accessibility tree: {offset:#x}");
            }
            window.click("cancel-image-selection", cx);
            assert_eq!(panel.read(cx).version(), Some(version));
            assert!(panel.read(cx).image_selection.is_none());
        }).unwrap();
        start(cx);
        fs::remove_file(&universal).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("select-loader-image", 1_usize), cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, _, cx| {
            assert_eq!(panel.read(cx).version(), Some(version));
            assert!(panel.read(cx).error.as_ref().unwrap().contains("Cannot open"));
        }).unwrap();
        let mut foreign = original.clone();
        foreign[fixture::SECOND + 4..fixture::SECOND + 8].copy_from_slice(&(fixture::CPU + 1).to_le_bytes());
        fs::write(&universal, foreign).unwrap();
        start(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("select-loader-image", 1_usize), cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, _, cx| {
            assert_eq!(panel.read(cx).version(), Some(version));
            assert!(panel.read(cx).error.as_ref().unwrap().contains("CPU type or subtype"));
        }).unwrap();
        fs::write(&universal, original).unwrap();
        start(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("select-loader-image", 1_usize), cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, _, cx| {
            let panel = panel.read(cx);
            let document = panel.document.as_ref().unwrap();
            assert_ne!(document.version(), version);
            assert_eq!(document.loader_choice().unwrap().image.offset, fixture::SECOND as u64);
            assert!(panel.image_selection.is_none());
            let overview = document.read(&Registry::standard(), document.version(), panel.query().clone()).unwrap();
            assert!(overview.report.rows.iter().any(|row| row.label == "Selected image"));
        }).unwrap();
    }
}
