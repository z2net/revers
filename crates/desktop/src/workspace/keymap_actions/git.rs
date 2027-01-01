use gpui_kit::*;
use serde_json::Value;

use super::{BindingReason, BindingScope, MenuCommand, WorkbenchBinding, WorkbenchCommand, command_action};

gpui_kit::actions!(git_panel, [PreviousEntry, NextEntry, FirstEntry, LastEntry]);

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    let (action, scope): (Box<dyn Action>, _) = match name {
        "git_panel::PreviousEntry" => (Box::new(PreviousEntry), BindingScope::Menu(MenuCommand::SelectPrevious)),
        "git_panel::NextEntry" => (Box::new(NextEntry), BindingScope::Menu(MenuCommand::SelectNext)),
        "git_panel::FirstEntry" => (Box::new(FirstEntry), BindingScope::Menu(MenuCommand::SelectFirst)),
        "git_panel::LastEntry" => (Box::new(LastEntry), BindingScope::Menu(MenuCommand::SelectLast)),
        "git_panel::FocusChanges" | "git_panel::ActivateChangesTab" =>
            (command_action(WorkbenchCommand::GitChanges)?, BindingScope::Workbench),
        _ => return None,
    };
    Some(if argument.is_none() {
        Ok(WorkbenchBinding { action, scope, confirmation: false })
    } else {
        Err(BindingReason::InvalidArgument("This Git Changes action takes no arguments"))
    })
}
