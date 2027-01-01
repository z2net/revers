use gpui_kit::*;
use revers_api::{Change, PROJECTION_REPORT, Registry};

use crate::{AnalysisPanel, export::Kind};

macro_rules! panel_commands {
    ($name:ident, [$($variant:ident),+ $(,)?]) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $(concat!("revers_keymap::", stringify!($variant)) => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl Action for $name {
            fn boxed_clone(&self) -> Box<dyn Action> { Box::new(*self) }
            fn partial_eq(&self, action: &dyn Action) -> bool { action.as_any().downcast_ref::<Self>() == Some(self) }
            fn name(&self) -> &'static str {
                match self { $(Self::$variant => concat!("revers_keymap::", stringify!($variant)),)+ }
            }
            fn name_for_type() -> &'static str { concat!("revers_keymap::", stringify!($name)) }
            fn build(_: serde_json::Value) -> anyhow::Result<Box<dyn Action>> {
                anyhow::bail!("Resolve this action through the keyboard profile")
            }
        }
    };
}

panel_commands!(HexShortcut, [
    HexLeft, HexRight, HexUp, HexDown, HexRowStart, HexRowEnd, HexPageUp, HexPageDown,
    HexFind, HexGoToOffset, HexEditBytes, HexFindNext, HexFindPrevious,
    HexCloseField, HexSubmitOffset, HexPreviewBytes, HexFindText, HexFindBytes,
]);

panel_commands!(AnalysisShortcut, [
    AnalysisBack, AnalysisForward, AnalysisPreviousPage, AnalysisNextPage,
    AnalysisFocusAddress, AnalysisGoToAddress, AnalysisFocusFilter, AnalysisFilter,
    AnalysisRefresh, AnalysisCancel, AnalysisNextRow, AnalysisPreviousRow, AnalysisFollowRow,
    AnalysisOpenRowSource, AnalysisCloseDetails, AnalysisFitHexPage, AnalysisAttachReport,
    AnalysisChooseSymbols, AnalysisDetachSymbols, AnalysisEditProjection,
    AnalysisLoadAnnotation, AnalysisPreviewPatch, AnalysisUndo, AnalysisRedo,
    AnalysisExportOriginal, AnalysisExportWorking, AnalysisExportPage, AnalysisExportObservations,
]);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnalysisReportShortcut(&'static str);

impl AnalysisReportShortcut {
    pub fn from_report(report: &str) -> Option<Self> {
        Registry::standard().names().find(|&kind| kind == report).map(Self)
    }

    pub fn open(self, panel: &mut AnalysisPanel, window: &mut Window, cx: &mut Context<AnalysisPanel>) -> bool {
        if panel.keymap_blocked(window, cx) || !panel.ready()
            || window.context_stack().iter().any(|context| context.contains("Input"))
        {
            return false;
        }
        panel.select_report(self.0, window, cx);
        true
    }
}

impl Action for AnalysisReportShortcut {
    fn boxed_clone(&self) -> Box<dyn Action> { Box::new(*self) }
    fn partial_eq(&self, action: &dyn Action) -> bool { action.as_any().downcast_ref::<Self>() == Some(self) }
    fn name_for_type() -> &'static str { "revers_keymap::AnalysisOpenReport" }
    fn name(&self) -> &'static str { Self::name_for_type() }
    fn build(_: serde_json::Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Resolve this action through the keyboard profile")
    }
}

pub fn hex_default_bindings() -> Vec<KeyBinding> {
    use HexShortcut::*;

    const GRID: &str = "Hex";
    const ALL: &str = "Hex || ((HexFindInput || HexOffsetInput || HexEditInput) > Input)";
    const FIND: &str = "Hex || (HexFindInput > Input)";
    const OPEN: &str = "(HexFieldOpen > Hex) || ((HexFindInput || HexOffsetInput || HexEditInput) > Input)";
    let mut keys = vec![
        KeyBinding::new("left", HexLeft, Some(GRID)), KeyBinding::new("right", HexRight, Some(GRID)),
        KeyBinding::new("up", HexUp, Some(GRID)), KeyBinding::new("down", HexDown, Some(GRID)),
        KeyBinding::new("home", HexRowStart, Some(GRID)), KeyBinding::new("end", HexRowEnd, Some(GRID)),
        KeyBinding::new("pageup", HexPageUp, Some(GRID)), KeyBinding::new("pagedown", HexPageDown, Some(GRID)),
        KeyBinding::new("ctrl-f", HexFind, Some(ALL)), KeyBinding::new("ctrl-g", HexGoToOffset, Some(ALL)),
        KeyBinding::new("f2", HexEditBytes, Some(GRID)), KeyBinding::new("f3", HexFindNext, Some(FIND)),
        KeyBinding::new("shift-f3", HexFindPrevious, Some(FIND)), KeyBinding::new("escape", HexCloseField, Some(OPEN)),
    ];
    if cfg!(target_os = "macos") {
        keys.push(KeyBinding::new("cmd-f", HexFind, Some(ALL)));
    }
    keys
}

impl AnalysisPanel {
    pub(crate) fn keymap_blocked(&self, window: &mut Window, cx: &mut App) -> bool {
        use gpui_kit::component::WindowExt;
        window.active_dialog(cx).is_some() || self.pending_open.is_some() || self.raw_retry.is_some()
            || self.image_selection.is_some()
            || window.context_stack().iter().any(|context| context.contains("PopupMenu"))
            || window.focused_input(cx).is_some_and(|input| {
                input.as_input().is_some_and(|input| input.read(cx).is_composing())
                    || input.as_editor().is_some_and(|editor| editor.read(cx).is_composing())
            })
    }

    pub fn handle_shortcut(
        &mut self, action: AnalysisShortcut, pane: &str, window: &mut Window, cx: &mut Context<Self>,
    ) -> bool {
        use AnalysisShortcut::*;

        if self.keymap_blocked(window, cx) || !self.ready() {
            return false;
        }
        let query = self.query();
        let hex = crate::hex::is_hex(&query.kind);
        let grid = pane == "Analysis" && self.hex_grid_focused(window);
        let text_focus = window.context_stack().iter().any(|context| context.contains("Input"));
        let table = pane == "Analysis" && !text_focus && !hex && !self.text_report;
        let changes = (pane == "Changes" || (grid && self.hex_edit_open())) && !text_focus;
        let filterable = crate::reports::filterable(&query.kind);
        let analysis = pane == "Analysis" && !text_focus && !grid;
        match action {
            AnalysisBack | AnalysisForward if pane == "Navigate" || analysis || grid => {
                self.move_history(action == AnalysisForward, window, cx);
            }
            AnalysisPreviousPage | AnalysisNextPage if table => self.page(action == AnalysisNextPage, window, cx),
            AnalysisFocusAddress if analysis => self.address.update(cx, |input, cx| input.focus(window, cx)),
            AnalysisGoToAddress if pane == "Analysis" && self.address.read(cx).focus_handle(cx).is_focused(window) =>
                self.go(window, cx),
            AnalysisFocusFilter if analysis && filterable => self.filter.update(cx, |input, cx| input.focus(window, cx)),
            AnalysisFilter if pane == "Analysis" && filterable && self.filter.read(cx).focus_handle(cx).is_focused(window) =>
                self.search(window, cx),
            AnalysisRefresh if analysis && self.request.is_none() => self.refresh(window, cx),
            AnalysisCancel if analysis && self.request.is_some() => self.cancel_report(window, cx),
            AnalysisNextRow | AnalysisPreviousRow if table => {
                let count = self.report.as_ref().map_or(0, |report| report.rows.len());
                if count == 0 { return false; }
                let index = if action == AnalysisNextRow {
                    self.detail_row.map_or(0, |index| index.saturating_add(1).min(count - 1))
                } else {
                    self.detail_row.map_or(count - 1, |index| index.saturating_sub(1))
                };
                self.detail(index, window, cx);
                self.report_scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            }
            AnalysisFollowRow if table => {
                let Some(row) = self.detail_row
                    .and_then(|index| self.report.as_ref()?.rows.get(index)) else { return false; };
                if let Some(target) = row.target {
                    self.follow_row_source(target, window, cx);
                } else if let Some(at) = row.at {
                    self.follow_projection_row(at, window, cx);
                } else {
                    return false;
                }
            }
            AnalysisOpenRowSource if table => {
                let Some(index) = self.detail_row else { return false; };
                self.open_report_source(index, window, cx);
            }
            AnalysisCloseDetails if table && self.detail_row.is_some() => {
                self.detail_row = None;
                cx.notify();
            }
            AnalysisFitHexPage if grid => self.fit_hex_page(window, cx),
            AnalysisAttachReport if analysis && self.accepted_stamp.is_some() => self.attach(window, cx),
            AnalysisChooseSymbols if analysis && self.pdb_available() && self.pdb_task.is_none() && !self.saving() =>
                self.pick_pdb(window, cx),
            AnalysisDetachSymbols if analysis && self.pdb_active() && self.pdb_task.is_none() && !self.saving() =>
                self.detach_pdb(window, cx),
            AnalysisEditProjection if analysis && query.kind == PROJECTION_REPORT => self.open_projection(window, cx),
            AnalysisLoadAnnotation if pane == "Changes" && changes => self.load_annotation(window, cx),
            AnalysisPreviewPatch if pane == "Changes" && changes => self.preview_patch(window, cx),
            AnalysisUndo if changes => self.change(Change::Undo, window, cx),
            AnalysisRedo if changes => self.change(Change::Redo, window, cx),
            AnalysisExportOriginal | AnalysisExportWorking | AnalysisExportPage | AnalysisExportObservations
                if analysis || (grid && action == AnalysisExportWorking) =>
            {
                let kind = match action {
                    AnalysisExportOriginal => Kind::Original, AnalysisExportWorking => Kind::Working,
                    AnalysisExportPage => Kind::Page, _ => Kind::Observations,
                };
                self.pick_export(kind, window, cx);
            }
            _ => return false,
        }
        true
    }
}
