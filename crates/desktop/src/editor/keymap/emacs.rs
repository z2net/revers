use gpui_kit::component::input::Rope;
use serde_json::Value;

use super::actions::no_options;
use super::modal_edit::{EFFECT_ERROR, EFFECT_LIMIT, Edit, Result, head, repeated_bytes};
use super::motion::{Motion, grapheme, line_content, row};
use super::state::{BufferKeymap, Mode};
use crate::workspace::keymap_actions::BindingReason;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EmacsAction {
    SetMark,
    ExchangeEnds,
    KillLine,
    Yank,
    Paragraph { forward: bool, extend: bool },
}

pub(super) fn resolve(name: &str, argument: Option<&Value>)
    -> Option<std::result::Result<(&'static str, EmacsAction), BindingReason>> {
    use EmacsAction::*;
    let binding = match name {
        "editor::SetMark" => ("editor::SetMark", SetMark),
        "editor::SwapSelectionEnds" => ("editor::SwapSelectionEnds", ExchangeEnds),
        "editor::KillRingCut" => ("editor::KillRingCut", KillLine),
        "editor::KillRingYank" => ("editor::KillRingYank", Yank),
        "editor::MoveToStartOfParagraph" => ("editor::MoveToStartOfParagraph", Paragraph { forward: false, extend: false }),
        "editor::MoveToEndOfParagraph" => ("editor::MoveToEndOfParagraph", Paragraph { forward: true, extend: false }),
        "editor::SelectToStartOfParagraph" => ("editor::SelectToStartOfParagraph", Paragraph { forward: false, extend: true }),
        "editor::SelectToEndOfParagraph" => ("editor::SelectToEndOfParagraph", Paragraph { forward: true, extend: true }),
        _ => return None,
    };
    Some(no_options(argument).map(|()| binding))
}

impl BufferKeymap {
    pub(super) fn emacs_action(&mut self, action: EmacsAction, edit: &mut Edit<'_, '_>) -> Result<bool> {
        if self.mode != Mode::Emacs && !matches!(action, EmacsAction::Paragraph { .. }) {
            return Ok(false);
        }
        let mut selections = edit.editor.selections();
        if action == EmacsAction::KillLine && selections.len() != 1 {
            return Err("The local kill ring cannot preserve separate regions from multiple selections.");
        }
        let selection = selections.remove(0);
        let point = head(&selection);
        if action != EmacsAction::KillLine { self.last_kill_at = None }
        match action {
            EmacsAction::SetMark => {
                if self.emacs_mark.take().is_none() {
                    self.emacs_mark = Some(point);
                }
                edit.editor.set_selected_range(point..point, edit.cx);
            }
            EmacsAction::ExchangeEnds => {
                let Some(mark) = self.emacs_mark.or_else(|| {
                    (!selection.0.is_empty()).then_some(if selection.1 { selection.0.end } else { selection.0.start })
                }) else { return Ok(true) };
                self.emacs_mark = Some(point);
                edit.editor.set_selected_range_with_direction(mark.min(point)..mark.max(point), mark < point, edit.cx);
            }
            EmacsAction::Paragraph { forward, extend } => {
                let target = Motion::Paragraph { forward }.target(edit.editor.text(), point, None);
                self.apply_emacs_motion(edit, target, extend);
            }
            EmacsAction::KillLine => {
                let text = edit.editor.text();
                let can_append = selection.0.is_empty();
                let range = if can_append {
                    let end = line_content(text, row(text, point)).end;
                    point..if end > point { end } else { grapheme(text, point, true) }
                } else {
                    selection.0
                };
                if range.is_empty() { return Ok(true) }
                let append = can_append && self.last_kill_at == Some(range.start);
                let existing = if append { edit.registers.emacs_kill.len() } else { 0 };
                let total = existing.checked_add(range.len()).filter(|length| *length <= EFFECT_LIMIT).ok_or(EFFECT_ERROR)?;
                let mut killed = String::with_capacity(total);
                if append { killed.push_str(&edit.registers.emacs_kill) }
                killed.extend(text.slice(range.clone()).chars());
                self.last_kill_at = can_append.then_some(range.start);
                edit.editor.replace_ranges([(range, "")], edit.window, edit.cx);
                edit.registers.emacs_kill = killed;
                self.emacs_mark = None;
            }
            EmacsAction::Yank => {
                let killed = &edit.registers.emacs_kill;
                if killed.is_empty() { return Ok(true) }
                let selections = edit.editor.selections();
                repeated_bytes(killed.len(), selections.len())?;
                edit.editor.replace_ranges(selections.into_iter().map(|(range, _)| (range, killed)), edit.window, edit.cx);
                self.emacs_mark = None;
            }
        }
        Ok(true)
    }

    pub(super) fn apply_emacs_motion(&self, edit: &mut Edit<'_, '_>, target: usize, extend: bool) {
        let anchor = self.emacs_mark.or_else(|| extend.then(|| {
            let (range, reversed) = edit.editor.selections().remove(0);
            if reversed { range.end } else { range.start }
        })).unwrap_or(target);
        edit.editor.set_selected_range_with_direction(anchor.min(target)..anchor.max(target), target < anchor, edit.cx);
    }

    pub(super) fn emacs_native_target(&self, native: super::actions::Native, text: &Rope, point: usize) -> Option<usize> {
        use super::actions::Native::*;
        if self.mode != Mode::Emacs || self.emacs_mark.is_none() { return None }
        let motion = match native {
            Left => Motion::Left { wrap: true },
            Right => Motion::Right { wrap: true },
            Up => Motion::Vertical { down: false },
            Down => Motion::Vertical { down: true },
            PreviousWord => Motion::WordStart { forward: false, big: false },
            NextWord => Motion::WordEnd { forward: true, big: false },
            DocumentStart => return Some(0),
            DocumentEnd => return Some(text.len()),
            _ => return None,
        };
        let mut target = motion.target(text, point, None);
        if matches!(native, NextWord) { target = grapheme(text, target, true) }
        Some(target)
    }
}
