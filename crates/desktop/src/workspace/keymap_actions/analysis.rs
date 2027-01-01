use gpui_kit::*;
use revers_views::keymap::{AnalysisReportShortcut, AnalysisShortcut, HexShortcut};
use serde_json::Value;

use super::{BindingReason, BindingScope, WorkbenchBinding, Workspace};

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    if name == AnalysisReportShortcut::name_for_type() {
        return Some(argument.and_then(Value::as_object).filter(|options| options.len() == 1)
            .and_then(|options| options.get("report")).and_then(Value::as_str)
            .and_then(AnalysisReportShortcut::from_report)
            .map(|report| WorkbenchBinding { action: Box::new(report), scope: BindingScope::Analysis, confirmation: false })
            .ok_or(BindingReason::InvalidArgument("Specify one existing analysis report by its report ID")));
    }
    let (action, scope, confirmation): (Box<dyn Action>, _, bool) = if let Some(action) = HexShortcut::from_name(name) {
        use HexShortcut::*;
        let scope = match action {
            HexFind | HexGoToOffset | HexCloseField => BindingScope::HexCommand,
            HexFindNext | HexFindPrevious => BindingScope::HexSearch,
            HexFindText | HexFindBytes => BindingScope::HexFindField,
            HexSubmitOffset => BindingScope::HexOffset,
            HexPreviewBytes => BindingScope::HexEdit,
            _ => BindingScope::Hex,
        };
        (Box::new(action), scope, false)
    } else {
        use AnalysisShortcut::*;
        let action = AnalysisShortcut::from_name(name)?;
        let scope = match action {
            AnalysisBack | AnalysisForward => BindingScope::AnalysisOrHexGrid,
            AnalysisGoToAddress => BindingScope::AnalysisAddress,
            AnalysisFilter => BindingScope::AnalysisFilter,
            AnalysisFitHexPage => BindingScope::Hex,
            AnalysisExportWorking => BindingScope::AnalysisOrHexGrid,
            AnalysisLoadAnnotation | AnalysisPreviewPatch | AnalysisUndo | AnalysisRedo => BindingScope::Changes,
            _ => BindingScope::Analysis,
        };
        let confirmation = matches!(action, AnalysisChooseSymbols | AnalysisEditProjection | AnalysisExportOriginal
            | AnalysisExportWorking | AnalysisExportPage | AnalysisExportObservations);
        (Box::new(action), scope, confirmation)
    };
    Some(if argument.is_none_or(|value| value.as_object().is_some_and(|options| options.is_empty())) {
        Ok(WorkbenchBinding { action, scope, confirmation })
    } else {
        Err(BindingReason::InvalidArgument("This analysis action takes no arguments"))
    })
}

pub(super) fn routes<T: InteractiveElement>(root: T, cx: &Context<Workspace>) -> T {
    root.on_action(cx.listener(|workspace, action: &AnalysisReportShortcut, window, cx| {
        if workspace.closing || !workspace.layout().panel_focused("Analysis", window, cx)
            || !workspace.analysis.update(cx, |panel, cx| action.open(panel, window, cx))
        {
            cx.propagate();
        }
    })).on_action(cx.listener(|workspace, action: &AnalysisShortcut, window, cx| {
        let owns_focus = ["Analysis", "Navigate", "Changes"].into_iter()
            .find(|pane| workspace.layout().panel_focused(pane, window, cx));
        if workspace.closing || !owns_focus.is_some_and(|pane| {
            workspace.analysis.update(cx, |panel, cx| panel.handle_shortcut(*action, pane, window, cx))
        }) {
            cx.propagate();
        }
    }))
}
