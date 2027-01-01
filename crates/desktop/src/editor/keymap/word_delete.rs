use std::ops::Range;

use gpui_kit::component::input::{EditorState, Rope, RopeExt};
use gpui_kit::{Context, Window};

use super::motion::{Motion, grapheme, line_content, row};

pub(super) fn delete_previous_word(editor: &mut EditorState, window: &mut Window, cx: &mut Context<EditorState>) {
    let selections = editor.selections();
    let text = editor.text();
    let mut last_word = 0..0;
    let mut ranges: Vec<_> = selections.iter().skip(1).rev().chain(selections.first()).map(|(range, _)| {
        if range.is_empty() {
            previous_delete_start(text, range.start, &mut last_word)..range.end
        } else {
            range.clone()
        }
    }).filter(|range| !range.is_empty()).collect();
    if ranges.is_empty() { return }

    ranges.sort_unstable_by_key(|range| range.start);
    let mut edits: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = edits.last_mut().filter(|last| range.start <= last.end) {
            last.end = last.end.max(range.end);
        } else {
            edits.push(range);
        }
    }

    let mut removed = 0;
    let destinations: Vec<_> = edits.iter().map(|range| {
        let destination = range.start - removed;
        removed += range.len();
        destination
    }).collect();
    let carets = selections.into_iter().map(|(range, _)| {
        let point = range.start;
        let passed = edits.partition_point(|range| range.start <= point);
        let point = if passed == 0 {
            point
        } else {
            destinations[passed - 1] + point.saturating_sub(edits[passed - 1].end)
        };
        (point..point, false)
    }).collect();

    editor.begin_undo_group();
    editor.replace_ranges(edits.into_iter().map(|range| (range, "")), window, cx);
    editor.set_selections(carets, cx);
    editor.end_undo_group();
}

fn previous_delete_start(text: &Rope, point: usize, last_word: &mut Range<usize>) -> usize {
    let row = row(text, point);
    let line = line_content(text, row);
    if point == line.start {
        return if row == 0 { point } else { line_content(text, row - 1).end };
    }
    if point > line.end { return point }

    let mut word_end = point;
    let mut whitespace = 0;
    for ch in text.chars_at(point).reversed().take_while(|ch| ch.is_whitespace() && !matches!(*ch, '\r' | '\n')) {
        word_end -= ch.len_utf8();
        whitespace += 1;
    }
    if whitespace > 1 || word_end == line.start { return word_end }

    let previous = grapheme(text, word_end, false);
    if !text.char_at(previous).is_some_and(|ch| ch.is_alphanumeric() || ch == '_') {
        // The editor has no public syntax-pair lookup for this span.
        return if whitespace == 0 { previous } else { word_end };
    }
    if last_word.start < word_end && word_end <= last_word.end {
        return last_word.start;
    }
    let start = Motion::WordStart { forward: false, big: false }.target(text, word_end, None).max(line.start);
    *last_word = start..word_end;
    start
}
