use gpui_kit::component::WindowExt;
use gpui_kit::{Action, App, Window};
use serde_json::Value;

use super::{BindingReason, BindingScope, WorkbenchBinding};
use crate::editor::keymap::EditorBinding;

pub(super) struct SourceSequence(Vec<Box<dyn Action>>);

impl Action for SourceSequence {
    fn boxed_clone(&self) -> Box<dyn Action> {
        Box::new(Self(self.0.iter().map(|action| action.boxed_clone()).collect()))
    }

    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>().is_some_and(|other| {
            self.0.len() == other.0.len()
                && self.0.iter().zip(&other.0).all(|(left, right)| left.partial_eq(right.as_ref()))
        })
    }

    fn name(&self) -> &'static str { Self::name_for_type() }

    fn name_for_type() -> &'static str { "action::Sequence" }

    fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Resolve sequences with the typed keymap registry")
    }
}

impl SourceSequence {
    pub(super) fn dispatch(&self, window: &mut Window, cx: &mut App) {
        let Some(focus) = window.focused(cx) else {
            cx.propagate();
            return;
        };
        if window.active_dialog(cx).is_some()
            || !window.context_stack().iter().any(|context| context.contains("SourceBuffer"))
            || window.context_stack().iter().any(|context| context.contains("SourceCommandMode") || context.contains("menu"))
        {
            cx.propagate();
            return;
        }
        for action in &self.0 {
            if window.focused(cx).as_ref() != Some(&focus) || window.active_dialog(cx).is_some() {
                break;
            }
            focus.dispatch_action(action.as_ref(), window, cx);
        }
        cx.stop_propagation();
    }
}

pub(super) fn is_sequence(name: &str) -> bool {
    matches!(name, "action::Sequence" | "revers_keymap::SourceSequence")
}

pub(super) fn resolve(argument: Option<&Value>) -> Result<WorkbenchBinding, BindingReason> {
    let items = sequence_items(argument)?;
    let mut pending = vec![items.iter()];
    let mut actions = Vec::new();
    while let Some(items) = pending.last_mut() {
        let Some(item) = items.next() else {
            pending.pop();
            continue;
        };
        let (name, argument) = match item {
            Value::Null => continue,
            Value::String(name) => (name.as_str(), None),
            Value::Array(values) if values.len() == 2 => {
                let name = values[0].as_str().ok_or(BindingReason::InvalidArgument("Sequence action must have a name"))?;
                (name, Some(&values[1]))
            }
            _ => return Err(BindingReason::InvalidArgument("Sequence items must be actions or null")),
        };
        if is_sequence(name) {
            pending.push(sequence_items(argument)?.iter());
            continue;
        }
        let binding = super::resolve(name, argument)?;
        if !matches!(binding.scope, BindingScope::Source | BindingScope::SourceBuffer) || binding.confirmation
            || !binding.action.as_any().downcast_ref::<EditorBinding>()
                .is_some_and(|action| action.is_synchronous_source_sequence_step())
        {
            return Err(BindingReason::Unsupported("Sequence steps must be supported synchronous Source operations"));
        }
        actions.push(binding.action);
    }
    if actions.is_empty() {
        return Err(BindingReason::Unsupported("The sequence contains no operations"));
    }
    Ok(WorkbenchBinding { action: Box::new(SourceSequence(actions)), scope: BindingScope::SourceBuffer, confirmation: false })
}

fn sequence_items(argument: Option<&Value>) -> Result<&[Value], BindingReason> {
    argument.and_then(Value::as_array).map(Vec::as_slice)
        .ok_or(BindingReason::InvalidArgument("Sequence requires an array of actions"))
}

