use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectUp};
use gpui_kit::component::WindowExt;
use gpui_kit::component::command::CommandState;
use gpui_kit::*;
use serde_json::Value;

use super::{BindingReason, BindingScope, MenuCommand, WorkbenchBinding};
use crate::workspace::palette::WorkbenchCommand;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkbenchOperation {
    TabAt(usize),
    LastTab,
    AlternateTab,
    AdjacentTab { forward: bool, wrap: bool },
    ExpandFile,
    CollapseFile,
    OpenFile,
    OpenFilesContextMenu,
    NextFile,
    PreviousFile,
    ParentFile,
    DismissSourceSearch,
    FocusSourceEditor,
    ToggleReplace,
    ToggleRegex,
    ToggleWholeWord,
    ToggleCaseSensitive,
    ReplaceNext,
    ReplaceAll,
    ToggleProjectSearchFocus,
    FileFinderNext,
    FileFinderPrevious,
}

pub(crate) fn resolve_file_finder_cycle(
    name: &str, argument: Option<&Value>,
) -> Option<Result<WorkbenchBinding, BindingReason>> {
    let (id, operation) = match name {
        "file_finder::Toggle" => ("revers_keymap::FindFile", WorkbenchOperation::FileFinderNext),
        "file_finder::SelectPrevious" => ("file_finder::SelectPrevious", WorkbenchOperation::FileFinderPrevious),
        _ => return None,
    };
    if argument.is_some_and(|value| !value.as_object().is_some_and(|options| options.is_empty())) {
        return Some(Err(BindingReason::InvalidArgument("This File Finder action takes no options")));
    }
    Some(Ok(WorkbenchBinding {
        action: Box::new(WorkbenchAction { id, operation }), scope: BindingScope::FileFinder, confirmation: false,
    }))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WorkbenchAction {
    id: &'static str,
    pub(crate) operation: WorkbenchOperation,
}

impl Action for WorkbenchAction {
    fn boxed_clone(&self) -> Box<dyn Action> { Box::new(*self) }

    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn name(&self) -> &'static str { self.id }

    fn name_for_type() -> &'static str { "revers_keymap::WorkbenchAction" }

    fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Resolve this action with the owning workbench scope")
    }
}

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    use WorkbenchOperation::*;

    if name == "workspace::Open" {
        let open = match argument {
            None => None,
            Some(Value::Object(options)) if options.is_empty() => None,
            Some(Value::Object(options)) if options.len() == 1 => match options.get("create_new_window") {
                Some(Value::Bool(value)) => Some(*value),
                Some(Value::Null) => None,
                _ => return Some(Err(BindingReason::InvalidArgument("create_new_window must be a boolean"))),
            },
            _ => return Some(Err(BindingReason::InvalidArgument("Open accepts only create_new_window"))),
        };
        if open == Some(true) {
            return Some(Err(BindingReason::Unsupported("Opening the selection in a new window is unavailable")));
        }
        let command = match std::env::consts::OS {
            "windows" | "linux" => WorkbenchCommand::OpenFolder,
            "macos" => WorkbenchCommand::OpenPath,
            _ => return Some(Err(BindingReason::Unsupported("No equivalent system Open picker on this platform"))),
        };
        let action = super::command_action(command)
            .ok_or(BindingReason::Unsupported("The native Open picker is unavailable"));
        return Some(action.map(|action| WorkbenchBinding { action, scope: BindingScope::Workbench, confirmation: false }));
    }

    let bind = |id, operation, scope| WorkbenchBinding {
        action: Box::new(WorkbenchAction { id, operation }), scope, confirmation: false,
    };
    if name == "vim::ToggleProjectPanelFocus" {
        return Some(if argument.is_none_or(|value| value.as_object().is_some_and(|options| options.is_empty())) {
            super::command_action(WorkbenchCommand::ToggleFilesFocus)
                .map(|action| WorkbenchBinding { action, scope: BindingScope::ProjectFiles, confirmation: false })
                .ok_or(BindingReason::Unsupported("The Files focus toggle is unavailable"))
        } else {
            Err(BindingReason::InvalidArgument("This Files action takes no arguments"))
        });
    }
    if matches!(name, "pane::ActivateItem" | "pane::ActivateItemAt") {
        let index = argument.and_then(Value::as_u64).and_then(|value| usize::try_from(value).ok());
        return Some(index.map(|index| bind("pane::ActivateItem", TabAt(index), BindingScope::Source))
            .ok_or(BindingReason::InvalidArgument("Tab activation requires an unsigned zero-based index")));
    }
    if let Some((id, forward)) = match name {
        "pane::ActivatePreviousItem" => Some(("pane::ActivatePreviousItem", false)),
        "pane::ActivateNextItem" => Some(("pane::ActivateNextItem", true)),
        _ => None,
    } {
        let wrap = match argument {
            None => true,
            Some(Value::Object(options)) if options.is_empty() => true,
            Some(Value::Object(options)) if options.len() == 1 => match options.get("wrap_around").and_then(Value::as_bool) {
                Some(wrap) => wrap,
                None => return Some(Err(BindingReason::InvalidArgument("wrap_around must be a boolean"))),
            },
            _ => return Some(Err(BindingReason::InvalidArgument("Tab movement accepts only wrap_around"))),
        };
        if wrap {
            let command = if forward { crate::editor::EditorCommand::NextTab } else { crate::editor::EditorCommand::PreviousTab };
            let action = crate::editor::keymap::editor_command_action(command)?;
            return Some(Ok(WorkbenchBinding { action, scope: BindingScope::Source, confirmation: false }));
        }
        return Some(Ok(bind(id, AdjacentTab { forward, wrap }, BindingScope::Source)));
    }
    let (id, operation, scope) = match name {
        "pane::ActivateLastItem" => ("pane::ActivateLastItem", LastTab, BindingScope::Source),
        "pane::AlternateFile" => ("pane::AlternateFile", AlternateTab, BindingScope::Source),
        "project_panel::ExpandSelectedEntry" => ("project_panel::ExpandSelectedEntry", ExpandFile, BindingScope::ProjectFiles),
        "project_panel::CollapseSelectedEntry" => ("project_panel::CollapseSelectedEntry", CollapseFile, BindingScope::ProjectFiles),
        "project_panel::Open" => ("project_panel::Open", OpenFile, BindingScope::ProjectFiles),
        "project_panel::OpenPermanent" => ("project_panel::OpenPermanent", OpenFile, BindingScope::ProjectFiles),
        "project_panel::OpenContextMenu" =>
            ("project_panel::OpenContextMenu", OpenFilesContextMenu, BindingScope::ProjectFiles),
        "vim::MenuSelectNext" => ("vim::MenuSelectNext", NextFile, BindingScope::ProjectFiles),
        "vim::MenuSelectPrevious" => ("vim::MenuSelectPrevious", PreviousFile, BindingScope::ProjectFiles),
        "project_panel::SelectParent" => ("project_panel::SelectParent", ParentFile, BindingScope::ProjectFiles),
        "buffer_search::UseSelectionForFind" => {
            return Some(Err(BindingReason::Unsupported("Kit cannot open a seeded buffer search without moving editor focus")));
        }
        "buffer_search::Dismiss" => ("buffer_search::Dismiss", DismissSourceSearch, BindingScope::SourceSearch),
        "buffer_search::FocusEditor" => ("buffer_search::FocusEditor", FocusSourceEditor, BindingScope::SourceSearch),
        "search::ToggleReplace" => ("search::ToggleReplace", ToggleReplace, BindingScope::SourceSearch),
        "search::ToggleRegex" => ("search::ToggleRegex", ToggleRegex, BindingScope::SourceSearch),
        "search::ToggleWholeWord" => ("search::ToggleWholeWord", ToggleWholeWord, BindingScope::SourceSearch),
        "search::ToggleCaseSensitive" => ("search::ToggleCaseSensitive", ToggleCaseSensitive, BindingScope::SourceSearch),
        "search::ReplaceNext" => ("search::ReplaceNext", ReplaceNext, BindingScope::SourceSearch),
        "search::ReplaceAll" => ("search::ReplaceAll", ReplaceAll, BindingScope::SourceSearch),
        "project_search::ToggleFocus" =>
            ("project_search::ToggleFocus", ToggleProjectSearchFocus, BindingScope::ProjectSearch),
        "pane::GoBack" | "pane::GoForward" | "pane::ReopenClosedItem" => {
            return Some(Err(BindingReason::Unsupported("Source has no matching pane navigation or closed-tab history")));
        }
        _ => return None,
    };
    Some(if argument.is_none_or(|value| value.as_object().is_some_and(|options| options.is_empty())) {
        Ok(bind(id, operation, scope))
    } else {
        Err(BindingReason::InvalidArgument("This workbench action takes no arguments"))
    })
}

pub(crate) fn command_menu_context(owner: &'static str) -> KeyContext {
    let mut context = KeyContext::default();
    context.add(owner);
    for action in [MenuCommand::Confirm, MenuCommand::Cancel, MenuCommand::SelectNext, MenuCommand::SelectPrevious] {
        context.add(action.context());
    }
    context
}

pub(crate) fn command_menu(
    state: &Entity<CommandState>, action: MenuCommand, window: &mut Window, cx: &mut App,
) {
    let focus = state.read(cx).focus_handle(cx);
    if !focus.contains_focused(window, cx) || input_is_composing(window, cx) {
        cx.propagate();
        return;
    }
    let native: &dyn Action = match action {
        MenuCommand::Confirm => &Confirm { secondary: false },
        MenuCommand::Cancel => &Cancel,
        MenuCommand::SelectNext => &SelectDown,
        MenuCommand::SelectPrevious => &SelectUp,
        _ => {
            cx.propagate();
            return;
        }
    };
    if let Some(focus) = window.focused(cx) {
        focus.dispatch_action(native, window, cx);
        cx.stop_propagation();
    }
}

pub(crate) fn input_is_composing(window: &mut Window, cx: &mut App) -> bool {
    window.focused_input(cx).is_some_and(|input| {
        input.as_input().is_some_and(|state| state.read(cx).is_composing())
            || input.as_editor().is_some_and(|state| state.read(cx).is_composing())
    })
}
