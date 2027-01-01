use revers_agents_ui::AgentKeyAction;
use serde_json::Value;

use super::{BindingReason, BindingScope, WorkbenchBinding};

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    use AgentKeyAction::*;

    let (action, scope, confirmation) = match name {
        "agent::NewThread" => (NewThread, BindingScope::Agent, true),
        "agent::Chat" => (Send, BindingScope::AgentCompose, true),
        "revers_keymap::AddAgentHarness" => (AddHarness, BindingScope::Agent, true),
        "revers_keymap::FocusAgentCompose" => (FocusCompose, BindingScope::Agent, false),
        "revers_keymap::StopAgentTurn" => (Stop, BindingScope::AgentCompose, true),
        "revers_keymap::FocusThreadSearch" => (FocusThreadSearch, BindingScope::AgentThreads, false),
        "revers_keymap::NextVisibleThread" => (NextVisibleThread, BindingScope::AgentThreads, false),
        "revers_keymap::PreviousVisibleThread" => (PreviousVisibleThread, BindingScope::AgentThreads, false),
        "agent::AddSelectionToThread" => {
            if argument.is_none_or(|value| value.as_object().is_some_and(|options| options.is_empty())) {
                let command = super::super::palette::WorkbenchCommand::AttachSource;
                let action = super::command_action(command)?;
                return Some(Ok(WorkbenchBinding { action, scope: BindingScope::Source, confirmation: false }));
            }
            return Some(Err(BindingReason::InvalidArgument("Attach Selection takes no arguments")));
        }
        "agents_sidebar::ToggleThreadSwitcher" | "agent::ToggleSearch" => {
            return Some(Err(BindingReason::Unsupported("Revers provides an explicit, filterable Threads view")));
        }
        _ => return None,
    };
    Some(if argument.is_none_or(|value| value.as_object().is_some_and(|options| options.is_empty())) {
        Ok(WorkbenchBinding { action: Box::new(action), scope, confirmation })
    } else {
        Err(BindingReason::InvalidArgument("This agent action takes no arguments"))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::{KeyBindingContextPredicate, Keystroke, TestAppContext, VisualTestContext};

    use crate::keymaps::{
        catalog::{ActionSpec, BindingCandidate, BindingIntent, BindingOrigin, SourceId},
        install::{self, ApplyState, BindingDisposition},
    };
    use crate::workspace::{palette::WorkbenchCommand, tests::{frame, open}};

    #[gpui_kit::test]
    fn prepared_acp_shortcuts_match_the_focused_agent_draft(cx: &mut TestAppContext) {
        let target = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("target");
        let folder = tempfile::Builder::new().prefix("agent-shortcuts-").tempdir_in(target).unwrap();
        let (handle, workspace) = open(cx, folder.path().to_owned());
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        frame(&mut visual);
        let bind = |keys: &str, name: &str, context: &str, order| {
            let origin = BindingOrigin { source: SourceId::UserKeymap, section: 0, order, span: 0..0 };
            BindingCandidate {
                origin: origin.clone(), keys: keys.into(), context: Some(Arc::from(context)),
                predicate: Some(Arc::new(KeyBindingContextPredicate::parse(context).unwrap())),
                use_key_equivalents: false, source_rank: Some(0),
                intent: BindingIntent::Bind(ActionSpec { name: name.into(), argument: None, origin }),
            }
        };
        let binds = [
            bind("ctrl-n", "agent::NewThread", "AcpThread", 0),
            bind("ctrl-enter", "agent::Chat", "AcpThread > Editor && use_modifier_to_send", 1),
            bind("enter", "agent::Chat", "AcpThread > Editor && use_modifier_to_send", 2),
        ];
        visual.update(|window, cx| {
            let mut profile = install::prepare(&binds, true, cx).unwrap();
            assert!(profile.outcomes()[..2].iter().all(|row| matches!(row.outcome, BindingDisposition::Bound { .. })));
            assert!(matches!(profile.outcomes()[2].outcome,
                BindingDisposition::Unsupported(super::BindingReason::ProtectedContext(_))));
            assert_eq!(install::apply(&mut profile, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
            workspace.update(cx, |workspace, cx| workspace.execute(WorkbenchCommand::Agent, window, cx));
        });
        frame(&mut visual);
        frame(&mut visual);
        visual.update(|window, cx| {
            let context = window.context_stack();
            let map = cx.key_bindings();
            let action = |keys| {
                let keys = [Keystroke::parse(keys).unwrap()];
                map.borrow().bindings_for_input(&keys, &context).0.first().map(|binding| binding.action().name())
            };
            assert_eq!(action("ctrl-n"), Some("agent::NewThread"));
            assert_eq!(action("ctrl-enter"), Some("agent::Chat"));
            assert_ne!(action("enter"), Some("agent::Chat"));
        });
    }
}
