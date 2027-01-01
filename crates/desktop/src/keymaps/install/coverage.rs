use std::collections::HashMap;

use gpui_kit::{App, KeyBinding, KeyContext, KeybindingKeystroke, Keymap};

use super::{BindingDisposition, BindingOutcome, LiveBindings, PreparedBindings};

pub(crate) struct CoverageMap {
    map: Keymap,
    start: usize,
    by_keys: HashMap<Vec<KeybindingKeystroke>, Vec<usize>>,
}

impl CoverageMap {
    pub(crate) fn new(prepared: &PreparedBindings, cx: &App) -> Self {
        let live = cx.global::<LiveBindings>();
        let mut bindings = cx.key_bindings().borrow().bindings().cloned().collect::<Vec<_>>();
        bindings.splice(live.start..live.start + live.current.len(), prepared.bindings.iter().cloned());
        let mut by_keys = HashMap::<_, Vec<usize>>::new();
        for (index, binding) in bindings.iter().enumerate() {
            by_keys.entry(binding.keystrokes().to_vec()).or_default().push(index);
        }
        Self { map: Keymap::new(bindings), start: live.start, by_keys }
    }

    pub(crate) fn observe(&self, outcome: &BindingOutcome, stack: &[KeyContext]) -> Option<(&'static str, Option<&'static str>)> {
        let target_index = self.start + outcome.binding_index?;
        let target = self.map.bindings().nth(target_index)?;
        target.predicate().and_then(|predicate| predicate.depth_of(stack))?;
        let (bindings, pending) = self.map.bindings_for_input(target.keystrokes(), stack);
        let winner = bindings.first();
        let name = winner.map(|binding| binding.action().name());
        if matches!(outcome.outcome, BindingDisposition::Null | BindingDisposition::Unbind) {
            return Some(("override context matched", name));
        }
        if pending {
            return Some(("prefix is pending", name));
        }
        let Some(winner) = winner else { return Some(("suppressed", None)) };
        let greatest_equivalent = self.by_keys.get(winner.keystrokes()).into_iter().flatten().rev().copied().find(|&index| {
            self.map.bindings().nth(index).is_some_and(|binding| same_binding(winner, binding))
        });
        let status = if greatest_equivalent == Some(target_index) { "first resolver match" } else { "another binding precedes it" };
        Some((status, name))
    }
}

fn same_binding(left: &KeyBinding, right: &KeyBinding) -> bool {
    left.keystrokes() == right.keystrokes() && left.predicate() == right.predicate() && left.meta() == right.meta()
        && left.action().partial_eq(right.action())
}
