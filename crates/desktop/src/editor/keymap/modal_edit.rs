use std::ops::Range;

use gpui_kit::component::input::{EditorState, Rope, RopeExt};
use gpui_kit::{ClipboardEntry, ClipboardItem, Context, Window};

use super::modal_actions::{Insert, Operator, Target};
use super::motion::{Motion, first_nonblank, grapheme, line_content, move_row, row, whole_lines};
use super::state::{BufferKeymap, Change, ClipboardPolicy, EditorRegisters, Insertion, Mode, Register, RepeatTarget};

pub(super) const EFFECT_LIMIT: usize = 16 * 1024 * 1024;
pub(super) const EFFECT_ERROR: &str = "The editor operation exceeds the 16 MiB limit.";

pub(super) type Selection = (Range<usize>, bool);
pub(super) type Result<T = ()> = std::result::Result<T, &'static str>;

pub(super) struct Edit<'a, 'cx> {
    pub(super) editor: &'a mut EditorState,
    pub(super) registers: &'a mut EditorRegisters,
    pub(super) window: &'a mut Window,
    pub(super) cx: &'a mut Context<'cx, EditorState>,
}

pub(super) fn head((range, reversed): &Selection) -> usize {
    if *reversed { range.start } else { range.end }
}

pub(super) fn inclusive(text: &Rope, anchor: usize, target: usize) -> Selection {
    (anchor.min(target)..grapheme(text, anchor.max(target), true), target < anchor)
}

fn character_head(text: &Rope, selection: &Selection) -> usize {
    if selection.1 || selection.0.is_empty() {
        selection.0.start
    } else {
        grapheme(text, selection.0.end, false)
    }
}

pub(super) fn normal_point(text: &Rope, point: usize) -> usize {
    let line = line_content(text, row(text, point));
    if point >= line.end && !line.is_empty() { grapheme(text, line.end, false) } else { point }
}

fn sum_bytes(sizes: impl IntoIterator<Item = usize>) -> Result<usize> {
    sizes.into_iter().try_fold(0usize, |total, bytes| {
        total.checked_add(bytes).filter(|total| *total <= EFFECT_LIMIT).ok_or(EFFECT_ERROR)
    })
}

pub(super) fn repeated_bytes(size: usize, count: usize) -> Result<usize> {
    size.checked_mul(count).filter(|bytes| *bytes <= EFFECT_LIMIT).ok_or(EFFECT_ERROR)
}

pub(super) fn find_target(text: &Rope, point: usize, options: super::modal_actions::Find, character: char,
    count: usize, repeated: bool) -> Option<usize> {
    let line = line_content(text, row(text, point));
    let range = if options.multiline { 0..text.len() } else { line };
    let mut point = grapheme(text, point, options.forward);
    if options.adjacent && repeated {
        point = grapheme(text, point, options.forward);
    }
    let mut remaining = count;
    while range.start <= point && point < range.end {
        if text.char_at(point) == Some(character) {
            remaining -= 1;
            if remaining == 0 {
                return Some(if options.adjacent { grapheme(text, point, !options.forward) } else { point });
            }
        }
        let next = grapheme(text, point, options.forward);
        if next == point { break }
        point = next;
    }
    None
}

fn current_lines(text: &Rope, range: &Range<usize>, count: usize) -> Range<usize> {
    let first = row(text, range.start);
    let last = row(text, if range.is_empty() { range.end } else { grapheme(text, range.end, false) });
    whole_lines(text, first, move_row(text, last, count - 1, true))
}

fn action_range(editor: &EditorState, selection: &Selection, target: RepeatTarget, count: Option<usize>, visual: bool)
    -> Option<(Range<usize>, bool)> {
    let text = editor.text();
    let point = head(selection);
    let times = count.unwrap_or(1);
    let range = match target {
        RepeatTarget::Direct(target) => {
            if matches!(target, Target::Line | Target::SelectedLines) {
                let anchor = if target == Target::SelectedLines || visual { selection.0.clone() } else { point..point };
                return Some((current_lines(text, &anchor, times), true));
            }
            if visual || target == Target::Selection {
                return Some((selection.0.clone(), false));
            }
            let motion = match target {
                Target::Right => Motion::Right { wrap: false },
                Target::Left => Motion::Left { wrap: false },
                Target::LineEnd => Motion::LineEnd,
                _ => return None,
            };
            let to = motion.target(text, point, count);
            point.min(to)..point.max(to)
        }
        RepeatTarget::Motion(motion) => {
            let to = motion.target(text, point, count);
            if motion.is_linewise() {
                let a = row(text, point);
                let b = row(text, to);
                return Some((whole_lines(text, a.min(b), a.max(b)), true));
            }
            let end = if motion.includes_target() { grapheme(text, to.max(point), true) } else { to.max(point) };
            point.min(to)..end
        }
        RepeatTarget::Display(motion) => {
            let to = motion.target(editor, point, count);
            point.min(to)..point.max(to)
        }
        RepeatTarget::Object { around, object } => return object.range(text, point, around, times),
        RepeatTarget::Find { options, character } => {
            let to = find_target(text, point, options, character, times, false)?;
            let end = if options.forward { grapheme(text, to, true) } else { point };
            to.min(point)..end
        }
    };
    Some((range, false))
}

pub(super) fn motion_selection(state: &mut BufferKeymap, edit: &mut Edit<'_, '_>, motion: Motion, count: Option<usize>) {
    let helix_range = matches!(motion, Motion::WordStart { .. } | Motion::WordEnd { .. });
    let exclude_target = state.mode == Mode::HelixNormal && matches!(motion, Motion::WordStart { forward: true, .. });
    move_selection(state, edit, helix_range, |editor, point| {
        let text = editor.text();
        let target = motion.target(text, point, count);
        Some(if exclude_target && target > point { grapheme(text, target, false) } else { target })
    });
}

pub(super) fn move_selection(
    state: &mut BufferKeymap, edit: &mut Edit<'_, '_>, helix_range: bool,
    mut target: impl FnMut(&EditorState, usize) -> Option<usize>,
) {
    let text = edit.editor.text();
    if let Some(block) = &mut state.block {
        if let Some(next) = target(edit.editor, block.head) {
            block.head = normal_point(text, next);
            let selections = block.selections(text, edit.editor.indent_tab_size().tab_size.max(1));
            edit.editor.set_selections(selections, edit.cx);
        }
        return;
    }
    let selections = edit.editor.selections();
    let next = selections.iter().enumerate().map(|(index, selection)| {
        let point = if state.mode.visual() || state.mode.is_helix() { character_head(text, selection) } else { head(selection) };
        let Some(to) = target(edit.editor, point) else { return selection.clone() };
        match state.mode {
            Mode::VimVisual | Mode::VimVisualLine => {
                let anchor = if index == 0 {
                    *state.visual_anchor.get_or_insert(point)
                } else if selection.1 {
                    grapheme(text, selection.0.end, false)
                } else {
                    selection.0.start
                };
                if state.mode == Mode::VimVisualLine {
                    let a = row(text, anchor);
                    let b = row(text, to);
                    (whole_lines(text, a.min(b), a.max(b)), to < anchor)
                } else {
                    inclusive(text, anchor, normal_point(text, to))
                }
            }
            Mode::HelixSelect => {
                let anchor = if selection.1 { grapheme(text, selection.0.end, false) } else { selection.0.start };
                inclusive(text, anchor, to)
            }
            Mode::HelixNormal if helix_range => inclusive(text, point, to),
            Mode::HelixNormal => (to..to, false),
            _ => {
                let to = normal_point(text, to);
                (to..to, false)
            }
        }
    }).collect();
    edit.editor.set_selections(next, edit.cx);
}

pub(super) fn store_register(
    registers: &mut EditorRegisters, named: Option<char>, value: Register, yank: bool, cx: &Context<EditorState>,
) -> Result {
    if named == Some('_') { return Ok(()) }
    if matches!(named, Some('+' | '*')) {
        let item = ClipboardItem::new_string(value.text);
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if named == Some('*') {
            cx.write_to_primary(item);
            return Ok(());
        }
        cx.write_to_clipboard(item);
        return Ok(());
    }
    let clipboard = named.is_none() && match registers.clipboard {
        ClipboardPolicy::Always => true,
        ClipboardPolicy::OnYank => yank,
        ClipboardPolicy::Never => false,
    };
    let append = named.and_then(|key| key.is_ascii_uppercase().then_some(key.to_ascii_lowercase()))
        .and_then(|key| registers.named.get(&key));
    let named_bytes = if named.is_some_and(|key| key.is_ascii_alphabetic()) { value.text.len() } else { 0 };
    sum_bytes([value.text.len(), named_bytes, append.map_or(0, |item| item.text.len()),
        if clipboard { value.text.len() } else { 0 }])?;
    if let Some(key) = named.filter(|key| key.is_ascii_alphabetic()) {
        let mut stored = value.clone();
        if let Some(previous) = append {
            stored.text.insert_str(0, &previous.text);
            stored.linewise = previous.linewise && value.linewise;
            stored.blockwise = previous.blockwise && value.blockwise;
        }
        registers.named.insert(key.to_ascii_lowercase(), stored);
    }
    if clipboard {
        registers.last_clipboard = Some(blake3::hash(value.text.as_bytes()));
        cx.write_to_clipboard(ClipboardItem::new_string(value.text.clone()));
    } else if named.is_none() && registers.clipboard == ClipboardPolicy::OnYank {
        registers.last_clipboard = cx.read_from_clipboard().as_ref().and_then(clipboard_digest);
    }
    registers.unnamed = Some(value);
    Ok(())
}

fn register_text(edit: &Edit<'_, '_>, named: Option<char>) -> Result<Option<Register>> {
    if named == Some('_') { return Ok(None) }
    if let Some(key) = named.filter(|key| key.is_ascii_alphabetic()) {
        return Ok(edit.registers.named.get(&key.to_ascii_lowercase()).cloned());
    }
    let clipboard = match named {
        Some('+' | '*') => ClipboardPolicy::Always,
        Some(_) => ClipboardPolicy::Never,
        None => edit.registers.clipboard,
    };
    if clipboard != ClipboardPolicy::Never {
        let item = edit.cx.read_from_clipboard();
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let item = if named == Some('*') { edit.cx.read_from_primary() } else { item };
        let current = item.as_ref().and_then(clipboard_digest);
        if clipboard == ClipboardPolicy::Always || current.is_some() && current != edit.registers.last_clipboard {
            return item.map(|item| clipboard_register(item, edit.registers.unnamed.as_ref())).transpose().map(Option::flatten);
        }
    }
    Ok(edit.registers.unnamed.clone())
}

fn clipboard_digest(item: &ClipboardItem) -> Option<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    let mut any = false;
    for entry in &item.entries {
        if let ClipboardEntry::String(string) = entry {
            any |= !string.text().is_empty();
            hasher.update(string.text().as_bytes());
        }
    }
    any.then(|| hasher.finalize())
}

fn clipboard_register(item: ClipboardItem, unnamed: Option<&Register>) -> Result<Option<Register>> {
        let entries = item.entries.iter().filter_map(|entry| match entry {
            ClipboardEntry::String(string) => Some(string.text().as_str()),
            _ => None,
        });
        let bytes = sum_bytes(entries.clone().map(str::len))?;
        if bytes != 0 {
            let mut text = String::with_capacity(bytes);
            entries.for_each(|part| text.push_str(part));
            let known = unnamed.filter(|value| value.text == text);
            return Ok(Some(Register {
                linewise: known.is_some_and(|value| value.linewise),
                blockwise: known.is_some_and(|value| value.blockwise),
                text,
            }));
        }
    Ok(None)
}

pub(super) fn operate(
    state: &mut BufferKeymap, edit: &mut Edit<'_, '_>, operator: Operator, target: RepeatTarget, count: Option<usize>,
    helix_selection: bool, keep_register: bool,
) -> Result {
    apply_operation(state, edit, operator, target, count, helix_selection, keep_register, None)
}

pub(super) fn apply_operation(
    state: &mut BufferKeymap, edit: &mut Edit<'_, '_>, operator: Operator, target: RepeatTarget, count: Option<usize>,
    helix_selection: bool, keep_register: bool, inserted: Option<&str>,
) -> Result {
    let text = edit.editor.text();
    let selections = edit.editor.selections();
    let linewise_mode = state.mode == Mode::VimVisualLine;
    let blockwise = state.mode == Mode::VimVisualBlock;
    let visual = state.mode.visual() || helix_selection;
    let mut ranges = Vec::new();
    let mut linewise = linewise_mode;
    for mut selection in selections {
        if helix_selection && selection.0.is_empty() {
            selection.0.end = grapheme(text, selection.0.start, true);
        }
        let selection_target = if linewise_mode { RepeatTarget::Direct(Target::SelectedLines) } else { target };
        if let Some((range, lines)) = action_range(edit.editor, &selection, selection_target, count, visual) {
            linewise |= lines;
            if !range.is_empty() { ranges.push(range) }
        }
    }
    if ranges.is_empty() { return Ok(()) }
    ranges.sort_unstable_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut().filter(|last| range.start < last.end || linewise && range.start == last.end) {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    let start = merged[0].start;
    let register = state.register.take();
    if matches!(operator, Operator::Delete | Operator::Change | Operator::Yank) && !keep_register && register != Some('_') {
        let bytes = sum_bytes(merged.iter().map(Range::len).chain([merged.len() - 1]))?;
        sum_bytes([bytes, inserted.map_or(0, str::len)])?;
        let mut value = String::with_capacity(bytes);
        for (index, range) in merged.iter().enumerate() {
            if index != 0 && !value.ends_with('\n') { value.push('\n') }
            value.extend(text.slice(range.clone()).chars());
        }
        store_register(edit.registers, register, Register { text: value, linewise, blockwise }, operator == Operator::Yank,
            edit.cx)?;
    }
    if operator == Operator::Yank {
        if !helix_selection {
            edit.editor.set_selected_range(start..start, edit.cx);
            state.mode = Mode::VimNormal;
            state.block = None;
        } else {
            state.mode = Mode::HelixNormal;
        }
        return Ok(());
    }
    let case = matches!(operator, Operator::Uppercase | Operator::Lowercase | Operator::ToggleCase);
    if case {
        sum_bytes(merged.iter().flat_map(|range| text.slice(range.clone()).chars())
            .flat_map(|ch| case_chars(ch, operator)).map(char::len_utf8))?;
    }
    let ending = if linewise && operator == Operator::Change && merged[0].end < text.len() {
        if text.char_at(merged[0].end.saturating_sub(2)) == Some('\r') { "\r\n" } else { "\n" }
    } else { "" };
    let edits = merged.into_iter().map(|mut range| {
        let replacement = if case {
            text.slice(range.clone()).chars().flat_map(|ch| case_chars(ch, operator)).collect()
        } else {
            if linewise && operator == Operator::Delete && range.end == text.len() && range.start > 0
                && text.char_at(range.end.saturating_sub(1)) != Some('\n')
            {
                range.start = grapheme(text, range.start, false);
            }
            let inserted = inserted.unwrap_or("");
            let mut value = String::with_capacity(inserted.len() + ending.len());
            value.push_str(inserted);
            value.push_str(ending);
            value
        };
        (range, replacement)
    }).collect::<Vec<_>>();
    let change_carets = if operator == Operator::Change && inserted.is_none() {
        let mut source = 0;
        let mut destination = 0;
        edits.iter().map(|(range, replacement)| {
            destination += range.start - source;
            let point = destination;
            source = range.end;
            destination += replacement.len();
            (point..point, false)
        }).collect()
    } else {
        Vec::new()
    };
    if operator == Operator::Change && inserted.is_none() {
        edit.editor.begin_undo_group();
    }
    edit.editor.replace_ranges(edits, edit.window, edit.cx);
    let start = start.min(edit.editor.text().len());
    let change_caret_count = change_carets.len();
    if change_caret_count != 0 {
        edit.editor.set_selections(change_carets, edit.cx);
    } else if !helix_selection {
        let point = if let Some(inserted) = inserted {
            let text = edit.editor.text();
            normal_point(text, grapheme(text, (start + inserted.len()).min(text.len()), false))
        } else if operator == Operator::Change {
            start
        } else {
            normal_point(edit.editor.text(), start)
        };
        edit.editor.set_selected_range(point..point, edit.cx);
    }
    if operator == Operator::Change && inserted.is_none() {
        let valid = !visual && !helix_selection && change_caret_count == 1;
        state.insertion = Some(Insertion {
            placement: Insert::Before, start, end: start, group: true, valid, count: 1, skip_edit_batch: true,
            change: valid.then_some((target, count)),
        });
        state.mode = Mode::VimInsert;
    } else if !helix_selection {
        state.mode = Mode::VimNormal;
    } else {
        state.mode = Mode::HelixNormal;
    }
    state.block = None;
    if !visual && operator != Operator::Change {
        state.last_change = Some(Change::Operate(operator, target, count));
    }
    Ok(())
}

fn case_chars(ch: char, operator: Operator) -> impl Iterator<Item = char> {
    let uppercase = operator == Operator::Uppercase || (operator == Operator::ToggleCase && ch.is_lowercase());
    uppercase.then(|| ch.to_uppercase()).into_iter().flatten()
        .chain((!uppercase).then(|| ch.to_lowercase()).into_iter().flatten())
}

pub(super) fn begin_insert(state: &mut BufferKeymap, edit: &mut Edit<'_, '_>, placement: Insert) -> Result {
    let text = edit.editor.text();
    let selections = edit.editor.selections();
    let mut positions = Vec::with_capacity(selections.len());
    let mut newline_edits = Vec::new();
    for selection in &selections {
        let point = character_head(text, selection);
        let line = line_content(text, row(text, point));
        let at = match placement {
            Insert::Before => point,
            Insert::After => grapheme(text, point, true).min(line.end),
            Insert::Indent => first_nonblank(text, row(text, point)),
            Insert::LineEnd => line.end,
            Insert::SelectionStart => selection.0.start,
            Insert::SelectionEnd => selection.0.end,
            Insert::Above | Insert::Below => {
                let row = row(text, point);
                let insert_at = if placement == Insert::Below { line.end } else { line.start };
                let newline = if text.char_at(line.end) == Some('\r') { "\r\n" } else { "\n" };
                let indented = first_nonblank(text, row);
                let prefix_size = indented - line.start;
                let inserted_size = sum_bytes([prefix_size, newline.len()])?;
                let indent = text.slice(line.start..indented);
                let mut value = String::with_capacity(inserted_size);
                if placement == Insert::Below { value.push_str(newline) }
                value.extend(indent.chars());
                if placement == Insert::Above { value.push_str(newline) }
                newline_edits.push((insert_at..insert_at, value));
                insert_at + if placement == Insert::Below { inserted_size } else { prefix_size }
            }
        };
        positions.push(at);
    }
    // Applying a line-opening command to several carets on the same row would
    // make their insertion positions ambiguous. Keep the existing selection.
    if !newline_edits.is_empty() && positions.len() != 1 {
        return Err("Opening a line in modal mode requires one cursor.");
    }
    let opening_line = !newline_edits.is_empty();
    edit.editor.begin_undo_group();
    if opening_line {
        edit.editor.replace_ranges(newline_edits, edit.window, edit.cx);
    }
    let start = positions[0];
    let single = positions.len() == 1;
    let selections = positions.into_iter().map(|point| (point..point, false)).collect();
    edit.editor.set_selections(selections, edit.cx);
    state.insertion = Some(Insertion {
        placement, start, end: start, group: true, valid: single, count: 1, skip_edit_batch: opening_line, change: None,
    });
    state.mode = Mode::VimInsert;
    Ok(())
}

pub(super) fn paste(
    state: &mut BufferKeymap, edit: &mut Edit<'_, '_>, before: bool, preserve: bool, helix: bool, replace: bool,
    count: usize, replay: Option<&Register>,
) -> Result {
    let value = match replay {
        Some(value) => value.clone(),
        None => match register_text(edit, state.register.take())? {
            Some(value) => value,
            None => return Ok(()),
        },
    };
    if value.text.is_empty() { return Ok(()) }
    let text = edit.editor.text();
    let selections = edit.editor.selections();
    let visual = state.mode.visual();
    let replace = replace || visual;
    if value.blockwise && !helix {
        paste_block(edit, &value.text, before, state.mode == Mode::VimVisualBlock, count, &selections)?;
        state.mode = Mode::VimNormal;
        state.block = None;
        if replay.is_none() {
            state.last_change = Some(Change::Paste { before, helix, value, count });
        }
        return Ok(());
    }
    let line_extra = usize::from(value.linewise && !value.text.ends_with('\n'));
    let unit_bytes = sum_bytes([value.text.len(), line_extra])?;
    let expanded = repeated_bytes(unit_bytes, count)?;
    let total = repeated_bytes(expanded, selections.len())?;
    let replaced = if replace && !preserve { sum_bytes(selections.iter().map(|(range, _)| range.len()))? } else { 0 };
    sum_bytes([total, value.text.len(), replaced])?;

    let mut edits = Vec::with_capacity(selections.len());
    let mut replaced_text = String::with_capacity(replaced);
    for selection in &selections {
        let point = character_head(text, selection);
        let newline = if value.text.ends_with("\r\n") { "\r\n" } else { "\n" };
        let line = line_content(text, row(text, point));
        let eof_line = value.linewise && !before && !replace && whole_lines(text, row(text, point), row(text, point)).end
            == text.len() && line.end == text.len() && text.len() != 0;
        let range = if replace {
            if !preserve { replaced_text.extend(text.slice(selection.0.clone()).chars()) }
            selection.0.clone()
        } else {
            let at = if value.linewise {
                if before { line.start } else { whole_lines(text, row(text, point), row(text, point)).end }
            } else if helix {
                if before { selection.0.start } else { selection.0.end }
            } else if before {
                point
            } else {
                grapheme(text, point, true).min(line.end)
            };
            at..at
        };
        let mut inserted = String::with_capacity(expanded);
        if eof_line { inserted.push_str(newline) }
        for index in 0..count {
            if eof_line && index + 1 == count {
                inserted.push_str(value.text.strip_suffix(newline).unwrap_or(&value.text));
            } else {
                inserted.push_str(&value.text);
                if line_extra != 0 { inserted.push('\n') }
            }
        }
        edits.push((range, inserted));
    }
    if replace && !preserve && !replaced_text.is_empty() {
        store_register(edit.registers, None, Register { text: replaced_text, linewise: state.mode == Mode::VimVisualLine,
            blockwise: state.mode == Mode::VimVisualBlock },
            false, edit.cx)?;
    }
    edit.editor.replace_ranges(edits, edit.window, edit.cx);
    if visual {
        state.mode = Mode::VimNormal;
        state.block = None;
    }
    if replay.is_none() {
        state.last_change = Some(Change::Paste { before, helix, value, count });
    }
    Ok(())
}

fn paste_block(edit: &mut Edit<'_, '_>, value: &str, before: bool, selected_block: bool, count: usize,
    selections: &[Selection]) -> Result {
    let text = edit.editor.text();
    let tab = edit.editor.indent_tab_size().tab_size.max(1);
    if !selected_block && selections.len() != 1 {
        return Err("Block paste requires one cursor or an active block selection.");
    }
    let point = character_head(text, &selections[0]);
    let first_row = row(text, point);
    let line = line_content(text, first_row);
    let desired = if before || line.is_empty() { point } else { grapheme(text, point, true).min(line.end) };
    let column = super::block::column(text, desired, tab);
    let newline = if text.char_at(line.end) == Some('\r') { "\r\n" } else { "\n" };
    let rows = value.split('\n').map(|piece| piece.strip_suffix('\r').unwrap_or(piece));
    let mut budget = value.len();
    let mut plan = Vec::new();
    if selected_block {
        let mut selections: Vec<_> = selections.iter().map(|(range, _)| range.clone()).collect();
        selections.sort_unstable_by_key(|range| range.start);
        for (range, piece) in selections.into_iter().zip(rows.cycle()) {
            budget = sum_bytes([budget, repeated_bytes(piece.len(), count)?])?;
            plan.push((range, piece, 0, ""));
        }
    } else {
        for (index, piece) in rows.enumerate() {
            let row = first_row.checked_add(index).ok_or(EFFECT_ERROR)?;
            let (at, spaces, prefix) = if row < text.lines_len() {
                let line = line_content(text, row);
                let (at, width) = super::block::offset(text, line.clone(), column, tab);
                let padding = if at == line.end { column.saturating_sub(width) } else { 0 };
                (at, padding, "")
            } else {
                (text.len(), column, newline)
            };
            budget = sum_bytes([budget, repeated_bytes(piece.len(), count)?, spaces, prefix.len()])?;
            plan.push((at..at, piece, spaces, prefix));
        }
    }
    let edits = plan.into_iter().map(|(range, piece, spaces, prefix)| {
        let mut added = String::with_capacity(prefix.len() + spaces + piece.len() * count);
        added.push_str(prefix);
        added.extend(std::iter::repeat_n(' ', spaces));
        for _ in 0..count {
            if piece.is_empty() { break }
            added.push_str(piece);
        }
        (range, added)
    }).collect::<Vec<_>>();
    if let Some((range, _)) = edits.first() {
        let point = range.start;
        edit.editor.replace_ranges(edits, edit.window, edit.cx);
        let point = point.min(edit.editor.text().len());
        edit.editor.set_selected_range(point..point, edit.cx);
    }
    Ok(())
}

pub(super) fn replace_character(state: &mut BufferKeymap, edit: &mut Edit<'_, '_>, character: char, count: usize) -> Result {
    let text = edit.editor.text();
    let mut ranges = Vec::new();
    for selection in edit.editor.selections() {
        let mut range = selection.0;
        let size = if range.is_empty() {
            let end = line_content(text, row(text, range.start)).end;
            let mut size = 0;
            while size < count && range.end < end {
                let next = grapheme(text, range.end, true);
                if next == range.end { break }
                range.end = next;
                size += 1;
            }
            if size < count { return Ok(()) }
            size
        } else {
            let mut point = range.start;
            let mut size = 0;
            while point < range.end {
                let next = grapheme(text, point, true);
                if next == point { break }
                size += 1;
                point = next;
            }
            size
        };
        ranges.push((range, size));
    }
    let total = sum_bytes(ranges.iter().map(|(_, size)| *size))?;
    repeated_bytes(character.len_utf8(), total)?;
    let edits = ranges.into_iter().map(|(range, size)| (range, std::iter::repeat_n(character, size).collect::<String>()))
        .collect::<Vec<_>>();
    edit.editor.replace_ranges(edits, edit.window, edit.cx);
    if state.mode.visual() {
        state.mode = Mode::VimNormal;
        state.block = None;
    }
    state.last_change = Some(Change::Replace { character, count });
    Ok(())
}
