use std::fs;
use std::time::{Duration, Instant};

use gpui_kit::base::Root;
use gpui_kit::component::h_flex;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement, KeyDownEvent, Keystroke, Modifiers, ParentElement, Render, Role,
    ScrollDelta, ScrollEvent, Styled, TestAppContext, TouchPhase, VisualTestContext, Window, div, point, px, size,
};
use revers_api::{Address, Change, Document, Query, Registry, Source};
use revers_views::{AnalysisEdits, AnalysisNavigator, AnalysisPanel};

const BASE: u64 = 0xffff_8000_0000_0000;

struct Panes {
    analysis: Entity<AnalysisPanel>,
    navigator: Entity<AnalysisNavigator>,
    edits: Entity<AnalysisEdits>,
}

impl Render for Panes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex().size_full()
            .child(div().w(px(230.)).h_full().child(self.navigator.clone()))
            .child(div().w(px(265.)).h_full().child(self.edits.clone()))
            .child(div().id("analysis-pane").flex_1().min_w_0().h_full().child(self.analysis.clone()))
    }
}

fn frame(visual: &mut VisualTestContext) {
    visual.update(|window, cx| window.render_frame(cx));
    visual.run_until_parked();
}

#[track_caller]
fn until(visual: &mut VisualTestContext, description: &str, mut condition: impl FnMut(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        frame(visual);
        if condition(visual) {
            return;
        }
        if Instant::now() >= deadline {
            let controls = visual.update(|window, _| {
                ["analysis-error", "attach-analysis", "cancel-report"].map(|id| {
                    window.try_find(id).map(|item| (item.label().map(str::to_owned), item.disabled()))
                })
            });
            panic!("Waiting for {description}; analysis controls: {controls:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn click(visual: &mut VisualTestContext, id: impl Into<ElementId>) {
    visual.update(|window, cx| window.click(id, cx));
    frame(visual);
}

fn click_label(visual: &mut VisualTestContext, label: &str) {
    let center = visual.update(|window, _| window.find_by_label(label).bounds().center());
    visual.simulate_click(center, Modifiers::none());
    frame(visual);
}

fn input(visual: &mut VisualTestContext, label: &str, content: &str) {
    click_label(visual, label);
    visual.simulate_keystrokes("secondary-a");
    visual.simulate_input(content);
    frame(visual);
}

fn report(visual: &mut VisualTestContext, title: &str) {
    visual.update(|window, cx| window.within("analysis-pane").click("analysis-report-menu", cx));
    frame(visual);
    click_label(visual, title);
}

#[track_caller]
fn wait_report(visual: &mut VisualTestContext) {
    until(visual, "the current worker report", |visual| {
        visual.update(|window, _| window.try_find("attach-analysis").is_some_and(|item| item.disabled() != Some(true)))
    });
}

fn visible_message(visual: &mut VisualTestContext, message: &str) -> bool {
    visual.update(|window, _| gpui_kit::base::test_support::texts(window).iter()
        .any(|text| text.visible() && text.text().contains(message)))
}

fn selected_byte(visual: &mut VisualTestContext) -> Option<String> {
    visual.update(|window, _| {
        let selected: Vec<_> = window.find_all_by_role(Role::GridCell).into_iter()
            .filter(|cell| cell.selected() == Some(true)).collect();
        assert!(selected.len() <= 1, "Only one byte may be selected");
        selected.first().and_then(|cell| cell.label().map(str::to_owned))
    })
}

#[gpui_kit::test]
fn narrow_analysis_panel_keeps_worker_navigation_and_edits_reachable(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("two calls.bin");
    let mut fixture = vec![0xe8, 11, 0, 0, 0, 0xe8, 6, 0, 0, 0, 0xc3];
    fixture.resize(16, 0x90);
    fixture.extend([0xb8, 42, 0, 0, 0, 0xc3]);
    fixture.extend(b"needle");
    let tail = BASE + fixture.len() as u64;
    fixture.push(0x90);
    fs::write(&path, &fixture).unwrap();
    let path = path.canonicalize().unwrap();
    let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: BASE };
    let mut initial = Document::open(&path, Some(source)).unwrap();
    initial.apply(uuid::Uuid::new_v4(), initial.version(), Change::Save).unwrap();
    drop(initial);

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        cx.global_mut::<gpui_kit::component::Theme>().font_size = px(16.);
    });
    let mut panel = None;
    let handle = cx.open_window(size(px(755.), px(760.)), |window, cx| {
        let analysis = cx.new(|cx| AnalysisPanel::new(window, cx));
        panel = Some(analysis.clone());
        let navigator = cx.new(|_| AnalysisNavigator::new(analysis.clone()));
        let edits = cx.new(|_| AnalysisEdits::new(analysis.clone()));
        let panes = cx.new(|_| Panes { analysis, navigator, edits });
        Root::new(panes, window, cx)
    });
    let panel = panel.unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_accessibility_activation();
    visual.update(|window, cx| panel.update(cx, |panel, cx| {
        panel.set_worker_executable_for_test(env!("CARGO_BIN_EXE_revers").into());
        panel.open(path.clone(), window, cx);
    }));
    wait_report(&mut visual);

    report(&mut visual, "Calls");
    wait_report(&mut visual);
    visual.update(|window, _| {
        let tree = window.debug_a11y_tree_json().expect("Accessibility tree after activation");
        for site in [BASE, BASE + 5] {
            assert!(tree.contains(&format!("Call at {site:#x}")), "Call missing from accessibility tree: {site:#x}");
        }
    });
    input(&mut visual, "Rows per page", "1");
    click(&mut visual, "page-size");
    wait_report(&mut visual);
    click(&mut visual, "page-next");
    wait_report(&mut visual);
    assert!(visual.update(|window, _| window.find("page-next").disabled() == Some(true)));
    click(&mut visual, "page-previous");
    wait_report(&mut visual);
    assert!(visual.update(|window, _| window.find("page-previous").disabled() == Some(true)));
    visual.update(|window, _| {
        let address = window.find(("row-address", 0usize));
        let details = window.find(("row-detail", 0usize));
        let target = window.find(("row-target", 0usize));
        assert_eq!(address.label(), Some(format!("VA:{BASE:#x}").as_str()));
        assert_eq!(target.label(), Some(format!("→ VA:{:#x}", BASE + 16).as_str()));
        for action in [address, details, target] {
            assert!(action.visible() && action.bounds().right() <= window.viewport_size().width,
                "{:?}: bounds {:?}, window {:?}", action.label(), action.bounds(), window.viewport_size());
        }
        let row = window.find(("analysis-row", 0usize)).bounds();
        let texts = gpui_kit::base::test_support::texts(window);
        let detail = texts.iter().find(|text| text.text().starts_with("Call at ")).unwrap();
        assert!(detail.visible() && detail.bounds().top() >= row.top() && detail.bounds().bottom() <= row.bottom());
    });
    click(&mut visual, ("row-detail", 0usize));
    assert!(visual.update(|window, _| window.find_by_label("Row details").visible()));
    click(&mut visual, "close-row-detail");
    click(&mut visual, ("row-target", 0usize));
    wait_report(&mut visual);
    assert_eq!(visual.update(|window, _| window.find_by_label("Address").value().map(str::to_owned)),
        Some(format!("VA:{:#x}", BASE + 16)));
    click(&mut visual, "history-back");
    wait_report(&mut visual);
    click(&mut visual, ("row-address", 0usize));
    wait_report(&mut visual);
    assert_eq!(visual.update(|window, _| window.find_by_label("Address").value().map(str::to_owned)),
        Some(format!("VA:{BASE:#x}")));
    report(&mut visual, "Decompile");
    wait_report(&mut visual);
    assert!(visual.update(|window, _| window.find_by_label("Analysis result").visible()));
    let code = visual.update(|window, _| window.find_by_label("Analysis result").value().unwrap().to_owned());
    input(&mut visual, "Analysis result", "this must not replace the report");
    assert_eq!(visual.update(|window, _| window.find_by_label("Analysis result").value().map(str::to_owned)),
        Some(code));
    click(&mut visual, "history-back");
    wait_report(&mut visual);

    visual.update(|window, cx| {
        window.click("reload-report", cx);
        window.click("cancel-report", cx);
    });
    frame(&mut visual);
    assert!(visible_message(&mut visual, "Analysis cancelled"));
    assert_eq!(visual.update(|window, _| window.find("attach-analysis").disabled()), Some(true));
    click(&mut visual, "reload-report");
    wait_report(&mut visual);

    visual.simulate_resize(size(px(1200.), px(760.)));
    frame(&mut visual);
    input(&mut visual, "Address", &format!("VA:{:#x}", BASE + 16));
    click(&mut visual, "go-to-address");
    wait_report(&mut visual);
    input(&mut visual, "Rows per page", "2");
    click(&mut visual, "page-size");
    wait_report(&mut visual);
    visual.update(|window, _| {
        assert_eq!(window.find(("row-address", 0usize)).bounds().top(),
            window.find(("row-detail", 0usize)).bounds().top());
        assert_eq!(window.find(("row-detail", 1usize)).bounds().top()
            - window.find(("row-detail", 0usize)).bounds().top(), px(40.));
    });
    input(&mut visual, "Address", &format!("VA:{tail:#x}"));
    click(&mut visual, "go-to-address");
    wait_report(&mut visual);
    report(&mut visual, "Basic Blocks");
    wait_report(&mut visual);
    assert!(visible_message(&mut visual, &format!("{:#x}", tail + 1)));
    assert!(visual.update(|window, _| window.find(("row-detail", 0usize)).visible()));
    input(&mut visual, "Address", &format!("VA:{BASE:#x}"));
    click(&mut visual, "go-to-address");
    wait_report(&mut visual);

    report(&mut visual, "Find Text");
    until(&mut visual, "the empty search diagnostic", |visual| visible_message(visual, "Enter a search value"));
    input(&mut visual, "Filter or search", "needle");
    click(&mut visual, "apply-filter");
    wait_report(&mut visual);
    assert!(visible_message(&mut visual, "needle"));
    input(&mut visual, "Filter or search", "absent");
    click(&mut visual, "apply-filter");
    wait_report(&mut visual);
    assert!(visible_message(&mut visual, "No results"));
    report(&mut visual, "Find Bytes");
    until(&mut visual, "the empty hex search diagnostic", |visual| visible_message(visual, "Enter a search value"));
    input(&mut visual, "Filter or search", "6");
    click(&mut visual, "apply-filter");
    until(&mut visual, "the invalid hex search diagnostic", |visual| visible_message(visual, "Expected hex byte pairs"));
    input(&mut visual, "Filter or search", "6E 65 65 64 6C 65");
    click(&mut visual, "apply-filter");
    wait_report(&mut visual);
    assert!(visible_message(&mut visual, "6E 65 65 64 6C 65"));
    report(&mut visual, "Working Bytes");
    wait_report(&mut visual);

    input(&mut visual, "Replacement bytes", "9");
    click(&mut visual, "preview-patch");
    assert!(visible_message(&mut visual, "Expected hex byte pairs"));
    input(&mut visual, "Replacement bytes", "90");
    click(&mut visual, "preview-patch");
    assert!(visible_message(&mut visual, "Working  E8"));
    assert!(visible_message(&mut visual, "Replace  90"));
    click(&mut visual, "read-annotation");
    input(&mut visual, "Rename", "entry_point");
    input(&mut visual, "Notes", "fixture entry");
    input(&mut visual, "Type", "int");
    click(&mut visual, "annotation-bookmark");
    click(&mut visual, "apply-annotation");
    wait_report(&mut visual);
    click(&mut visual, "apply-patch");
    assert!(visible_message(&mut visual, "Revision conflict. Preview the patch again."));
    assert_eq!(visual.update(|window, _| window.find_by_label("Replacement bytes").value().map(str::to_owned)),
        Some("90".into()));

    visual.update(|window, cx| panel.update(cx, |panel, cx| {
        panel.open(directory.path().join("missing.bin"), window, cx);
    }));
    until(&mut visual, "a failed replacement open", |visual| visible_message(visual, "Cannot open"));
    visual.update(|window, cx| panel.update(cx, |panel, cx| panel.open(path.clone(), window, cx)));
    until(&mut visual, "the replacement confirmation", |visual| {
        visual.update(|window, _| window.try_find("cancel-open").is_some())
    });
    click(&mut visual, "cancel-open");
    assert_eq!(visual.update(|window, cx| (panel.read(cx).path(),
        window.find_by_label("Replacement bytes").value().map(str::to_owned))), (Some(path.clone()), Some("90".into())));

    click(&mut visual, "preview-patch");
    click(&mut visual, "apply-patch");
    wait_report(&mut visual);
    assert!(selected_byte(&mut visual).unwrap().starts_with(&format!("VA:{BASE:#x} 90")));
    assert!(visual.update(|window, _| window.find("analysis-dirty").visible()));
    visual.simulate_resize(size(px(795.), px(760.)));
    frame(&mut visual);
    assert!(visual.update(|window, _| window.find("analysis-dirty").visible()));
    click(&mut visual, "undo-edit");
    wait_report(&mut visual);
    assert!(selected_byte(&mut visual).unwrap().starts_with(&format!("VA:{BASE:#x} E8")));
    click(&mut visual, "redo-edit");
    wait_report(&mut visual);
    assert!(selected_byte(&mut visual).unwrap().starts_with(&format!("VA:{BASE:#x} 90")));
    click(&mut visual, "save-edits");
    until(&mut visual, "save confirmation", |visual| !visual.update(|_, cx| panel.read(cx).dirty()));
    assert!(visual.update(|window, _| window.try_find("analysis-dirty").is_none()));
    assert_eq!(fs::read(&path).unwrap(), fixture);
    visual.update(|window, cx| panel.update(cx, |panel, cx| panel.open(path.clone(), window, cx)));
    wait_report(&mut visual);
    let reopened = Document::open(&path, None).unwrap();
    let read = |kind: &str| reopened.read(&Registry::standard(), reopened.version(), Query {
        kind: kind.into(), at: Address::va(BASE), filter: String::new(), count: 1, skip: 0,
    }).unwrap().report;
    assert!(read("hex").rows[0].label.starts_with("90"));
    let note = reopened.note(BASE);
    assert_eq!(note.name, "entry_point");
    assert_eq!(note.comment, "fixture entry");
    assert_eq!(note.type_name, "int");
    assert!(note.bookmark);
}

#[gpui_kit::test]
fn hex_grid_follows_bytes_across_lanes_pages_and_widths(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("selection.bin");
    let bytes: Vec<_> = (0..4099).map(|offset| ((offset % 96) + 32) as u8).collect();
    fs::write(&path, &bytes).unwrap();
    let mut document = Document::open(&path, Some(Source::Raw {
        language: "x86:LE:64:default:gcc".into(), base: BASE,
    })).unwrap();
    document.apply(uuid::Uuid::new_v4(), document.version(), Change::Save).unwrap();

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys(revers_views::keymap::hex_default_bindings());
        cx.set_reduce_motion(true);
        cx.global_mut::<gpui_kit::component::Theme>().mono_font_size = px(16.);
    });
    let mut panel = None;
    let handle = cx.open_window(size(px(795.), px(480.)), |window, cx| {
        let analysis = cx.new(|cx| AnalysisPanel::new(window, cx));
        panel = Some(analysis.clone());
        let navigator = cx.new(|_| AnalysisNavigator::new(analysis.clone()));
        let edits = cx.new(|_| AnalysisEdits::new(analysis.clone()));
        let panes = cx.new(|_| Panes { analysis, navigator, edits });
        Root::new(panes, window, cx)
    });
    let panel = panel.unwrap();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_accessibility_activation();
    visual.update(|window, cx| panel.update(cx, |panel, cx| {
        panel.set_worker_executable_for_test(env!("CARGO_BIN_EXE_revers").into());
        panel.open_hex(path.clone(), Some(Address::file(5)), window, cx);
    }));
    wait_report(&mut visual);
    assert_eq!(selected_byte(&mut visual).as_deref(), Some("File:0x5 25, ASCII %, file-backed"));
    visual.update(|window, _| {
        let first = window.find(("hex-byte", 0usize));
        let ninth = window.find(("hex-byte", 8usize));
        let ascii = window.find(("hex-ascii", 8usize));
        assert!(window.try_find("analysis-context-path").is_none());
        assert!(ninth.bounds().top() > first.bounds().top());
        assert_eq!(ascii.bounds().top(), ninth.bounds().top());
        assert!(ascii.visible() && ascii.bounds().right() <= window.viewport_size().width);
        for column in [7usize, 15] {
            let last = window.find(("hex-ascii", column));
            assert!(last.visible() && last.bounds().right() <= window.viewport_size().width);
        }
        let x = |column| window.find(("hex-byte", column)).bounds().left();
        assert!(x(4usize) - x(3usize) > x(3usize) - x(2usize));
    });
    let scroll_cell = ("hex-byte", 19usize);
    let (header_top, row_top) = visual.update(|window, cx| {
        let before = (window.find("hex-header").bounds().top(), window.find(scroll_cell).bounds().top());
        window.scroll(scroll_cell, ScrollDelta::Lines(point(0., -2.)), cx);
        before
    });
    frame(&mut visual);
    visual.update(|window, cx| {
        assert_eq!(window.find("hex-header").bounds().top(), header_top);
        let row = window.find(scroll_cell);
        assert!(row.bounds().top() < row_top, "Wheel must move the row upward, before {row_top:?}, after {:?}", row.bounds());
        window.scroll(scroll_cell, ScrollDelta::Lines(point(0., 2.)), cx);
    });
    frame(&mut visual);
    let position = visual.update(|window, _| window.find(scroll_cell).bounds().center());
    let trackpad = |visual: &mut VisualTestContext, delta| {
        visual.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            touch_phase: TouchPhase::Started, ..Default::default() });
        visual.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(0.))),
            touch_phase: TouchPhase::Ended, ..Default::default() });
        frame(visual);
    };
    trackpad(&mut visual, -60.);
    visual.update(|window, _| {
        assert_eq!(window.find("hex-header").bounds().top(), header_top);
        assert!(window.find(scroll_cell).bounds().top() < row_top, "Trackpad must move the row upward");
    });
    trackpad(&mut visual, 60.);
    click(&mut visual, ("hex-ascii", 0usize));
    visual.simulate_keystrokes("left");
    wait_report(&mut visual);
    assert_eq!(selected_byte(&mut visual).as_deref(), Some("File:0x4 24, ASCII $, file-backed"));
    visual.update(|window, _| {
        let ascii = window.find(("hex-ascii", 7usize));
        assert!(ascii.visible() && ascii.bounds().right() <= window.viewport_size().width, "ASCII 07 must fit");
    });
    click(&mut visual, ("hex-ascii", 7usize));
    assert!(selected_byte(&mut visual).unwrap().starts_with("File:0x7 27"));
    visual.simulate_keystrokes("right");
    frame(&mut visual);
    assert!(selected_byte(&mut visual).unwrap().starts_with("File:0x8 28"));
    click(&mut visual, ("hex-ascii", 8usize));
    assert!(selected_byte(&mut visual).unwrap().starts_with("File:0x8 28"));
    assert!(visible_message(&mut visual, "Selected File:0x8 · 28 · 40 decimal"));
    click(&mut visual, "analysis-report-menu");
    for letter in ["o", "r"] {
        visual.simulate_event(KeyDownEvent {
            keystroke: Keystroke { key: letter.into(), key_char: Some(letter.into()), modifiers: Modifiers::none() },
            is_held: false, prefer_character_input: false,
        });
    }
    visual.simulate_keystrokes("enter");
    wait_report(&mut visual);
    assert_eq!(visual.update(|window, _| window.find("analysis-report-menu").label().map(str::to_owned)),
        Some("Original Bytes".into()));
    assert!(selected_byte(&mut visual).unwrap().starts_with("File:0x8 28"));
    visual.simulate_resize(size(px(1440.), px(550.)));
    frame(&mut visual);
    visual.update(|window, _| {
        assert!(window.find("analysis-context-path").visible());
        let eight = window.find(("hex-byte", 7usize));
        let nine = window.find(("hex-byte", 8usize));
        let ascii = window.find(("hex-ascii", 8usize));
        assert_eq!(eight.bounds().top(), nine.bounds().top());
        assert_eq!(nine.bounds().top(), ascii.bounds().top());
    });
    click(&mut visual, ("hex-byte", 8usize));
    visual.simulate_keystrokes("pagedown");
    wait_report(&mut visual);
    let page_address = |visual: &mut VisualTestContext| {
        let label = selected_byte(visual).unwrap();
        let address = label.split_whitespace().next().unwrap().strip_prefix("File:0x").unwrap();
        u64::from_str_radix(address, 16).unwrap()
    };
    let before_fit = page_address(&mut visual);
    assert!(before_fit > 8);
    visual.simulate_keystrokes("pageup");
    wait_report(&mut visual);
    assert!(selected_byte(&mut visual).unwrap().starts_with("File:0x8 28"));
    visual.simulate_resize(size(px(795.), px(480.)));
    frame(&mut visual);
    visual.update(|window, cx| panel.update(cx, |panel, cx| {
        panel.set_worker_executable_for_test(directory.path().join("absent-worker.exe"));
        panel.open_hex(path.clone(), None, window, cx);
    }));
    wait_report(&mut visual);
    assert_eq!(page_address(&mut visual), 8);
    visual.update(|window, cx| {
        assert_eq!(window.find("analysis-report-menu").label(), Some("Original Bytes"));
        assert!(window.find(("hex-byte", 0usize)).label().unwrap().starts_with("File:0x0 20"));
        assert_eq!(window.find_by_label("Address").value(), Some("File:0x0"));
        panel.update(cx, |panel, _| panel.set_worker_executable_for_test(env!("CARGO_BIN_EXE_revers").into()));
    });
    click(&mut visual, "analysis-options");
    click_label(&mut visual, "Fit Page to View");
    wait_report(&mut visual);
    assert_eq!(page_address(&mut visual), 8);
    assert_eq!(visual.update(|window, _| window.find_by_label("Address").value().map(str::to_owned)),
        Some("File:0x8".into()));
    click(&mut visual, "page-next");
    wait_report(&mut visual);
    assert!((9..before_fit).contains(&page_address(&mut visual)));
    input(&mut visual, "Address", "File:0x1000");
    click(&mut visual, "go-to-address");
    wait_report(&mut visual);
    visual.update(|window, _| {
        assert!(window.find(("hex-byte", 2usize)).visible());
        assert!(window.try_find(("hex-byte", 3usize)).is_none());
        assert_eq!(window.find("page-next").disabled(), Some(true));
    });
    click(&mut visual, ("hex-byte", 0usize));
    visual.simulate_keystrokes("end");
    frame(&mut visual);
    assert!(selected_byte(&mut visual).unwrap().starts_with("File:0x1002 "));
}

#[cfg(windows)]
#[test]
fn displayed_windows_paths_remove_only_ordinary_verbatim_prefixes() {
    use std::path::Path;
    for (input, expected) in [
        (r"\\?\E:\пример\file.bin", r"E:\пример\file.bin"),
        (r"\\?\UNC\host\share\file.bin", r"\\host\share\file.bin"),
        (r"\\?\Volume{abcd}\file.bin", r"\\?\Volume{abcd}\file.bin"),
        (r"\\.\PhysicalDrive0", r"\\.\PhysicalDrive0"),
    ] {
        assert_eq!(revers_views::display_path(Path::new(input)), expected);
    }
}
