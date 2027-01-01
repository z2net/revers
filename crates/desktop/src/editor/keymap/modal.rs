use gpui_kit::component::input::InputEditsEvent;

use super::block::Block;
use super::macros::MacroStep;
use super::modal_actions::{Insert, ModalAction, Target};
use super::modal_edit::{self as edit, EFFECT_ERROR, EFFECT_LIMIT, Edit, Result, head, normal_point, repeated_bytes};
use super::motion::{Motion, first_nonblank, grapheme, move_row, row, whole_lines};
use super::state::{BufferKeymap, Change, EditorModeProfile, Mode, RepeatTarget, Waiting};

impl BufferKeymap {
    pub(super) fn modal_action(
        &mut self, action: ModalAction, profile: EditorModeProfile, edit: &mut Edit<'_, '_>,
    ) -> Result<bool> {
        use ModalAction::*;
        if matches!(profile, EditorModeProfile::Default | EditorModeProfile::Emacs) {
            return Ok(false);
        }
        if self.mode == Mode::VimInsert && !matches!(action, Normal | NormalBefore | Clear) {
            return Ok(false);
        }
        if !self.mode.is_helix() && matches!(action, HelixLine | HelixGotoLine | HelixCollapse | HelixKeepNewest | HelixTrim
            | HelixDuplicate { .. } | HelixSearch { .. } | HelixApply { .. } | HelixReplace | Paste { helix: true, .. }) {
            return Ok(false);
        }
        if self.recording.is_some() && !matches!(action, Move(_) | Count(_) | Insert(_) | Normal | NormalBefore
            | PushReplace | ToggleRecord | ReplayRegister | ReplayLast | Clear) {
            self.recording = None;
            return Err("This action cannot be recorded in a modal macro.");
        }

        match action {
            Count(digit) => {
                let count = self.count.unwrap_or(0).checked_mul(10).and_then(|count| count.checked_add(digit.into()));
                if let Some(count) = count {
                    if count != 0 { self.count = Some(count) }
                } else {
                    self.clear_pending();
                    return Err(EFFECT_ERROR);
                }
            }
            Move(motion) => {
                if let Some((operator, count)) = self.take_operator()? {
                    edit::operate(self, edit, operator, RepeatTarget::Motion(motion), count, false, false)?;
                } else {
                    let count = self.count.take();
                    edit::motion_selection(self, edit, motion, count);
                    self.record_step(MacroStep::Move(motion, count))?;
                }
            }
            Display(motion) => {
                if let Some((operator, count)) = self.take_operator()? {
                    edit::operate(self, edit, operator, RepeatTarget::Display(motion), count, false, false)?;
                } else {
                    let count = self.count.take();
                    edit::move_selection(self, edit, false, |editor, point| Some(motion.target(editor, point, count)));
                }
            }
            Insert(placement) => {
                let count = self.count.unwrap_or(1);
                self.clear_pending();
                edit::begin_insert(self, edit, placement)?;
                if let Some(insertion) = &mut self.insertion { insertion.count = count }
            }
            Normal | NormalBefore => {
                if self.operator.is_some() || self.waiting.is_some() || self.object.is_some() {
                    self.clear_pending();
                } else {
                    self.finish_insert(profile, edit, action == NormalBefore)?;
                }
            }
            ToggleVisual { linewise } => {
                if self.mode.is_helix() {
                    if linewise { return Ok(false) }
                    self.mode = if self.mode == Mode::HelixSelect {
                        Mode::HelixNormal
                    } else {
                        let text = edit.editor.text();
                        let selections = edit.editor.selections().into_iter().map(|selection| {
                            if selection.0.is_empty() { edit::inclusive(text, selection.0.start, selection.0.start) }
                            else { selection }
                        }).collect();
                        edit.editor.set_selections(selections, edit.cx);
                        Mode::HelixSelect
                    };
                    return Ok(true);
                }
                let mode = if linewise { Mode::VimVisualLine } else { Mode::VimVisual };
                if self.mode == mode {
                    self.finish_insert(profile, edit, true)?;
                } else {
                    let text = edit.editor.text();
                    let selections = edit.editor.selections();
                    let point = head(&selections[0]);
                    let anchor = *self.visual_anchor.get_or_insert(point);
                    let range = if linewise {
                        whole_lines(text, row(text, anchor.min(point)), row(text, anchor.max(point)))
                    } else {
                        edit::inclusive(text, anchor, point).0
                    };
                    edit.editor.set_selected_range_with_direction(range, point < anchor, edit.cx);
                    self.mode = mode;
                    self.block = None;
                }
            }
            ToggleBlock => {
                if self.mode.is_helix() { return Ok(false) }
                if self.mode == Mode::VimVisualBlock {
                    self.finish_insert(profile, edit, true)?;
                } else {
                    let point = head(&edit.editor.selections()[0]);
                    let anchor = self.visual_anchor.unwrap_or(point);
                    let block = Block { anchor, head: point };
                    let tab = edit.editor.indent_tab_size().tab_size.max(1);
                    let selections = block.selections(edit.editor.text(), tab);
                    edit.editor.set_selections(selections, edit.cx);
                    self.block = Some(block);
                    self.mode = Mode::VimVisualBlock;
                }
            }
            Push(operator) => {
                if self.mode != Mode::VimNormal { return Ok(false) }
                self.operator = Some((operator, self.count.take()));
            }
            Clear => self.clear_pending(),
            CurrentLine => {
                if let Some((operator, count)) = self.take_operator()? {
                    edit::operate(self, edit, operator, RepeatTarget::Direct(Target::Line), count, false, false)?;
                }
            }
            Apply { operator, target } => {
                let count = self.count.take();
                edit::operate(self, edit, operator, RepeatTarget::Direct(target), count, self.mode.is_helix(), false)?;
            }
            PushObject { around } => {
                if self.operator.is_none() && !self.mode.visual() && !self.mode.is_helix() { return Ok(false) }
                self.object = Some(around);
            }
            Object(object) => {
                let Some(around) = self.object.take() else { return Ok(false) };
                if let Some((operator, count)) = self.take_operator()? {
                    edit::operate(self, edit, operator, RepeatTarget::Object { around, object }, count, false, false)?;
                } else {
                    let count = self.count.take().unwrap_or(1);
                    let text = edit.editor.text();
                    let selections = edit.editor.selections().into_iter().map(|selection| {
                        object.range(text, head(&selection), around, count)
                            .map_or(selection.clone(), |(range, _)| (range, selection.1))
                    }).collect();
                    edit.editor.set_selections(selections, edit.cx);
                    if self.mode == Mode::VimVisualBlock {
                        self.mode = Mode::VimVisual;
                        self.block = None;
                    }
                }
            }
            PushFind(options) => self.waiting = Some(Waiting::Find(options)),
            FindAgain { reverse } => {
                if let Some((mut options, character)) = self.last_find {
                    options.forward ^= reverse;
                    self.find(edit, options, character, true)?;
                }
            }
            PushMark => self.waiting = Some(Waiting::Mark),
            PushJump { line } => self.waiting = Some(Waiting::Jump { line }),
            PushRegister => self.waiting = Some(Waiting::Register),
            PushReplace => self.waiting = Some(Waiting::Replace),
            Paste { before, preserve, helix } => {
                let count = self.count.take().unwrap_or(1);
                edit::paste(self, edit, before, preserve, helix, false, count, None)?;
            }
            Undo | Redo => return Ok(false),
            Repeat => self.repeat(edit)?,
            ToggleRecord => {
                if self.mode != Mode::VimNormal { return Err("Macro recording requires Vim Normal mode.") }
                if let Some(recording) = self.recording.take() {
                    edit.registers.macros.finish(recording);
                } else {
                    self.waiting = Some(Waiting::Record);
                }
            }
            ReplayRegister | ReplayLast => {
                if self.recording.is_some() { return Err("A macro cannot replay while recording.") }
                if self.mode != Mode::VimNormal { return Err("Macro replay requires Vim Normal mode.") }
                if action == ReplayRegister {
                    self.waiting = Some(Waiting::Replay);
                } else {
                    let count = self.count.take().unwrap_or(1);
                    Self::replay_macro(edit, None, count)?;
                }
            }
            HelixGotoLine => {
                if let Some(line) = self.count.take() {
                    edit::motion_selection(self, edit, Motion::DocumentStart, Some(line));
                }
            }
            HelixLine => {
                let times = self.count.take().unwrap_or(1);
                let text = edit.editor.text();
                let selections = edit.editor.selections().into_iter().map(|(range, reversed)| {
                    let first = row(text, range.start);
                    let end = if range.is_empty() { range.end } else { grapheme(text, range.end, false) };
                    let last = move_row(text, row(text, end), times - 1, true);
                    (whole_lines(text, first, last), reversed)
                }).collect();
                edit.editor.set_selections(selections, edit.cx);
            }
            HelixCollapse => {
                let text = edit.editor.text();
                let selections = edit.editor.selections().into_iter().map(|selection| {
                    let point = if selection.1 || selection.0.is_empty() { selection.0.start }
                        else { grapheme(text, selection.0.end, false) };
                    (point..point, false)
                }).collect();
                edit.editor.set_selections(selections, edit.cx);
            }
            HelixKeepNewest => {
                let (range, reversed) = edit.editor.selections().remove(0);
                edit.editor.set_selected_range_with_direction(range, reversed, edit.cx);
            }
            HelixTrim => {
                let text = edit.editor.text();
                let selections = edit.editor.selections().into_iter().map(|(range, reversed)| {
                    let slice = text.slice(range.clone());
                    let left = slice.chars().take_while(|ch| ch.is_whitespace()).map(char::len_utf8).sum::<usize>();
                    let right = slice.chars_at(slice.len()).reversed().take_while(|ch| ch.is_whitespace())
                        .map(char::len_utf8).sum::<usize>();
                    let start = range.start + left;
                    (start..(range.end - right).max(start), reversed)
                }).collect();
                edit.editor.set_selections(selections, edit.cx);
            }
            HelixDuplicate { down } => {
                let count = self.count.take().unwrap_or(1);
                let text = edit.editor.text();
                let tab = edit.editor.indent_tab_size().tab_size.max(1);
                let mut selections = edit.editor.selections();
                let (range, reversed) = &selections[0];
                let first = row(text, range.start);
                let last = row(text, range.end);
                let next_first = move_row(text, first, count, down);
                let next_last = move_row(text, last, count, down);
                if next_first.abs_diff(first) == count && next_last.abs_diff(last) == count {
                    let start_column = super::block::column(text, range.start, tab);
                    let end_column = super::block::column(text, range.end, tab);
                    let start_line = super::motion::line_content(text, next_first);
                    let end_line = super::motion::line_content(text, next_last);
                    let (start, width) = super::block::offset(text, start_line, start_column, tab);
                    let (end, _) = super::block::offset(text, end_line, end_column, tab);
                    if start_column == width && end >= start {
                        let additional = (start..end, *reversed);
                        selections.insert(0, additional);
                        edit.editor.set_selections(selections, edit.cx);
                    }
                }
            }
            HelixSearch { forward } => {
                if forward {
                    edit.editor.next_search_match(edit.cx);
                } else {
                    edit.editor.previous_search_match(edit.cx);
                }
                self.count = None;
            }
            OtherEnd => {
                let selections = edit.editor.selections().into_iter().map(|(range, reversed)| {
                    if self.mode.visual() { self.visual_anchor = Some(if reversed { range.start } else { range.end }) }
                    (range, !reversed)
                }).collect();
                edit.editor.set_selections(selections, edit.cx);
            }
            HelixApply { operator, keep_register } => {
                let count = self.count.take();
                edit::operate(self, edit, operator, RepeatTarget::Direct(Target::Selection), count, true, keep_register)?;
            }
            HelixReplace => edit::paste(self, edit, true, true, true, true, 1, None)?,
        }
        Ok(true)
    }

    fn take_operator(&mut self) -> Result<Option<(super::modal_actions::Operator, Option<usize>)>> {
        let Some((operator, before)) = self.operator.take() else { return Ok(None) };
        let after = self.count.take();
        let count = match (before, after) {
            (Some(before), Some(after)) => Some(before.checked_mul(after).ok_or(EFFECT_ERROR)?),
            (count, None) | (None, count) => count,
        };
        self.object = None;
        Ok(Some((operator, count)))
    }

    pub(super) fn pending_character(&mut self, character: char, edit: &mut Edit<'_, '_>) -> Result {
        let Some(waiting) = self.waiting.take() else {
            self.clear_pending();
            return Ok(());
        };
        match waiting {
            Waiting::Find(options) => self.find(edit, options, character, false)?,
            Waiting::Mark if character.is_ascii_lowercase() => {
                let point = head(&edit.editor.selections()[0]);
                self.marks.insert(character, point);
            }
            Waiting::Jump { line } => {
                if let Some(point) = self.marks.get(&character).copied() {
                    edit::move_selection(self, edit, false, |editor, _| {
                        let text = editor.text();
                        Some(if line { first_nonblank(text, row(text, point)) } else { point })
                    });
                }
            }
            Waiting::Register if character.is_ascii_alphabetic() || matches!(character, '+' | '*' | '_' | '"') => {
                self.register = (character != '"').then_some(character);
            }
            Waiting::Replace => {
                let count = self.count.take().unwrap_or(1);
                edit::replace_character(self, edit, character, count)?;
                self.record_step(MacroStep::Replace(character, count))?;
            }
            Waiting::Record => self.recording = edit.registers.macros.start(character),
            Waiting::Replay => {
                let count = self.count.take().unwrap_or(1);
                Self::replay_macro(edit, Some(character), count)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn find(&mut self, edit: &mut Edit<'_, '_>, options: super::modal_actions::Find, character: char, repeat: bool) -> Result {
        if !repeat { self.last_find = Some((options, character)) }
        if let Some((operator, count)) = self.take_operator()? {
            edit::operate(self, edit, operator, RepeatTarget::Find { options, character }, count, false, false)?;
        } else {
            let count = self.count.take().unwrap_or(1);
            edit::move_selection(self, edit, true, |editor, point| {
                edit::find_target(editor.text(), point, options, character, count, repeat)
            });
        }
        Ok(())
    }

    fn finish_insert(&mut self, profile: EditorModeProfile, edit: &mut Edit<'_, '_>, before: bool) -> Result {
        let was_insert = self.mode == Mode::VimInsert;
        let mut recorded = None;
        let mut result = Ok(());
        if let Some(insert) = self.insertion.take() {
            let text = edit.editor.text();
            if insert.valid && insert.start < insert.end && insert.end <= text.len()
                && insert.end - insert.start <= EFFECT_LIMIT
            {
                let text = text.slice(insert.start..insert.end).to_string();
                if insert.count > 1 {
                    if let Err(message) = repeated_bytes(text.len(), insert.count) {
                        result = Err(message);
                    } else {
                        let at = insert.end;
                        edit.editor.replace_ranges([(at..at, text.repeat(insert.count - 1))], edit.window, edit.cx);
                    }
                }
                if self.recording.is_some() && insert.count == 1 && insert.change.is_none()
                    && matches!(insert.placement, Insert::Before | Insert::After | Insert::Indent
                    | Insert::LineEnd)
                {
                    if repeated_bytes(text.len(), 2).is_ok() {
                        recorded = Some(MacroStep::Insert(insert.placement, text.as_str().into()));
                    } else {
                        result = Err(EFFECT_ERROR);
                    }
                }
                if result.is_ok() {
                    self.last_change = Some(if let Some((target, count)) = insert.change {
                        Change::ChangeInsert { target, count, text }
                    } else {
                        Change::Insert { placement: insert.placement, text, count: insert.count }
                    });
                }
            }
            if insert.group { edit.editor.end_undo_group() }
        }
        let text = edit.editor.text();
        let selections = if let Some(block) = self.block {
            let point = normal_point(text, block.head);
            vec![(point..point, false)]
        } else { edit.editor.selections().into_iter().map(|selection| {
            let point = if was_insert {
                let point = head(&selection);
                if profile == EditorModeProfile::Helix { point }
                else {
                    let line = super::motion::line_content(text, row(text, point));
                    if point > line.start { grapheme(text, point, false) } else { point }
                }
            } else if before {
                selection.0.start
            } else if self.mode.visual() && !selection.1 {
                grapheme(text, head(&selection), false)
            } else {
                head(&selection)
            };
            if profile == EditorModeProfile::Helix {
                if was_insert { (point..point, false) } else { selection }
            } else {
                let point = normal_point(text, point);
                (point..point, false)
            }
        }).collect() };
        edit.editor.set_selections(selections, edit.cx);
        self.mode = profile.into();
        self.visual_anchor = None;
        self.block = None;
        self.clear_pending();
        if let Some(step) = recorded { self.record_step(step)? }
        result
    }

    fn repeat(&mut self, edit: &mut Edit<'_, '_>) -> Result {
        let requested = self.count.take();
        let Some(previous) = self.last_change.take() else { return Ok(()) };
        let result = (|| match &previous {
            Change::Operate(operator, target, count) => edit::operate(self, edit, *operator, *target,
                requested.or(*count), false, false),
            Change::Paste { before, helix, value, count } => edit::paste(self, edit, *before, true, *helix, false,
                requested.unwrap_or(*count), Some(value)),
            Change::Replace { character, count } => edit::replace_character(self, edit, *character,
                requested.unwrap_or(*count)),
            Change::ChangeInsert { target, count, text } => {
                if edit.editor.selections().len() != 1 { return Err("Repeating a change requires one cursor.") }
                edit::apply_operation(self, edit, super::modal_actions::Operator::Change, *target,
                    requested.or(*count), false, false, Some(text))
            }
            Change::Insert { placement, text, count } => {
                let count = requested.unwrap_or(*count);
                repeated_bytes(text.len(), count)?;
                if edit.editor.selections().len() != 1 { return Err("Repeating insertion requires one cursor.") }
                let added = text.repeat(count);
                let profile = if self.mode.is_helix() { EditorModeProfile::Helix } else { EditorModeProfile::Vim };
                edit::begin_insert(self, edit, *placement)?;
                let at = edit.editor.selected_range().start;
                edit.editor.replace_ranges([(at..at, added)], edit.window, edit.cx);
                self.finish_insert(profile, edit, false)?;
                Ok(())
            }
        })();
        self.last_change = Some(previous);
        result
    }

    fn record_step(&mut self, step: MacroStep) -> Result {
        if let Some(recording) = &mut self.recording {
            if let Err(message) = recording.push(step) {
                self.recording = None;
                return Err(message);
            }
        }
        Ok(())
    }

    fn replay_macro(edit: &mut Edit<'_, '_>, register: Option<char>, count: usize) -> Result {
        let mut macros = std::mem::take(&mut edit.registers.macros);
        let result = macros.replay(register, count, edit);
        edit.registers.macros = macros;
        result
    }

    pub(in crate::editor) fn track_edits(&mut self, event: &InputEditsEvent) {
        let skip_insertion = self.insertion.as_mut().is_some_and(|insert| std::mem::take(&mut insert.skip_edit_batch));
        for (change, text) in event.edits() {
            for point in self.marks.values_mut().chain(self.emacs_mark.iter_mut()) {
                if *point > change.old_end_byte {
                    *point = change.new_end_byte + (*point - change.old_end_byte);
                } else if *point >= change.start_byte {
                    *point = change.start_byte;
                }
                *point = (*point).min(text.len());
            }
            if let Some(insert) = self.insertion.as_mut().filter(|_| !skip_insertion) {
                if change.start_byte < insert.start || change.old_end_byte > insert.end {
                    insert.valid = false;
                } else {
                    insert.end = change.new_end_byte + (insert.end - change.old_end_byte);
                }
            }
        }
    }
}
