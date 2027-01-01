use anyhow::{Context as _, Result};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{RawLanguage, Source, embedded_languages, parse_number};

#[derive(Clone)]
struct Choice {
    id: String,
    title: SharedString,
}

impl SearchableListItem for Choice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &String {
        &self.id
    }
}

type Choices = SearchableVec<Choice>;

pub(super) struct RawOpen {
    language: Entity<SelectState<Choices>>,
    compiler: Entity<SelectState<Choices>>,
    base: Entity<InputState>,
    selected: Option<&'static RawLanguage>,
}

impl RawOpen {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let languages: Vec<_> = embedded_languages().iter().map(|language| Choice {
            id: language.id.clone(),
            title: format!("{} — {}", language.id, language.description).into(),
        }).collect();
        let language = cx.new(|cx| SelectState::new(SearchableVec::new(languages), None, window, cx).searchable(true));
        let compiler = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx));
        let base = cx.new(|cx| InputState::new(window, cx).placeholder("Image base (hex)"));
        cx.subscribe_in(&language, window, Self::select_language).detach();
        cx.subscribe(&compiler, |_, _, _: &SelectEvent<Choices>, cx| cx.notify()).detach();
        Self { language, compiler, base, selected: None }
    }

    fn select_language(
        &mut self, _: &Entity<SelectState<Choices>>, event: &SelectEvent<Choices>, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Confirm(id) = event;
        let selected = id.as_ref().and_then(|id| embedded_languages().iter().find(|language| &language.id == id));
        if self.selected.map(|language| &language.id) == selected.map(|language| &language.id) {
            return;
        }
        self.selected = selected;
        let items: Vec<_> = selected.into_iter().flat_map(|language| &language.compilers).map(|compiler| Choice {
            id: compiler.id.clone(),
            title: format!("{} — {}", compiler.id, compiler.name).into(),
        }).collect();
        self.compiler.update(cx, |state, cx| {
            state.set_selected_index(None, window, cx);
            state.set_items(SearchableVec::new(items), window, cx);
        });
        cx.notify();
    }

    fn pair(&self, cx: &App) -> Option<String> {
        let language = self.selected?;
        let id = self.compiler.read(cx).selected_value()?;
        let compiler = language.compilers.iter().find(|compiler| compiler.id == *id)?;
        Some(format!("{}:{}", language.id, compiler.id))
    }

    pub(super) fn source(&self, cx: &App) -> Result<Source> {
        let language = self.pair(cx).context("Choose a SLEIGH language and compiler")?;
        let base = parse_number(self.base.read(cx).value().as_str()).context("Image base")?;
        Ok(Source::Raw { language, base })
    }

    fn availability(&self, cx: &App) -> Option<&'static str> {
        let language = self.selected?;
        let compiler = self.compiler.read(cx).selected_value()
            .and_then(|id| language.compilers.iter().find(|compiler| compiler.id == *id));
        Some(if !language.has_sla || !language.has_processor_spec || compiler.is_some_and(|compiler| !compiler.has_spec) {
            "Required SLEIGH resources are unavailable. The image can still be opened as bytes."
        } else if language.mixed_endian {
            "Little-endian instructions and big-endian data. Analysis unavailable for this mode."
        } else if compiler.is_some() {
            "SLEIGH resources included. Analysis depends on the instructions and context."
        } else {
            "Choose a compiler to complete the ID."
        })
    }
}

impl Render for RawOpen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_1()
            .child(h_flex().gap_2().flex_wrap()
                .child(div().w(px(300.)).max_w_full().child(Select::new(&self.language).id("raw-language").small()
                    .placeholder("SLEIGH language")
                    .accessibility_label("SLEIGH language")
                    .search_placeholder("Search processor or variant").highlight_matches(true)))
                .child(div().w(px(200.)).max_w_full().child(Select::new(&self.compiler).id("raw-compiler").small()
                    .placeholder("Compiler / ABI")
                    .accessibility_label("Compiler / ABI")
                    .disabled(self.selected.is_none_or(|language| language.compilers.is_empty()))))
                .child(div().w(px(160.)).max_w_full().child(Input::new(&self.base).id("raw-base")
                    .small().aria_label("Image base (hex)"))))
            .when_some(self.pair(cx), |element, id| element.child(Label::new(id)))
            .when_some(self.availability(cx), |element, status| element.child(Label::new(status)))
            .when(self.selected.is_some_and(|language| language.deprecated), |element| {
                element.child(Label::new("This SLEIGH language is deprecated."))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, time::Duration};

    use gpui_kit::base::Root;
    use gpui_kit::component::IndexPath;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext, px, size};
    use revers_api::{Address, Change, Document, Query, Registry, Source};
    use uuid::Uuid;

    use crate::AnalysisPanel;

    #[gpui_kit::test]
    fn raw_select_search_requires_a_fresh_compiler_and_explicit_base(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut panel = None;
        let window = cx.open_window(size(px(740.), px(480.)), |window, cx| {
            let view = cx.new(|cx| {
                let mut panel = AnalysisPanel::new(window, cx);
                panel.raw = true;
                panel
            });
            panel = Some(view.clone());
            Root::new(view, window, cx)
        });
        let panel = panel.unwrap();
        let picker = cx.update(|cx| panel.read(cx).raw_open.clone());
        let search = |term: &str, cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let language = picker.read(cx).language.clone();
                language.update(cx, |state, cx| state.focus(window, cx));
                window.press("enter", cx);
                window.input(term, cx);
            }).unwrap();
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, cx| window.press("enter", cx)).unwrap();
        };
        search("x86:LE:64:default", cx);
        cx.update_window(window.into(), |_, window, cx| {
            assert_eq!(picker.read(cx).selected.unwrap().id, "x86:LE:64:default");
            window.render_frame(cx);
            window.within("raw-compiler").click("input", cx);
            let gcc = format!("list-item-{}", IndexPath::new(2));
            assert_eq!(window.find(gcc.clone()).label(), Some("gcc — gcc"));
            window.click(gcc, cx);
        }).unwrap();
        let source = cx.update_window(window.into(), |_, window, cx| {
            assert_eq!(picker.read(cx).compiler.read(cx).selected_value().map(String::as_str), Some("gcc"));
            assert!(picker.read(cx).source(cx).unwrap_err().to_string().contains("Image base"));
            window.click("open-binary", cx);
            window.click("raw-base", cx);
            window.input("0x4050", cx);
            picker.read(cx).source(cx).unwrap()
        }).unwrap();
        assert!(!cx.did_prompt_for_paths());
        assert_eq!(source, Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4050 });
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("selected.bin");
        fs::write(&path, [0x90, 0xc3]).unwrap();
        cx.update_window(window.into(), |_, window, cx| window.click("open-binary", cx)).unwrap();
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
        cx.run_until_parked();
        let version = cx.update(|cx| panel.update(cx, |panel, _| {
            let document = panel.document.as_mut().expect("raw image was opened");
            assert_eq!(document.entry(), Address::va(0x4050));
            document.apply(Uuid::new_v4(), document.version(), Change::Save).unwrap();
            document.version()
        }));
        let reopened = Document::open(&path, None).unwrap();
        assert_eq!(reopened.entry(), Address::va(0x4050));
        let query = Query { kind: "overview".into(), at: reopened.entry(), filter: String::new(), count: 8, skip: 0 };
        let report = reopened.read(&Registry::standard(), reopened.version(), query).unwrap().report;
        assert!(report.rows.iter().any(|row| row.label == "Architecture" && row.detail == "x86:LE:64:default:gcc"));

        let unrecognized = folder.path().join("raw-retry.bin");
        fs::write(&unrecognized, [0x90, 0x20, 0xc3]).unwrap();
        let choose_hex = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| panel.update(cx, |panel, cx| {
                panel.open_hex(unrecognized.clone(), Some(Address::va(0x4051)), window, cx);
            })).unwrap();
            cx.run_until_parked();
        };
        choose_hex(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("show-raw-retry").visible());
            assert_eq!(panel.read(cx).version(), Some(version));
            window.click("cancel-raw-retry", cx);
            assert_eq!(panel.read(cx).version(), Some(version));
        }).unwrap();
        choose_hex(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.click("show-raw-retry", cx);
            assert_eq!(picker.read(cx).source(cx).unwrap(), source);
            window.click("retry-raw", cx);
        }).unwrap();
        cx.run_until_parked();
        let current = cx.update(|cx| {
            let panel = panel.read(cx);
            assert_eq!(panel.path(), Some(unrecognized.canonicalize().unwrap()),
                "error={:?}, opening={}, replacing={}, retry={:?}", panel.error, panel.opening.is_some(),
                panel.pending_open.is_some(), panel.raw_retry.as_ref().map(|(_, shown)| *shown));
            assert_eq!(panel.query().kind, "hex");
            assert_eq!(panel.query().at, Address::va(0x4051));
            assert!(panel.raw_retry.is_none());
            panel.version().unwrap()
        });
        search("AppleSilicon", cx);
        cx.update(|cx| {
            let picker = picker.read(cx);
            assert_eq!(picker.selected.unwrap().id, "AARCH64:LE:64:AppleSilicon");
            assert!(picker.compiler.read(cx).selected_value().is_none());
            assert!(picker.source(cx).unwrap_err().to_string().contains("compiler"));
            assert_eq!(panel.read(cx).version(), Some(current));
        });

        let bytes = folder.path().join("selected-once.bin");
        fs::write(&bytes, [0x90, 0x20, 0xc3]).unwrap();
        cx.update_window(window.into(), |_, window, cx| panel.update(cx, |panel, cx| {
            panel.open_hex(bytes.clone(), Some(Address::file(1)), window, cx);
        })).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let panel = panel.read(cx);
            assert_eq!(panel.path(), Some(bytes.canonicalize().unwrap()));
            assert_eq!(panel.query().kind, "hex");
            assert_eq!(panel.query().at, Address::file(1));
            assert!(panel.raw_retry.is_none());
            assert!(panel.document.as_ref().unwrap().is_file_only());
        });
    }
}
