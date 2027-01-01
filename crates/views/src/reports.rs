use std::fmt::Write as _;
use std::rc::Rc;

use gpui_kit::base::TestTextExt;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, Input};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use revers_api::{PROJECTION_REPORT, Registry, Row};

use crate::{AnalysisAction, AnalysisPanel, REPORT_ROW_HEIGHT, action, display_path, hex::is_hex, navigation::format_address};

fn title(kind: &str) -> &str {
    match kind {
        "overview" => "Overview",
        "regions" => "Regions",
        "sections" => "Sections",
        "relocations" => "Relocations",
        "imports" => "Imports",
        "exports" => "Exports",
        "notes" => "Annotations",
        "changes" => "Patches",
        "hex" => "Working Bytes",
        "original" => "Original Bytes",
        "strings" => "Strings",
        "find" => "Find Text",
        "find_hex" => "Find Bytes",
        "listing" => "Listing",
        "pcode" => "P-code",
        "effects" => "IR Effects",
        "decompile" => "Decompile",
        "functions" => "Functions",
        "symbols" => "Symbols",
        "file_symbols" => "File Symbols",
        "debug_symbols" => "Debug Symbols",
        "types" => "Types",
        "source_lines" => "Source Lines",
        "discover" => "Discover Functions",
        "calls" => "Calls",
        "xrefs" => "Cross-references",
        "blocks" => "Basic Blocks",
        PROJECTION_REPORT => "Memory Projection",
        _ => kind,
    }
}

pub(super) fn filterable(kind: &str) -> bool {
    matches!(kind, "regions" | "imports" | "exports" | "notes" | "strings" | "find" | "find_hex"
        | "functions" | "symbols" | "file_symbols" | "debug_symbols" | "types" | "source_lines"
        | "sections" | "relocations" | "discover" | "calls" | "xrefs")
}

fn row_height(row: &Row) -> Pixels {
    px(if row.target.is_some() || row.source.is_some() { 64. } else { REPORT_ROW_HEIGHT })
}

fn icon_action(panel: &Entity<AnalysisPanel>, id: &'static str, label: &'static str, icon: IconName, enabled: bool,
    run: fn(&mut AnalysisPanel, &mut Window, &mut Context<AnalysisPanel>),
) -> Button {
    let panel = panel.downgrade();
    Button::new(id).ghost().xsmall().icon(icon).accessibility_label(label).tooltip(label).disabled(!enabled)
        .on_click(move |_, window, cx| { let _ = panel.update(cx, |panel, cx| run(panel, window, cx)); })
}

impl AnalysisPanel {
    pub(super) fn report_menu(&self, panel: &Entity<Self>) -> impl IntoElement {
        let panel = panel.downgrade();
        let selected = self.query().kind.clone();
        Button::new("analysis-report-menu").label(title(&selected).to_owned()).tooltip(title(&selected).to_owned())
            .ghost().small().min_w_0().max_w(px(144.)).truncate().disabled(!self.ready())
            .dropdown_menu(move |menu, _, _| {
                Registry::standard().names().fold(menu, |menu, kind| {
                    let panel = panel.clone();
                    menu.item(PopupMenuItem::new(title(kind).to_owned()).on_click(move |_, window, cx| {
                        let _ = panel.update(cx, |panel, cx| panel.select_report(kind, window, cx));
                    }))
                })
            })
    }

    fn analysis_options(&self, panel: &Entity<Self>) -> impl IntoElement {
        let panel = panel.downgrade();
        let path = self.path().map(|path| display_path(&path));
        let raw = self.raw;
        let ready = self.ready();
        let can_open = self.picker.is_none() && self.writing.is_none();
        let pdb = self.pdb_available();
        let pdb_active = self.pdb_active();
        let can_pdb = ready && self.pdb_task.is_none() && !self.saving();
        let projection = self.query().kind == PROJECTION_REPORT;
        let hex = is_hex(&self.query().kind);
        let back = self.navigation.can_move(false);
        let forward = self.navigation.can_move(true);
        Button::new("analysis-options").ghost().xsmall().icon(IconName::Ellipsis)
            .accessibility_label("Analysis actions").tooltip("Analysis actions")
            .dropdown_menu(move |mut menu, _, _| {
                if let Some(path) = path.clone() {
                    menu = menu.label(path).separator();
                }
                let raw_panel = panel.clone();
                let commands: [(_, _, fn(&mut Self, &mut Window, &mut Context<Self>)); 3] = [
                    ("Open Binary", can_open, Self::pick),
                    ("Back", ready && back, |panel, window, cx| panel.move_history(false, window, cx)),
                    ("Forward", ready && forward, |panel, window, cx| panel.move_history(true, window, cx)),
                ];
                for (title, enabled, run) in commands {
                    let target = panel.clone();
                    menu = menu.item(PopupMenuItem::new(title).disabled(!enabled).on_click(move |_, window, cx| {
                        let _ = target.update(cx, |panel, cx| run(panel, window, cx));
                    }));
                }
                menu = menu.item(PopupMenuItem::new(if raw { "Use Auto for Open Binary" } else { "Configure Raw" })
                    .on_click(move |_, _, cx| {
                        let _ = raw_panel.update(cx, |panel, cx| { panel.raw = !raw; cx.notify(); });
                    }));
                if pdb {
                    let target = panel.clone();
                    menu = menu.item(PopupMenuItem::new(if pdb_active { "Replace PDB" } else { "Select PDB" })
                        .disabled(!can_pdb).on_click(move |_, window, cx| {
                            let _ = target.update(cx, |panel, cx| panel.pick_pdb(window, cx));
                        }));
                    if pdb_active {
                        let target = panel.clone();
                        menu = menu.item(PopupMenuItem::new("Detach PDB").disabled(!can_pdb).on_click(move |_, window, cx| {
                            let _ = target.update(cx, |panel, cx| panel.detach_pdb(window, cx));
                        }));
                    }
                }
                if projection {
                    let target = panel.clone();
                    menu = menu.item(PopupMenuItem::new("Edit Projection").disabled(!ready).on_click(move |_, window, cx| {
                        let _ = target.update(cx, |panel, cx| panel.open_projection(window, cx));
                    }));
                }
                if hex {
                    let target = panel.clone();
                    menu = menu.item(PopupMenuItem::new("Fit Page to View").disabled(!ready).on_click(move |_, window, cx| {
                        let _ = target.update(cx, |panel, cx| panel.fit_hex_page(window, cx));
                    }));
                }
                menu
            })
    }

    pub(super) fn select_report(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) {
        if kind == PROJECTION_REPORT {
            self.open_projection(window, cx);
            return;
        }
        if is_hex(kind) {
            self.choose_hex_source(kind, window, cx);
            return;
        }
        let mut query = self.query().clone();
        if query.kind != kind {
            query.kind = kind.into();
            query.filter.clear();
            query.skip = 0;
        }
        self.navigate(query, window, cx);
    }

    pub(super) fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() || !filterable(&self.query().kind) {
            return;
        }
        let mut query = self.query().clone();
        query.filter = self.filter.read(cx).value().to_string();
        query.skip = 0;
        self.navigate(query, window, cx);
    }

    pub(super) fn page(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut query = self.query().clone();
        query.skip = if forward {
            let Some(next) = self.report.as_ref().and_then(|report| report.next) else { return };
            next
        } else {
            query.skip.saturating_sub(query.count)
        };
        self.navigate(query, window, cx);
    }

    pub(super) fn set_page_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if is_hex(&self.query().kind) {
            return;
        }
        match self.page_size.read(cx).value().trim().parse::<std::num::NonZeroUsize>() {
            Ok(count) => {
                let mut query = self.query().clone();
                query.count = count.get();
                query.skip = 0;
                self.navigate(query, window, cx);
            }
            Err(_) => self.fail("Enter a positive decimal page size", cx),
        }
    }

    pub(super) fn detail(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.report.as_ref().and_then(|report| report.rows.get(ix)) else { return };
        let text = format!("{}\n\n{}", row.label, row.detail);
        self.detail.update(cx, |editor, cx| editor.set_value(text, window, cx));
        self.detail_row = Some(ix);
        cx.notify();
    }

    pub(super) fn attach(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(document), Some(report)) = (&self.document, &self.report) else { return };
        let query = self.query();
        let version = document.version();
        let mut text = format!(
            "{}\nBLAKE3 {}\nRevision {} ({})\n{} at {} (rows from {})\n",
            document.path().display(), document.original_digest(), version.revision, version.instance,
            title(&query.kind), format_address(query.at), query.skip + 1,
        );
        if filterable(&query.kind) && !query.filter.is_empty() {
            let _ = writeln!(text, "Filter {:?}", query.filter);
        }
        if self.text_report {
            text.push_str(&report.text);
        } else {
            for row in report.rows.iter().enumerate()
                .filter(|(ix, _)| self.detail_row.is_none_or(|selected| selected == *ix)).map(|(_, row)| row)
            {
                let at = row.at.map(format_address).unwrap_or_default();
                let to = row.target.map(format_address);
                let _ = writeln!(text, "{at} {}  {}", row.label, row.detail);
                if let Some(to) = to {
                    let _ = writeln!(text, "Target {to}");
                }
            }
        }
        if let Some(diagnostic) = &report.diagnostic {
            let _ = writeln!(text, "\nDiagnostic\n{diagnostic}");
        }
        cx.emit(AnalysisAction::Attach(text));
    }

    fn rows(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sizes = Rc::new(self.report.iter().flat_map(|report| &report.rows)
            .map(|row| size(px(0.), row_height(row))).collect());
        v_virtual_list(cx.entity(), "analysis-report-list", sizes, |panel, range, _, cx| {
            let view = cx.entity();
            range.filter_map(|ix| {
                let row = panel.report.as_ref()?.rows.get(ix)?;
                let extra_links = row.target.is_some() || row.source.is_some();
                let weak = view.downgrade();
                Some(v_flex().id(("analysis-row", ix)).test_support()
                    .h(row_height(row)).w_full().overflow_hidden().justify_center()
                    .child(h_flex().gap_1().min_w_0()
                        .when_some(row.at, |el, at| {
                            el.child(action(&view, ("row-address", ix), format_address(at), panel.ready(),
                                move |panel, window, cx| panel.follow_projection_row(at, window, cx))
                                .ghost().xsmall().font_family(cx.theme().mono_font_family.clone()))
                        })
                        .child(Button::new(("row-detail", ix)).ghost().xsmall().icon(IconName::Info)
                            .accessibility_label("Details").tooltip("Details")
                            .disabled(!panel.ready()).on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |panel, cx| panel.detail(ix, window, cx));
                            }))
                        .child(div().min_w_0().truncate().child(Label::new(row.label.clone()))))
                    .when(extra_links, |el| el.child(h_flex().gap_1().min_w_0()
                        .when_some(row.target, |el, at| {
                            el.child(action(&view, ("row-target", ix), format!("→ {}", format_address(at)),
                                panel.ready(), move |panel, window, cx| panel.follow_row_source(at, window, cx))
                                .ghost().xsmall().font_family(cx.theme().mono_font_family.clone()))
                        })
                        .when_some(row.source.as_ref(), |el, _| {
                            let weak = view.downgrade();
                            el.child(Button::new(("row-source", ix)).ghost().xsmall().icon(IconName::ExternalLink)
                                .accessibility_label("Open Source").tooltip("Open Source")
                                .disabled(!panel.ready()).on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |panel, cx| panel.open_report_source(ix, window, cx));
                                }))
                        })))
                    .child(div().min_w_0().truncate().text_sm().text_color(cx.theme().muted_foreground)
                        .child(Label::new(row.detail.clone()).line_height(px(16.)))))
            }).collect()
        }).track_scroll(&self.report_scroll).flex_1().w_full().min_h_0()
    }
}

impl Render for AnalysisPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let ready = self.ready();
        let can_open = self.picker.is_none() && self.writing.is_none();
        let query = self.query();
        let report = self.report.as_ref();
        let row_count = report.map_or(0, |report| report.rows.len());
        let hex = is_hex(&query.kind);
        let path = self.path();
        let header = h_flex().h(px(44.)).flex_shrink_0().w_full().min_w_0().gap_1().px_1()
            .border_b_1().border_color(cx.theme().border)
            .when(path.is_none(), |el| el
                .child(action(&view, "open-binary", "Open Binary", can_open, Self::pick).ghost())
                .child(div().flex_1()))
            .when_some(path.as_ref(), |el, path| el
                .child(self.report_menu(&view))
                .when(self.dirty(), |el| el.child(div().id("analysis-dirty").role(Role::Label)
                    .aria_label("Unsaved changes").test_support().flex_shrink_0()
                    .text_color(cx.theme().muted_foreground).child("*")))
                .when(!self.compact_header, |el| el.child(div().id("analysis-context-path").test_support()
                    .min_w_0().flex_1().truncate().text_sm().text_color(cx.theme().muted_foreground)
                    .child(display_path(path))))
                .child(div().flex_1().min_w_0().key_context("AnalysisAddress").when(!self.compact_header, |el| el.max_w(px(192.))).child(Input::new(&self.address)
                    .small().disabled(!ready).aria_label("Address")))
                .child(icon_action(&view, "go-to-address", "Go to Address", IconName::ArrowRight, ready, Self::go)))
            .child(self.analysis_options(&view));
        let report_actions = h_flex().w_full().justify_end().flex_shrink_0().gap_1().px_1()
            .border_t_1().border_color(cx.theme().border)
                .child(if self.request.is_some() {
                    icon_action(&view, "cancel-report", "Cancel Analysis", IconName::Close, true, Self::cancel_report)
                } else {
                    icon_action(&view, "reload-report", "Refresh", IconName::RefreshCw, ready, Self::refresh)
                })
                .child(self.export_menu(&view))
                .child(icon_action(&view, "attach-analysis", "Attach", IconName::Plus,
                    ready && self.accepted_stamp.is_some(), Self::attach));
        let weak = view.downgrade();
        let header = div().w_full().flex_shrink_0().on_children_prepainted(move |children, window, cx| {
            let Some(bounds) = children.first() else { return };
            let Some(view) = weak.upgrade() else { return };
            // Report selector, address, two icon buttons, gaps and usable path text.
            let compact = bounds.size.width < px(144. + 192. + 48. + 32. + 144.);
            if view.read(cx).compact_header != compact {
                window.defer(cx, move |_, cx| view.update(cx, |panel, cx| {
                    panel.compact_header = compact;
                    cx.notify();
                }));
            }
        }).child(header);
        v_flex().size_full().min_h_0().gap_1().child(header)
            .when(self.raw && self.raw_retry.is_none(), |el| el.child(h_flex().gap_1().flex_wrap()
                .child(self.raw_open.clone())
                .child(action(&view, "open-raw-binary", "Open Raw Binary", can_open, Self::pick).ghost())))
            .when_some(self.raw_retry.as_ref(), |el, (request, expanded)| el
                .child(h_flex().gap_1().flex_wrap().child(div().max_w_full().min_w_0().truncate()
                    .child(Label::new(request.path.file_name().unwrap_or(request.path.as_os_str()).to_string_lossy().into_owned())))
                    .when(!expanded, |el| el.child(action(&view, "show-raw-retry", "Open as Raw", can_open,
                        Self::show_raw_retry).ghost()))
                    .child(action(&view, "cancel-raw-retry", "Cancel", self.opening.is_none(), Self::cancel_open).ghost()))
                .when(*expanded, |el| el.child(self.raw_open.clone())
                    .child(action(&view, "retry-raw", "Open Raw Bytes", self.opening.is_none(), Self::retry_raw).ghost())))
            .when_some(self.image_selection.as_ref(), |el, pending| el.child(self.image_picker(pending, &view)))
            .when_some(self.pending_open.as_ref(), |el, request| el
                .child(Alert::warning("replace-analysis", format!("Opening {} would replace unsaved changes.",
                    request.path.display())))
                .child(h_flex().gap_1().flex_wrap()
                    .child(action(&view, "save-and-open", "Save and Open", !self.has_edit_drafts(), Self::save_and_open))
                    .child(action(&view, "discard-and-open", "Discard and Open", true, Self::discard_and_open))
                    .child(action(&view, "cancel-open", "Cancel", true, Self::cancel_open)))
                .when(self.has_edit_drafts(), |el| el.child(Label::new("Cancel to apply or clear the outstanding drafts."))))
            .when(path.is_some() && filterable(&query.kind), |el| el.child(h_flex().gap_1().px_1()
                .child(div().key_context("AnalysisFilter").child(Input::new(&self.filter).small()
                    .disabled(!ready).aria_label("Filter or search")))
                .child(action(&view, "apply-filter", if query.kind.starts_with("find") { "Find" } else { "Filter" },
                    ready, Self::search).ghost())))
            .when(!self.status.is_empty(), |el| el.child(Label::new(self.status.clone())))
            .when(self.request.is_some(), |el| el.child(Label::new("Analyzing…")))
            .when_some(self.error.clone(), |el, error| {
                el.child(Alert::error("analysis-error", error.clone()).test_text(error))
            })
            .when_some(report.and_then(|report| report.diagnostic.clone()), |el, diagnostic| el
                .child(div().id("analysis-diagnostic").max_h(px(100.)).overflow_y_scroll()
                    .child(Alert::warning("analysis-partial", diagnostic.clone()).test_text(diagnostic))))
            .when(report.is_some() && row_count == 0 && !self.text_report && !hex, |el| el.child(Label::new("No results")))
            .when(report.is_some() && self.text_report && query.kind == "decompile",
                |el| el.child(self.code_navigation(&view, cx)))
            .when(report.is_some() && self.text_report, |el| el.child(div().flex_1().min_h_0()
                .child(Editor::new(&self.code).readonly(true).size_full().aria_label("Analysis result"))))
            .when(path.is_some() && !self.text_report && !hex, |el| el.child(h_flex().gap_1().flex_wrap().px_1()
                .child(action(&view, "page-previous", "Previous", ready && query.skip > 0,
                    |panel, window, cx| panel.page(false, window, cx)).ghost())
                .when(row_count > 0, |el| el.child(Label::new(format!("Rows {}–{}", query.skip + 1, query.skip + row_count))))
                .child(action(&view, "page-next", "Next", ready && report.is_some_and(|report| report.next.is_some()),
                    |panel, window, cx| panel.page(true, window, cx)).ghost())
                .child(div().w(px(64.)).child(Input::new(&self.page_size).small().disabled(!ready)
                    .aria_label("Rows per page")))
                .child(icon_action(&view, "page-size", "Set Page Size", IconName::Check, ready, Self::set_page_size))))
            .when(row_count > 0 && !hex, |el| el.child(self.rows(cx)))
            .when(hex, |el| el.child(self.hex_view(window, cx)))
            .when(!hex && row_count == 0 && !self.text_report, |el| el.child(div().flex_1()))
            .when(self.detail_row.is_some(), |el| el
                .child(action(&view, "close-row-detail", "Close Details", true, |panel, _, cx| {
                    panel.detail_row = None;
                    cx.notify();
                }))
                .child(Editor::new(&self.detail).readonly(true).h(px(100.)).aria_label("Row details")))
            .when(path.is_some(), |el| el.child(report_actions))
    }
}
