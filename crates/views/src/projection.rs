use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{
    Address, BitOrder, Mapping, PROJECTION_REPORT, ProjectionRegion, ProjectionRequest, Query, Space, Version,
    ViewContents, ViewSource, parse_number,
};

use crate::AnalysisPanel;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Overlay,
    Grouped,
    BitsLow,
    BitsHigh,
    Uninitialized,
    Unavailable,
}

impl Kind {
    const ALL: [Self; 6] = [Self::Overlay, Self::Grouped, Self::BitsLow, Self::BitsHigh,
        Self::Uninitialized, Self::Unavailable];

    fn label(self) -> &'static str {
        match self {
            Self::Overlay => "Overlay (1:1)",
            Self::Grouped => "Grouped Bytes",
            Self::BitsLow => "Bits (least significant first)",
            Self::BitsHigh => "Bits (most significant first)",
            Self::Uninitialized => "Uninitialized",
            Self::Unavailable => "Unavailable",
        }
    }

    fn mapped(self) -> bool {
        !matches!(self, Self::Uninitialized | Self::Unavailable)
    }
}

struct ProjectionEditor {
    target: WeakEntity<AnalysisPanel>,
    base: Version,
    request: ProjectionRequest,
    selected: Option<usize>,
    kind: Kind,
    source_space: Space,
    name: Entity<InputState>,
    start: Entity<InputState>,
    length: Entity<InputState>,
    source_at: Entity<InputState>,
    take: Entity<InputState>,
    stride: Entity<InputState>,
    reason: Entity<InputState>,
    error: Option<String>,
}

impl ProjectionEditor {
    fn new(target: WeakEntity<AnalysisPanel>, base: Version, request: ProjectionRequest, at: Address,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Projection name"));
        let start = cx.new(|cx| InputState::new(window, cx).placeholder("Projected start (hex)"));
        let length = cx.new(|cx| InputState::new(window, cx).placeholder("Projected length (decimal)"));
        let source_at = cx.new(|cx| InputState::new(window, cx).placeholder("Source offset (hex)"));
        let take = cx.new(|cx| InputState::new(window, cx).placeholder("Bytes to keep (decimal)"));
        let stride = cx.new(|cx| InputState::new(window, cx).placeholder("Group width (decimal)"));
        let reason = cx.new(|cx| InputState::new(window, cx).placeholder("Reason for unavailability"));
        let mut editor = Self {
            target, base, request, selected: None, kind: Kind::Overlay, source_space: at.space,
            name, start, length, source_at, take, stride, reason, error: None,
        };
        let selected = editor.request.regions.iter().position(|region| {
            region.start.space == at.space && at.offset.checked_sub(region.start.offset).is_some_and(|off| off < region.size)
        });
        if selected.is_some() {
            editor.select(selected, window, cx);
        } else {
            editor.source_at.update(cx, |input, cx| input.set_value(format!("{:#x}", at.offset), window, cx));
        }
        editor
    }

    fn select(&mut self, selected: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = selected;
        self.error = None;
        let mut source_at = String::new();
        let mut take = String::new();
        let mut stride = String::new();
        let mut reason = String::new();
        let (name, start, length) = if let Some(region) = selected.and_then(|index| self.request.regions.get(index)) {
            self.kind = match &region.contents {
                ViewContents::Mapped { source, mapping } => {
                    self.source_space = source.space;
                    source_at = format!("{:#x}", source.offset);
                    match mapping {
                        Mapping::Overlay => Kind::Overlay,
                        Mapping::Grouped { take: inside, stride: width } => {
                            take = inside.to_string();
                            stride = width.to_string();
                            Kind::Grouped
                        }
                        Mapping::Bits(BitOrder::LeastSignificantFirst) => Kind::BitsLow,
                        Mapping::Bits(BitOrder::MostSignificantFirst) => Kind::BitsHigh,
                    }
                }
                ViewContents::Uninitialized => Kind::Uninitialized,
                ViewContents::Unavailable(detail) => {
                    reason = detail.clone();
                    Kind::Unavailable
                }
            };
            (region.name.clone(), format!("{:#x}", region.start.offset), region.size.to_string())
        } else {
            self.kind = Kind::Overlay;
            (String::new(), String::new(), String::new())
        };
        for (field, value) in [(&self.name, name), (&self.start, start), (&self.length, length),
            (&self.source_at, source_at), (&self.take, take), (&self.stride, stride), (&self.reason, reason)]
        {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        cx.notify();
    }

    fn draft(&self, cx: &App) -> Result<(ProjectionRequest, Address)> {
        let name = self.name.read(cx).value().trim().to_owned();
        ensure!(!name.is_empty(), "Enter a projection name");
        ensure!(!self.request.regions.iter().enumerate().any(|(index, region)| {
            Some(index) != self.selected && region.name.eq_ignore_ascii_case(&name)
        }), "Projection names must be distinct");
        let mut request = self.request.clone();
        let space = match self.selected {
            Some(index) => request.regions[index].start.space,
            None => {
                let id = request.regions.iter().filter_map(|region| match region.start.space {
                    Space::Other(id) => Some(id),
                    _ => None,
                }).max().map_or(Some(0), |id| id.checked_add(1)).context("No spare projection space ID")?;
                Space::Other(id)
            }
        };
        let offset = parse_number(self.start.read(cx).value().as_str()).context("Projected start")?;
        let size = self.length.read(cx).value().trim().parse::<std::num::NonZeroU64>()
            .context("Projected length must be a positive decimal count")?.get();
        let contents = match self.kind {
            Kind::Uninitialized => ViewContents::Uninitialized,
            Kind::Unavailable => {
                let reason = self.reason.read(cx).value().trim().to_owned();
                ensure!(!reason.is_empty(), "Enter the reason this projection is unavailable");
                ViewContents::Unavailable(reason)
            }
            kind => {
                let offset = parse_number(self.source_at.read(cx).value().as_str()).context("Source offset")?;
                let source = Address { space: self.source_space, offset };
                let mapping = match kind {
                    Kind::Grouped => {
                        let take = self.take.read(cx).value().trim().parse().context("Bytes to keep must be decimal")?;
                        let stride = self.stride.read(cx).value().trim().parse().context("Group width must be decimal")?;
                        ensure!(0 < take && take <= stride, "Bytes to keep must be positive and no greater than the group width");
                        Mapping::Grouped { take, stride }
                    }
                    Kind::BitsLow => Mapping::Bits(BitOrder::LeastSignificantFirst),
                    Kind::BitsHigh => Mapping::Bits(BitOrder::MostSignificantFirst),
                    _ => Mapping::Overlay,
                };
                ViewContents::Mapped { source, mapping }
            }
        };
        let at = Address { space, offset };
        let region = ProjectionRegion { name, start: at, size, contents };
        if let Some(index) = self.selected {
            request.regions[index] = region;
        } else {
            request.regions.push(region);
        }
        Ok((request, at))
    }

    fn view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.draft(cx).and_then(|(request, at)| {
            self.target.update(cx, |panel, cx| {
                ensure!(panel.ready() && panel.version() == Some(self.base), "The analysis document changed. Reopen this form.");
                let document = panel.document.as_ref().context("Open an analysis document first")?;
                document.validate_projection(&request)?;
                let query = request.query(at, panel.query().count)?;
                panel.projections = request;
                panel.close_projection(window, cx);
                if panel.query() == &query {
                    panel.refresh(window, cx);
                } else {
                    panel.navigate(query, window, cx);
                }
                Ok(())
            })?
        });
        if let Err(error) = result {
            self.error = Some(format!("{error:#}"));
            cx.notify();
        }
    }

    fn space_options(&self) -> Vec<(Space, String)> {
        [(Space::File, "File".into()), (Space::Virtual, "VA".into())].into_iter()
            .chain(self.request.regions.iter().map(|region| (region.start.space, region.name.clone())))
            .collect()
    }
}

impl Render for ProjectionEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let regions: Vec<_> = self.request.regions.iter().map(|region| region.name.clone()).collect();
        let selected = self.selected.map_or("New Projection".into(), |index| regions[index].clone());
        let options = self.space_options();
        let space_label = options.iter().find(|(space, _)| *space == self.source_space)
            .map_or_else(|| "Source Space".into(), |(_, label)| label.clone());
        let scope = if self.request.source == ViewSource::Original { "Original" } else { "Working" };
        let weak = view.downgrade();
        let by_name = Button::new("projection-name-menu").label(selected).small().dropdown_menu(move |menu, _, _| {
            let editor = weak.clone();
            let menu = menu.item(PopupMenuItem::new("New Projection").on_click(move |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| editor.select(None, window, cx));
            }));
            regions.iter().enumerate().fold(menu, |menu, (index, label)| {
                let editor = weak.clone();
                menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                    let _ = editor.update(cx, |editor, cx| editor.select(Some(index), window, cx));
                }))
            })
        });
        let weak = view.downgrade();
        let kind = Button::new("projection-kind-menu").label(self.kind.label()).small().dropdown_menu(move |menu, _, _| {
            Kind::ALL.into_iter().fold(menu, |menu, kind| {
                let editor = weak.clone();
                menu.item(PopupMenuItem::new(kind.label()).on_click(move |_, _, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        editor.kind = kind;
                        cx.notify();
                    });
                }))
            })
        });
        let weak = view.downgrade();
        let sources = Button::new("projection-image-source").label(scope).small().dropdown_menu(move |menu, _, _| {
            [(ViewSource::Original, "Original"), (ViewSource::Working, "Working")].into_iter()
                .fold(menu, |menu, (source, label)| {
                    let editor = weak.clone();
                    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let _ = editor.update(cx, |editor, cx| {
                            editor.request.source = source;
                            cx.notify();
                        });
                    }))
                })
        });
        let weak = view.downgrade();
        let spaces = Button::new("projection-source-space").label(space_label).small().dropdown_menu(move |menu, _, _| {
            options.iter().fold(menu, |menu, (space, label)| {
                let editor = weak.clone();
                let space = *space;
                menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                    let _ = editor.update(cx, |editor, cx| {
                        editor.source_space = space;
                        cx.notify();
                    });
                }))
            })
        });
        v_flex().gap_2()
            .child(v_flex().id("projection-fields").gap_2().max_h(window.viewport_size().height / 2.).overflow_y_scroll()
                .child(h_flex().gap_2().flex_wrap().child(by_name).child(kind).child(sources))
                .child(Input::new(&self.name).id("projection-name").small().aria_label("Projection name"))
                .child(h_flex().gap_2()
                    .child(Input::new(&self.start).id("projection-start").small().aria_label("Projected start (hex)"))
                    .child(Input::new(&self.length).id("projection-length").small().aria_label("Projected length (decimal)")))
                .when(self.kind.mapped(), |el| el.child(h_flex().gap_2().child(spaces)
                    .child(Input::new(&self.source_at).small().aria_label("Source offset (hex)"))))
                .when(self.kind == Kind::Grouped, |el| el.child(h_flex().gap_2()
                    .child(Input::new(&self.take).small().aria_label("Bytes to keep (decimal)"))
                    .child(Input::new(&self.stride).small().aria_label("Group width (decimal)"))))
                .when(self.kind == Kind::Unavailable, |el| el
                    .child(Input::new(&self.reason).small().aria_label("Reason for unavailability")))
                .when(self.request.source == ViewSource::Original && self.kind.mapped(), |el| el
                    .child(Label::new("Original VA bytes use file offsets from the current memory map.")))
                .when_some(self.error.clone(), |el, error| el.child(Alert::error("projection-error", error))))
            .child(h_flex().gap_2()
                .child(Button::new("cancel-projection").label("Cancel").small().on_click({
                    let target = self.target.clone();
                    move |_, window, cx| {
                        let _ = target.update(cx, |panel, cx| panel.close_projection(window, cx));
                    }
                }))
                .child(Button::new("view-projection").label("View Projection").small().primary()
                    .on_click(cx.listener(|editor, _, window, cx| editor.view(window, cx)))))
    }
}

impl AnalysisPanel {
    pub(super) fn open_projection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(base) = self.version().filter(|_| self.ready()) else { return };
        let request = ProjectionRequest::from_query(self.query()).unwrap_or_else(|_| self.projections.clone());
        let at = self.query().at;
        let target = cx.entity().downgrade();
        let editor = cx.new(|cx| ProjectionEditor::new(target, base, request, at, window, cx));
        self.projection_dialog = Some(window.open_dialog(cx, move |dialog, _, _| {
            dialog.title("Memory Projection").child(editor.clone())
        }));
    }

    pub(super) fn close_projection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.projection_dialog.take() {
            window.close_dialog_by_id(id, cx);
        }
    }

    pub(super) fn follow_projection_row(&mut self, at: Address, window: &mut Window, cx: &mut Context<Self>) {
        if self.query().kind == PROJECTION_REPORT {
            self.navigate(Query { at, skip: 0, ..self.query().clone() }, window, cx);
        } else {
            self.follow(at, window, cx);
        }
    }

    pub(super) fn follow_row_source(&mut self, at: Address, window: &mut Window, cx: &mut Context<Self>) {
        let is_original = ProjectionRequest::from_query(self.query())
            .is_ok_and(|request| request.source == ViewSource::Original);
        if is_original {
            let query = Query { kind: "original".into(), at, filter: String::new(), count: self.query().count, skip: 0 };
            self.navigate(query, window, cx);
        } else {
            self.follow(at, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use gpui_kit::base::Root;
    use gpui_kit::component::WindowExt;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, px, size};
    use revers_api::{Address, Change, Document, ProjectionRequest, Source, ViewSource};
    use uuid::Uuid;

    use super::AnalysisPanel;

    fn document(path: &Path) -> Document {
        fs::write(path, [0x90, 0xc3]).unwrap();
        let mut document = Document::open(path, Some(Source::Raw {
            language: "x86:LE:64:default:gcc".into(), base: 0x1000,
        })).unwrap();
        document.apply(Uuid::new_v4(), document.version(), Change::Save).unwrap();
        document
    }

    #[gpui_kit::test]
    fn modal_cancel_history_and_replacement_keep_projection_state_bound_to_the_document(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let first = document(&folder.path().join("first.bin"));
        let second = document(&folder.path().join("second.bin")).path().to_path_buf();
        let version = first.version();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut live_panel = None;
        let handle = cx.open_window(size(px(630.), px(480.)), |window, cx| {
            let panel = cx.new(|cx| {
                let mut panel = AnalysisPanel::new(window, cx);
                panel.document = Some(first);
                panel
            });
            live_panel = Some(panel.clone());
            Root::new(panel, window, cx)
        });
        let panel = live_panel.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            panel.update(cx, |panel, cx| panel.open_projection(window, cx));
            window.render_frame(cx);
            assert!(window.find("dialog").visible());
            window.within("dialog").click("projection-name", cx);
            window.within("dialog").input("Discarded", cx);
            window.within("dialog").click("cancel-projection", cx);
            assert!(!window.has_active_dialog(cx));
            assert!(panel.read(cx).projections.regions.is_empty());
            assert_eq!(panel.read(cx).version(), Some(version));
        }).unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            panel.update(cx, |panel, cx| panel.open_projection(window, cx));
            window.render_frame(cx);
            for (field, value) in [("projection-name", "Mapped"), ("projection-start", "0x0"), ("projection-length", "2")] {
                window.within("dialog").click(field, cx);
                window.within("dialog").input(value, cx);
            }
            window.within("dialog").click("view-projection", cx);
            assert!(!window.has_active_dialog(cx));
            panel.update(cx, |panel, cx| {
                let saved = ProjectionRequest::from_query(panel.query()).unwrap();
                assert_eq!(saved.regions[0].name, "Mapped");
                panel.follow(Address::file(0), window, cx);
                assert_eq!(panel.query().kind, "hex");
                panel.move_history(false, window, cx);
                assert_eq!(ProjectionRequest::from_query(panel.query()).unwrap(), saved);
                let at = panel.query().at;
                let count = panel.query().count;
                let original = ProjectionRequest { source: ViewSource::Original, ..saved };
                panel.navigate(original.query(at, count).unwrap(), window, cx);
                panel.follow_row_source(Address::file(0), window, cx);
                assert_eq!(panel.query().kind, "original");
                panel.move_history(false, window, cx);
                assert_eq!(ProjectionRequest::from_query(panel.query()).unwrap(), original);
                panel.open_projection(window, cx);
            });
            window.render_frame(cx);
            assert_eq!(window.within("dialog").find("projection-name").value(), Some("Mapped"));
            panel.update(cx, |panel, cx| panel.open(second.clone(), window, cx));
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(!window.has_active_dialog(cx));
            let view = panel.read(cx);
            assert_eq!(view.path(), Some(second));
            assert!(view.projections.regions.is_empty());
            assert_eq!(view.query().kind, "overview");
        }).unwrap();
    }
}
