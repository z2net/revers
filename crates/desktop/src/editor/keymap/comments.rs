use std::ops::{Range, RangeInclusive};

use gpui_kit::component::input::{EditorState, Rope, RopeExt};
use gpui_kit::{Context, Window};

use super::motion::{line_content, row};

pub(super) fn toggle(
    editor: &mut EditorState, advance_downwards: bool, ignore_indent: bool, comment_empty_lines: bool,
    window: &mut Window, cx: &mut Context<EditorState>,
) -> bool {
    if !editor.is_editable() || editor.is_composing() { return false }
    // Source's extension bindings select one of these built-in language names.
    let markers: &[&str] = match editor.language_name().as_ref() {
        "rust" => &["//", "//!", "///"],
        "c" | "cpp" | "json" | "typescript" | "javascript" => &["//"],
        "bash" | "python" | "toml" => &["#"],
        _ => return false,
    };
    let mut prefix = markers[0].to_owned();
    if !ignore_indent { prefix.push(' '); }

    let selections = editor.selections();
    let mut ranges: Vec<_> = selections.iter().map(|(range, _)| range).collect();
    ranges.sort_by_key(|range| range.start);
    let text = editor.text();
    let mut next_row = 0;
    let mut edits = Vec::new();
    for range in ranges {
        let start = row(text, range.start);
        let end = row(text, range.end);
        let last = end - usize::from(end > start && range.end == text.line_start_offset(end));
        let first = start.max(next_row);
        if first > last { continue }
        edits.extend(comment_edits(text, first..=last, markers, &prefix, ignore_indent, comment_empty_lines));
        next_row = last + 1;
    }
    if edits.is_empty() { return true }

    let mut shift = 0;
    let mapped_ends: Vec<_> = edits.iter().map(|(range, replacement)| {
        let mapped_end = range.start.saturating_add_signed(shift) + replacement.len();
        shift += replacement.len() as isize - range.len() as isize;
        mapped_end
    }).collect();
    let map_offset = |offset: usize, after_prefix: bool| {
        let past = edits.partition_point(|(range, _)| {
            range.start < offset || (range.start == offset && (after_prefix || !range.is_empty()))
        });
        if past == 0 { return offset }
        mapped_ends[past - 1] + offset.saturating_sub(edits[past - 1].0.end)
    };
    // Starts and carets follow the text after a new marker. A selection ending
    // at a marker inserted for another selection stops before that marker.
    let mut mapped: Vec<_> = selections.into_iter().map(|(range, reversed)| {
        (map_offset(range.start, true)..map_offset(range.end, range.is_empty()), reversed)
    }).collect();

    editor.begin_undo_group();
    editor.replace_ranges(edits, window, cx);
    if advance_downwards {
        advance_carets(editor.text(), &mut mapped);
    }
    editor.set_selections(mapped, cx);
    editor.end_undo_group();
    true
}

fn comment_edits<'a>(
    text: &Rope, rows: RangeInclusive<usize>, markers: &[&str], prefix: &'a str,
    ignore_indent: bool, comment_empty_lines: bool,
) -> Vec<(Range<usize>, &'a str)> {
    let multiline = rows.start() < rows.end();
    let mut lines = Vec::new();
    let mut min_indent = usize::MAX;
    let mut commented = false;
    let mut uncommented = false;

    for row in rows {
        let line = line_content(text, row);
        let content = text.slice(line.clone());
        let indent = content.chars().take_while(|&ch| matches!(ch, ' ' | '\t')).count();
        let blank = multiline && content.chars().skip(indent).all(char::is_whitespace);
        if blank && !comment_empty_lines { continue }
        let indent = if ignore_indent { 0 } else { indent };
        let start = line.start + indent;
        let remove = markers.iter().filter_map(|marker| {
            let content = text.slice(start..line.end);
            let mut chars = content.chars();
            chars.by_ref().take(marker.len()).eq(marker.chars())
                .then(|| marker.len() + usize::from(!ignore_indent && chars.next() == Some(' ')))
        }).max().unwrap_or(0);
        if !blank {
            commented |= remove > 0;
            uncommented |= remove == 0;
        }
        min_indent = min_indent.min(indent);
        lines.push((line.start, start..start + remove));
    }

    if commented && !uncommented {
        lines.into_iter().filter(|(_, range)| !range.is_empty()).map(|(_, range)| (range, "")).collect()
    } else {
        lines.into_iter().map(|(start, _)| {
            let at = start + min_indent;
            (at..at, prefix)
        }).collect()
    }
}

fn advance_carets(text: &Rope, selections: &mut [(Range<usize>, bool)]) {
    let from = row(text, selections[0].0.start);
    if selections.iter().any(|(range, _)| !range.is_empty() || row(text, range.start) != from) { return }
    let next = line_content(text, from + 1);
    let start = text.line_start_offset(from);
    for (range, _) in selections {
        let offset = next.start + (range.start - start).min(next.len());
        let offset = text.point_to_offset(text.offset_to_point(offset));
        *range = offset..offset;
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::base::Root;
    use gpui_kit::component::input::{EditorState, Redo, Undo};
    use gpui_kit::{AppContext, EntityInputHandler, Focusable, TestAppContext, VisualTestContext};

    use super::toggle;
    use crate::workspace::tests::frame;

    #[gpui_kit::test]
    fn imported_toggle_comments_preserves_selections_and_history(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let before = "  α\n  \n    b\nrest\n/// tail";
        let after = "  // α\n  // \n  //   b\nrest\ntail";
        let mut editor = None;
        let handle = cx.add_window(|window, cx| {
            let state = cx.new(|cx| EditorState::new(window, cx).language("rust").default_value(before));
            editor = Some(state.clone());
            Root::new(state, window, cx)
        });
        let editor = editor.unwrap();
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        visual.update(|window, cx| editor.update(cx, |state, cx| {
            state.set_selections(vec![(2..14, true), (26..26, false)], cx);
            state.focus(window, cx);
        }));
        frame(&mut visual);

        visual.update(|window, cx| editor.update(cx, |state, cx| {
            assert!(toggle(state, false, false, true, window, cx));
            assert_eq!(state.value(), after);
            assert_eq!(state.selections(), vec![(5..23, true), (31..31, false)]);
        }));
        visual.update(|window, cx| editor.read(cx).focus_handle(cx).dispatch_action(&Undo, window, cx));
        assert_eq!(editor.read_with(cx, |state, _| state.value()), before);
        assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(2..14, true), (26..26, false)]);
        visual.update(|window, cx| editor.read(cx).focus_handle(cx).dispatch_action(&Redo, window, cx));
        assert_eq!(editor.read_with(cx, |state, _| state.value()), after);
        assert_eq!(editor.read_with(cx, |state, _| state.selections()), vec![(5..23, true), (31..31, false)]);

        visual.update(|window, cx| editor.update(cx, |state, cx| {
            let input = "  x\n \t\n    y";
            state.set_value(input, window, cx);
            state.set_selected_range(0..input.len(), cx);
            assert!(toggle(state, false, false, false, window, cx));
            assert_eq!(state.value(), "  // x\n \t\n  //   y");
            assert!(toggle(state, false, false, true, window, cx));
            assert_eq!(state.value(), input);

            state.set_value("  x\nabcdef", window, cx);
            state.set_selected_range(2..2, cx);
            assert!(toggle(state, true, true, true, window, cx));
            assert_eq!(state.value(), "//  x\nabcdef");
            assert_eq!(state.selections(), vec![(10..10, false)]);

            state.set_readonly(true, cx);
            assert!(!toggle(state, false, false, true, window, cx));
            assert_eq!(state.value(), "//  x\nabcdef");
            state.set_readonly(false, cx);
            state.set_highlighter("text", cx);
            assert!(!toggle(state, false, false, true, window, cx));
            assert_eq!(state.value(), "//  x\nabcdef");

            state.set_highlighter("rust", cx);
            state.replace_and_mark_text_in_range(None, "未", None, window, cx);
            assert!(state.is_composing());
            let composing = state.value();
            assert!(!toggle(state, false, false, true, window, cx));
            assert_eq!(state.value(), composing);
            assert!(state.is_composing());
        }));
    }
}
