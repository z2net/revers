use std::collections::BTreeMap;
use std::mem::size_of;
use std::ops::Range;
use std::sync::Arc;

use super::modal_actions::Insert;
use super::modal_edit::{EFFECT_ERROR, EFFECT_LIMIT, Edit, Result, head, normal_point, repeated_bytes};
use super::motion::{Motion, first_nonblank, grapheme, line_content, row};

#[derive(Clone)]
pub(super) enum MacroStep {
    Move(Motion, Option<usize>),
    Insert(Insert, Arc<str>),
    Replace(char, usize),
}

impl MacroStep {
    fn bytes(&self) -> Result<usize> {
        let text = if let Self::Insert(_, text) = self { text.len() } else { 0 };
        size_of::<Self>().checked_add(text).ok_or(EFFECT_ERROR)
    }
}

#[derive(Default)]
struct Macro {
    steps: Vec<MacroStep>,
    bytes: usize,
}

pub(super) struct Recording {
    register: char,
    sequence: Macro,
}

impl Recording {
    pub(super) fn push(&mut self, step: MacroStep) -> Result {
        let bytes = self.sequence.bytes.checked_add(step.bytes()?).filter(|bytes| *bytes <= EFFECT_LIMIT)
            .ok_or(EFFECT_ERROR)?;
        self.sequence.steps.push(step);
        self.sequence.bytes = bytes;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Macros {
    recordings: BTreeMap<char, Macro>,
    last_recorded: Option<char>,
    last_replayed: Option<char>,
}

impl Macros {
    pub(super) fn start(&self, key: char) -> Option<Recording> {
        if !key.is_ascii_alphabetic() { return None }
        let register = key.to_ascii_lowercase();
        let sequence = if key.is_ascii_uppercase() {
            self.recordings.get(&register).map(|previous| Macro { steps: previous.steps.clone(), bytes: previous.bytes })
                .unwrap_or_default()
        } else {
            Macro::default()
        };
        Some(Recording { register, sequence })
    }

    pub(super) fn finish(&mut self, recording: Recording) {
        if !recording.sequence.steps.is_empty() {
            self.last_recorded = Some(recording.register);
            self.recordings.insert(recording.register, recording.sequence);
        }
    }

    pub(super) fn replay(&mut self, register: Option<char>, count: usize, edit: &mut Edit<'_, '_>) -> Result {
        let register = match register {
            Some('@') => self.last_replayed,
            Some(key) if key.is_ascii_alphabetic() => Some(key.to_ascii_lowercase()),
            Some(_) => None,
            None => self.last_recorded,
        };
        let Some((register, sequence)) = register.and_then(|key| self.recordings.get(&key).map(|sequence| (key, sequence)))
            else { return Ok(()) };
        let selections = edit.editor.selections();
        if selections.len() != 1 || !selections[0].0.is_empty() {
            return Err("Modal macro replay requires one cursor.");
        }
        let mut bytes = repeated_bytes(sequence.bytes, count)?;
        let mut point = head(&selections[0]);
        let mut text = edit.editor.text().clone();
        let mut changes: Vec<(Range<usize>, Arc<str>)> = Vec::new();
        for _ in 0..count {
            for step in &sequence.steps {
                let effect = match step {
                    MacroStep::Move(motion, count) => {
                        point = normal_point(&text, motion.target(&text, point, *count));
                        continue;
                    }
                    MacroStep::Insert(placement, content) => {
                        let line = line_content(&text, row(&text, point));
                        let at = match placement {
                            Insert::Before => point,
                            Insert::After => grapheme(&text, point, true).min(line.end),
                            Insert::Indent => first_nonblank(&text, row(&text, point)),
                            Insert::LineEnd => line.end,
                            _ => return Err("This insertion cannot be replayed as a modal macro."),
                        };
                        (at..at, Arc::clone(content))
                    }
                    MacroStep::Replace(ch, amount) => {
                        let end = Motion::Right { wrap: false }.target(&text, point, Some(*amount));
                        let mut cursor = point;
                        let mut actual = 0;
                        while cursor < end {
                            let next = grapheme(&text, cursor, true);
                            if next == cursor { break }
                            actual += 1;
                            cursor = next;
                        }
                        if actual != *amount { continue }
                        let size = repeated_bytes(ch.len_utf8(), actual)?;
                        bytes = bytes.checked_add(size).filter(|bytes| *bytes <= EFFECT_LIMIT).ok_or(EFFECT_ERROR)?;
                        let replacement: String = std::iter::repeat_n(*ch, actual).collect();
                        (point..end, Arc::from(replacement))
                    }
                };
                bytes = bytes.checked_add(effect.1.len()).and_then(|bytes| bytes.checked_add(size_of::<(Range<usize>, Arc<str>)>()))
                    .filter(|bytes| *bytes <= EFFECT_LIMIT).ok_or(EFFECT_ERROR)?;
                text.remove(effect.0.clone());
                text.insert(effect.0.start, &effect.1);
                if matches!(step, MacroStep::Insert(_, _)) {
                    point = normal_point(&text, grapheme(&text, effect.0.start + effect.1.len(), false));
                }
                changes.push(effect);
            }
        }
        if !changes.is_empty() {
            edit.editor.begin_undo_group();
            for change in changes {
                edit.editor.replace_ranges([change], edit.window, edit.cx);
            }
            edit.editor.end_undo_group();
        }
        edit.editor.set_selected_range(point..point, edit.cx);
        self.last_replayed = Some(register);
        Ok(())
    }
}
