use gpui_kit::component::WindowExt;
use gpui_kit::*;
use revers_debug_ui::DebugKeyCommand;
use serde_json::Value;

use super::{BindingReason, BindingScope, WorkbenchBinding, Workspace, routed_action, workbench};
use super::super::palette::WorkbenchCommand;

gpui_kit::actions!(revers_keymap, [ReviewDebugLaunch, ShowLiveMemory, RefineLiveMemory, ShowMemoryDump, SaveMemoryDump]);

pub(super) fn review_launch_action() -> Box<dyn Action> {
    Box::new(ReviewDebugLaunch)
}

pub(super) fn resolve(name: &str, argument: Option<&Value>) -> Option<Result<WorkbenchBinding, BindingReason>> {
    use BindingScope::{Debug, SourceBuffer, Workbench};
    use WorkbenchCommand::{DebugControl, ToggleBreakpoint, ToggleDebugFocus};

    let (action, scope, confirmation): (Option<Box<dyn Action>>, _, _) = match name {
        "debugger::Start" | "revers_keymap::DebugStart" | "revers_keymap::ReviewDebugLaunch" =>
            (Some(review_launch_action()), Workbench, true),
        "debugger::Continue" | "revers_keymap::DebugContinue" =>
            (routed_action(DebugControl(DebugKeyCommand::Continue)), Workbench, false),
        "debugger::Pause" | "revers_keymap::DebugPause" =>
            (routed_action(DebugControl(DebugKeyCommand::Pause)), Workbench, false),
        "debugger::StepOver" | "revers_keymap::DebugStepOver" =>
            (routed_action(DebugControl(DebugKeyCommand::StepOver)), Workbench, false),
        "debugger::StepInto" | "revers_keymap::DebugStepInto" =>
            (routed_action(DebugControl(DebugKeyCommand::StepInto)), Workbench, false),
        "debugger::StepOut" | "revers_keymap::DebugStepOut" =>
            (routed_action(DebugControl(DebugKeyCommand::StepOut)), Workbench, false),
        "debugger::Stop" | "revers_keymap::DebugStop" =>
            (routed_action(DebugControl(DebugKeyCommand::Stop)), Workbench, false),
        "debug_panel::ToggleFocus" | "revers_keymap::ToggleDebugFocus" =>
            (routed_action(ToggleDebugFocus), Workbench, false),
        "revers_keymap::ShowDebug" => (routed_action(WorkbenchCommand::Debug), Workbench, false),
        "editor::ToggleBreakpoint" | "revers_keymap::ToggleBreakpoint" =>
            (routed_action(ToggleBreakpoint), SourceBuffer, false),
        "revers_keymap::ShowLiveMemory" => (Some(Box::new(ShowLiveMemory)), Debug, false),
        "revers_keymap::RefineLiveMemory" => (Some(Box::new(RefineLiveMemory)), Debug, false),
        "revers_keymap::ShowMemoryDump" => (Some(Box::new(ShowMemoryDump)), Debug, false),
        "revers_keymap::SaveMemoryDump" => (Some(Box::new(SaveMemoryDump)), Debug, true),
        "debugger::Rerun" | "debugger::RerunSession" =>
            return Some(Err(BindingReason::Unsupported("Debug restart is unavailable for owned sessions"))),
        _ => return None,
    };
    if argument.is_some() {
        return Some(Err(BindingReason::InvalidArgument("This Debug action does not accept arguments")));
    }
    Some(action.map(|action| WorkbenchBinding { action, scope, confirmation })
        .ok_or(BindingReason::Unsupported("The Debug controller does not expose this action")))
}

pub(super) fn routes<T: InteractiveElement>(root: T, cx: &Context<Workspace>) -> T {
    root.on_action(cx.listener(|workspace, _: &ReviewDebugLaunch, window, cx| {
            if accepts(workspace, false, window, cx) {
                workspace.layout().show("Debug", window, cx);
                workspace.debug.update(cx, |debug, cx| debug.review_launch_from_keyboard(window, cx));
            }
        }))
        .on_action(cx.listener(|workspace, _: &ShowLiveMemory, window, cx| {
            if accepts(workspace, true, window, cx) {
                workspace.debug.update(cx, |debug, cx| debug.show_live_memory_from_keyboard(cx));
            }
        }))
        .on_action(cx.listener(|workspace, _: &RefineLiveMemory, window, cx| {
            if accepts(workspace, true, window, cx) {
                workspace.debug.update(cx, |debug, cx| debug.refine_live_memory_from_keyboard(cx));
            }
        }))
        .on_action(cx.listener(|workspace, _: &ShowMemoryDump, window, cx| {
            if accepts(workspace, true, window, cx) {
                workspace.debug.update(cx, |debug, cx| debug.show_memory_dump_from_keyboard(window, cx));
            }
        }))
        .on_action(cx.listener(|workspace, _: &SaveMemoryDump, window, cx| {
            if accepts(workspace, true, window, cx) {
                workspace.debug.update(cx, |debug, cx| debug.save_memory_dump_from_keyboard(cx));
            }
        }))
}

fn accepts(workspace: &Workspace, panel_only: bool, window: &mut Window, cx: &mut App) -> bool {
    if workspace.closing || window.active_dialog(cx).is_some() || workbench::input_is_composing(window, cx)
        || panel_only && !workspace.layout().panel_focused("Debug", window, cx)
    {
        cx.propagate();
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::test::TestQueryExt;
    use gpui_kit::{KeyBindingContextPredicate, KeyContext, Keystroke, TestAppContext, VisualTestContext};

    use crate::keymaps::{
        catalog::{ActionSpec, BindingCandidate, BindingIntent, BindingOrigin, SourceId},
        install::{self, ApplyState, BindingDisposition},
    };
    use crate::workspace::tests::{frame, open};

    #[gpui_kit::test]
    fn imported_debug_keys_open_review_and_preserve_owned_phase_guards(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let (handle, workspace) = open(cx, folder.path().to_owned());
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        frame(&mut visual);
        visual.update(|window, cx| {
            let candidates: Vec<_> = [
                ("alt-f6", "debugger::Start", "Workspace"),
                ("alt-f7", "debugger::Continue", "debugger_stopped"),
                ("alt-f7", "debugger::Pause", "debugger_running"),
                ("alt-f8", "revers_keymap::SaveMemoryDump", "DebugPanel"),
            ].into_iter().enumerate().map(|(order, (keys, action, context))| {
                let origin = BindingOrigin { source: SourceId::UserKeymap, section: 0, order, span: 0..0 };
                BindingCandidate {
                    origin: origin.clone(), keys: keys.into(), context: Some(Arc::from(context)),
                    predicate: Some(Arc::new(KeyBindingContextPredicate::parse(context).unwrap())),
                    use_key_equivalents: false, source_rank: Some(0),
                    intent: BindingIntent::Bind(ActionSpec { name: action.into(), argument: None, origin }),
                }
            }).collect();
            let mut prepared = install::prepare(&candidates, true, cx).unwrap();
            assert!(prepared.outcomes().iter().all(|outcome| matches!(outcome.outcome, BindingDisposition::Bound { .. })));
            assert_eq!(install::apply(&mut prepared, window, cx, || Ok(())).unwrap(), ApplyState::Applied);
            let keys = [Keystroke::parse("alt-f7").unwrap()];
            let keymap = cx.key_bindings();
            for (context, expected) in [
                ("Workbench debugger_stopped", "revers_keymap::DebugContinue"),
                ("Workbench debugger_running", "revers_keymap::DebugPause"),
            ] {
                let stack = [KeyContext::parse(context).unwrap(), KeyContext::parse("DebugPanel").unwrap()];
                let (bindings, _) = keymap.borrow().bindings_for_input(&keys, &stack);
                assert_eq!(bindings.first().map(|binding| binding.action().name()), Some(expected));
            }
        });
        frame(&mut visual);
        visual.simulate_keystrokes("alt-f6");
        frame(&mut visual);
        assert!(workspace.read_with(cx, |workspace, cx| workspace.layout().visible("Debug", cx)));
        assert!(!workspace.read_with(cx, |workspace, cx| workspace.debug.read(cx).running()));
        visual.simulate_keystrokes("alt-f7 alt-f8");
        frame(&mut visual);
        assert!(!workspace.read_with(cx, |workspace, cx| workspace.debug.read(cx).running()));
        assert!(visual.update(|window, _| window.find_all_by_label("Save Memory Dump…").is_empty()));
    }
}
