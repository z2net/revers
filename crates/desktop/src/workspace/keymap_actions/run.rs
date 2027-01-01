use std::sync::Arc;

use gpui_kit::component::WindowExt;
use gpui_kit::*;
use serde_json::Value;

use crate::shell::TaskSelection;

use super::{BindingReason, BindingScope, WorkbenchBinding, Workspace, routed_action, workbench};
use super::super::palette::WorkbenchCommand;

gpui_kit::actions!(revers_keymap, [ReviewSavedScript, ReviewUnchangedTask, StopOwnedRun]);

#[derive(Clone, PartialEq)]
struct ReviewNamedTask(String);

impl Action for ReviewNamedTask {
    fn boxed_clone(&self) -> Box<dyn Action> { Box::new(self.clone()) }

    fn partial_eq(&self, action: &dyn Action) -> bool { action.as_any().downcast_ref::<Self>() == Some(self) }

    fn name(&self) -> &'static str { Self::name_for_type() }

    fn name_for_type() -> &'static str { "revers_keymap::ReviewNamedTask" }

    fn build(_: Value) -> anyhow::Result<Box<dyn Action>> {
        anyhow::bail!("Resolve named tasks with the typed keymap registry")
    }
}

pub(super) fn review_script_action() -> Box<dyn Action> {
    Box::new(ReviewSavedScript)
}

pub(super) fn stop_action() -> Box<dyn Action> {
    Box::new(StopOwnedRun)
}

pub(super) fn unbind_actions(name: &str) -> Option<[WorkbenchBinding; 2]> {
    let actions: [Option<Box<dyn Action>>; 2] = match name {
        "task::Spawn" => [
            routed_action(WorkbenchCommand::RunProjectTask),
            Some(Box::new(ReviewNamedTask(String::new()))),
        ],
        "task::Rerun" => [routed_action(WorkbenchCommand::RepeatProjectTask), Some(Box::new(ReviewUnchangedTask))],
        _ => return None,
    };
    let [first, second] = actions;
    Some([
        binding(first, BindingScope::Workbench, true).ok()?,
        binding(second, BindingScope::Workbench, true).ok()?,
    ])
}

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    use BindingScope::{Run, SourceBuffer, Workbench};
    use WorkbenchCommand::{RepeatProjectTask, RunProjectTask};

    let (action, scope, confirmation): (Option<Box<dyn Action>>, _, _) = match name {
        "task::Spawn" | "revers_keymap::ReviewNamedTask" => return Some(spawn_binding(name, argument)),
        "task::Rerun" => {
            let reevaluate = match argument {
                None => Some(false),
                Some(Value::Object(options)) if options.is_empty() => Some(false),
                Some(Value::Object(options)) if options.len() == 1 => options.get("reevaluate_context").and_then(Value::as_bool),
                _ => None,
            };
            return Some(match reevaluate {
                Some(true) => binding(routed_action(RepeatProjectTask), Workbench, true),
                Some(false) => binding(Some(Box::new(ReviewUnchangedTask)), Workbench, true),
                None => Err(BindingReason::InvalidArgument("Task rerun accepts only a boolean reevaluate_context")),
            });
        }
        "revers_keymap::RunProjectTask" => (routed_action(RunProjectTask), Workbench, true),
        "revers_keymap::RepeatProjectTask" => (routed_action(RepeatProjectTask), Run, true),
        "revers_keymap::ReviewUnchangedTask" => (Some(Box::new(ReviewUnchangedTask)), Workbench, true),
        "revers_keymap::ShowRun" => (routed_action(WorkbenchCommand::Run), Workbench, false),
        "revers_keymap::StopRun" | "revers_keymap::StopOwnedRun" => (Some(stop_action()), Run, false),
        "revers_keymap::RunScript" | "revers_keymap::ReviewSavedScript" =>
            (Some(review_script_action()), SourceBuffer, true),
        _ => return None,
    };
    if argument.is_some() {
        return Some(Err(BindingReason::InvalidArgument("This Run action does not accept arguments")));
    }
    Some(binding(action, scope, confirmation))
}

fn spawn_binding(name: &str, argument: Option<&Value>) -> Result<WorkbenchBinding, BindingReason> {
    let mut label = None;
    if let Some(argument) = argument {
        let options = argument.as_object().ok_or(BindingReason::InvalidArgument("Task picker options must be an object"))?;
        for (field, value) in options {
            match field.as_str() {
                "task_name" => label = Some(value.as_str().filter(|label| !label.trim().is_empty())
                    .ok_or(BindingReason::InvalidArgument("task_name must be a nonempty string"))?),
                "reveal_target" if value.as_str() == Some("dock") => {},
                "reveal_target" => return Err(BindingReason::Unsupported("Project tasks use the Run dock")),
                "task_tag" => return Err(BindingReason::Unsupported("Project tasks can be selected by exact label")),
                _ => return Err(BindingReason::InvalidArgument("Task picker accepts only task_name and reveal_target")),
            }
        }
    }
    let action: Option<Box<dyn Action>> = match label {
        Some(label) => Some(Box::new(ReviewNamedTask(label.to_owned()))),
        None if name == "task::Spawn" => routed_action(WorkbenchCommand::RunProjectTask),
        None => return Err(BindingReason::InvalidArgument("A named task requires task_name")),
    };
    binding(action, BindingScope::Workbench, true)
}

fn binding(
    action: Option<Box<dyn Action>>, scope: BindingScope, confirmation: bool,
) -> Result<WorkbenchBinding, BindingReason> {
    action.map(|action| WorkbenchBinding { action, scope, confirmation })
        .ok_or(BindingReason::Unsupported("The Run controller does not expose this action"))
}

pub(super) fn routes<T: InteractiveElement>(root: T, cx: &Context<Workspace>) -> T {
    root.on_action(cx.listener(|workspace, action: &ReviewNamedTask, window, cx| {
            if accepts(workspace, window, cx) {
                workspace.show_project_task_selection(TaskSelection::Named(action.0.clone()), window, cx);
            }
        }))
        .on_action(cx.listener(|workspace, _: &ReviewUnchangedTask, window, cx| {
            if accepts(workspace, window, cx) && workspace.script.read(cx).can_repeat_project_task() {
                workspace.show_project_task_selection(TaskSelection::RepeatUnchanged, window, cx);
            }
        }))
        .on_action(cx.listener(|workspace, _: &StopOwnedRun, window, cx| {
            if accepts(workspace, window, cx) && workspace.layout().panel_focused("Run", window, cx)
                && workspace.script.read(cx).running()
            {
                workspace.script.update(cx, |script, cx| script.stop(cx));
            }
        }))
        .on_action(cx.listener(|workspace, _: &ReviewSavedScript, window, cx| {
            if accepts(workspace, window, cx) && workspace.sources.read(cx).focus_handle(cx).contains_focused(window, cx)
                && !workspace.sources.read(cx).comparison_focused(window, cx)
            {
                workspace.review_saved_script(window, cx);
            }
        }))
}

fn accepts(workspace: &Workspace, window: &mut Window, cx: &mut App) -> bool {
    if workspace.closing || window.active_dialog(cx).is_some() || workbench::input_is_composing(window, cx) {
        cx.propagate();
        return false;
    }
    true
}

impl Workspace {
    fn review_saved_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(file) = self.sources.read(cx).runnable(cx).cloned() else { return };
        if !self.script.read(cx).is_local_destination() {
            self.sources.update(cx, |sources, cx| sources.run(cx));
            return;
        }

        let root = self.root.clone();
        let program = self.bash.read(cx).program().map(ToOwned::to_owned);
        let path = revers_views::display_path(&file.path);
        let detail = format!("{path}\nRuns with your account permissions in the script’s folder, without arguments.");
        let prompt = window.prompt(PromptLevel::Warning, "Run this saved Bash script locally?", Some(&detail),
            &["Cancel", "Run"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(prompt.await, Ok(1)) { return }
            let _ = this.update_in(cx, |workspace, _, cx| {
                if !workspace.closing && workspace.root == root && workspace.layout().visible("Source", cx)
                    && workspace.script.read(cx).is_local_destination()
                    && workspace.bash.read(cx).program() == program.as_deref()
                    && workspace.sources.read(cx).runnable(cx).is_ok_and(|current| {
                        current.path == file.path && Arc::ptr_eq(&current.text, &file.text)
                    })
                {
                    workspace.sources.update(cx, |sources, cx| sources.run(cx));
                }
            });
        }).detach();
    }
}
