use serde_json::Value;

use crate::editor::LanguageServerCommand;

use super::{BindingReason, BindingScope, WorkbenchBinding, WorkbenchCommand, command_action};

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    use LanguageServerCommand::*;
    let command = match name {
        "diagnostics::Deploy" | "revers_keymap::Diagnostics" => Diagnostics,
        "editor::GoToDefinition" | "revers_keymap::Definition" => Definition,
        "editor::FindAllReferences" | "revers_keymap::References" => References,
        "editor::Hover" | "revers_keymap::Hover" => Hover,
        "editor::ShowCompletions" | "revers_keymap::Complete" => Complete,
        "editor::Rename" | "revers_keymap::Rename" => Rename,
        "revers_keymap::ConnectLanguageServer" => Connect,
        "revers_keymap::StopLanguageServer" => Stop,
        _ => return None,
    };
    if let Some(argument) = argument {
        let Some(options) = argument.as_object() else {
            return Some(Err(BindingReason::InvalidArgument("Language server action options must be an object")));
        };
        for (field, value) in options {
            match (command, field.as_str(), value) {
                (Definition | References, "open_results_in", Value::Null) => {}
                (Definition | References, "open_results_in", Value::String(_))
                | (References, "always_open_multibuffer", Value::Bool(_)) => return Some(Err(
                    BindingReason::Unsupported("Revers opens language results in its own list or the current Source view"),
                )),
                _ => return Some(Err(BindingReason::InvalidArgument("This language server action option is invalid"))),
            }
        }
    }
    Some(command_action(WorkbenchCommand::SourceLanguageServer(command))
        .ok_or(BindingReason::Unsupported("The Source language server does not expose this action"))
        .map(|action| WorkbenchBinding {
            action, scope: BindingScope::SourceBuffer, confirmation: matches!(command, Connect | Rename),
        }))
}
