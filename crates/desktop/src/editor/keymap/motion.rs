use std::ops::Range;

use gpui_kit::component::input::{BufferPoint, EditorState, Rope, RopeExt};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Motion {
    Left { wrap: bool },
    Right { wrap: bool },
    Vertical { down: bool },
    LineStart { indent: bool },
    LineEnd,
    DocumentStart,
    DocumentEnd,
    NextLine { down: bool },
    WordStart { forward: bool, big: bool },
    WordEnd { forward: bool, big: bool },
    Paragraph { forward: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DisplayMotion {
    Vertical { down: bool },
    Start { indent: bool },
    End,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LineBoundary {
    Start { indent: bool },
    End,
}

impl LineBoundary {
    pub(super) fn target(self, editor: &EditorState, point: usize, soft_wraps: bool) -> usize {
        let text = editor.text();
        let row = row(text, point);
        let line = line_content(text, row);
        let map = editor.display_map();
        match self {
            Self::Start { indent } => {
                let indent_start = line.start + text.slice(line.clone()).chars()
                    .take_while(|&ch| matches!(ch, ' ' | '\t')).count();
                if soft_wraps {
                    let display_row = map.offset_to_display_row(point, false);
                    let start = map.display_row_column_to_offset(display_row, 0);
                    if start > indent_start && start < point && text.is_char_boundary(start) {
                        return start;
                    }
                }
                if indent && (point > indent_start || point == line.start) { indent_start } else { line.start }
            }
            Self::End => {
                if soft_wraps {
                    // At a wrap seam, treat End as having reached the row above before moving to the logical end.
                    let display_row = map.offset_to_display_row(point, true);
                    let end = map.display_row_column_to_offset(display_row, line.len());
                    if end > point && end < line.end && text.is_char_boundary(end) {
                        return end;
                    }
                }
                line.end
            }
        }
    }
}

impl DisplayMotion {
    pub(super) fn target(self, editor: &EditorState, point: usize, count: Option<usize>) -> usize {
        let text = editor.text();
        let map = editor.display_map();
        let max_row = map.display_row_count().saturating_sub(1);
        let at = text.offset_to_point(point);
        let display = map.buffer_pos_to_display_pos(BufferPoint::new(at.row, at.column));
        let times = count.unwrap_or(1);
        let mut row = match self {
            Self::Vertical { down } => {
                let mut row = display.row;
                let mut remaining = times;
                let end = if down { max_row } else { 0 };
                while row != end && remaining != 0 {
                    if down { row += 1 } else { row -= 1 }
                    if !map.is_spacer_row(row) { remaining -= 1 }
                }
                if map.is_spacer_row(row) { display.row } else { row }
            }
            Self::Start { .. } => display.row,
            Self::End => display.row.saturating_add(times - 1).min(max_row),
        };
        while row > display.row && map.is_spacer_row(row) { row -= 1 }
        let column = match self {
            Self::Vertical { .. } => display.col,
            Self::Start { .. } => 0,
            Self::End => text.len(),
        };
        let mut offset = map.display_row_column_to_offset(row, column).min(text.len());
        while offset > 0 && !text.is_char_boundary(offset) { offset -= 1 }
        if matches!(self, Self::Start { indent: true }) {
            let end = map.display_row_column_to_offset(row, text.len()).min(text.len());
            while offset < end && text.char_at(offset).is_some_and(|ch| ch.is_whitespace() && !matches!(ch, '\r' | '\n')) {
                let next = grapheme(text, offset, true);
                if next == offset { break }
                offset = next;
            }
        }
        offset
    }
}

impl Motion {
    pub(super) fn target(self, text: &Rope, offset: usize, count: Option<usize>) -> usize {
        let row = row(text, offset);
        let line = line_content(text, row);
        let times = count.unwrap_or(1);
        match self {
            Self::Left { wrap } => walk(offset, times, |point| {
                if wrap || point > line.start { grapheme(text, point, false) } else { point }
            }),
            Self::Right { wrap } => walk(offset, times, |point| {
                if wrap || point < line.end { grapheme(text, point, true) } else { point }
            }),
            Self::Vertical { down } => {
                let column = text.offset_to_position(offset).character;
                let next = move_row(text, row, times, down);
                let line = line_content(text, next);
                let point = text.offset_to_position(line.start);
                text.position_to_offset(&gpui_kit::component::input::Position::new(point.line, column)).min(line.end)
            }
            Self::LineStart { indent: false } => line.start,
            Self::LineStart { indent: true } => first_nonblank(text, row),
            Self::LineEnd => line_content(text, move_row(text, row, times - 1, true)).end,
            Self::DocumentStart => first_nonblank(text, times.saturating_sub(1).min(last_row(text))),
            Self::DocumentEnd => first_nonblank(text, count.map_or(last_row(text), |n| (n - 1).min(last_row(text)))),
            Self::NextLine { down } => first_nonblank(text, move_row(text, row, times, down)),
            Self::WordStart { forward, big } => walk(offset, times, |point| word_start(text, point, forward, big)),
            Self::WordEnd { forward, big } => walk(offset, times, |point| word_end(text, point, forward, big)),
            Self::Paragraph { forward } => {
                let next = walk(row, times, |row| paragraph(text, row, forward));
                text.line_start_offset(next)
            }
        }
    }

    pub(super) fn is_linewise(self) -> bool {
        matches!(self, Self::Vertical { .. } | Self::NextLine { .. } | Self::DocumentStart | Self::DocumentEnd)
    }

    pub(super) fn includes_target(self) -> bool {
        matches!(self, Self::WordEnd { .. })
    }
}

fn walk(mut point: usize, count: usize, mut step: impl FnMut(usize) -> usize) -> usize {
    for _ in 0..count {
        let next = step(point);
        if next == point {
            break;
        }
        point = next;
    }
    point
}

pub(super) fn grapheme(text: &Rope, point: usize, forward: bool) -> usize {
    let end = text.len();
    if point == if forward { end } else { 0 } {
        return point;
    }
    let mut cursor = GraphemeCursor::new(point, end, true);
    let (mut chunk, mut start) = text.chunk(if forward { point } else { point - 1 });
    loop {
        let result = if forward { cursor.next_boundary(chunk, start) } else { cursor.prev_boundary(chunk, start) };
        match result {
            Ok(boundary) => return boundary.unwrap_or(if forward { end } else { 0 }),
            Err(GraphemeIncomplete::NextChunk) if start + chunk.len() < end => {
                (chunk, start) = text.chunk(start + chunk.len());
            }
            Err(GraphemeIncomplete::PrevChunk) if start > 0 => (chunk, start) = text.chunk(start - 1),
            Err(GraphemeIncomplete::PreContext(offset)) if offset > 0 => {
                let (context, start) = text.chunk(offset - 1);
                cursor.provide_context(context, start);
            }
            Err(_) => return point,
        }
    }
}

pub(super) fn row(text: &Rope, point: usize) -> usize {
    text.offset_to_point(point).row
}

fn last_row(text: &Rope) -> usize {
    text.lines_len().saturating_sub(1)
}

pub(super) fn move_row(text: &Rope, row: usize, count: usize, down: bool) -> usize {
    if down { row.saturating_add(count).min(last_row(text)) } else { row.saturating_sub(count) }
}

pub(super) fn line_content(text: &Rope, row: usize) -> Range<usize> {
    let start = text.line_start_offset(row);
    let raw_end = text.line_end_offset(row);
    let end = if raw_end > start && text.char_at(raw_end - 1) == Some('\r') { raw_end - 1 } else { raw_end };
    start..end
}

pub(super) fn whole_lines(text: &Rope, first: usize, last: usize) -> Range<usize> {
    let end = if last < last_row(text) { text.line_start_offset(last + 1) } else { text.len() };
    text.line_start_offset(first)..end
}

pub(super) fn first_nonblank(text: &Rope, row: usize) -> usize {
    let line = line_content(text, row);
    let indent: usize = text.slice(line.clone()).chars().take_while(|ch| ch.is_whitespace())
        .map(char::len_utf8).sum();
    line.start + indent
}

#[derive(Clone, Copy, PartialEq)]
enum WordClass { End, Space, Word, Punctuation }

fn class(text: &Rope, point: usize, big: bool) -> WordClass {
    match text.char_at(point) {
        None => WordClass::End,
        Some(ch) if ch.is_whitespace() => WordClass::Space,
        Some(ch) if big || ch.is_alphanumeric() || ch == '_' => WordClass::Word,
        Some(_) => WordClass::Punctuation,
    }
}

fn word_start(text: &Rope, mut point: usize, forward: bool, big: bool) -> usize {
    if forward {
        let current = class(text, point, big);
        while point < text.len() && class(text, point, big) == current {
            let next = grapheme(text, point, true);
            if next == point { return point }
            point = next;
        }
        while class(text, point, big) == WordClass::Space {
            let next = grapheme(text, point, true);
            if next == point { return point }
            point = next;
        }
    } else {
        point = grapheme(text, point, false);
        while point > 0 && class(text, point, big) == WordClass::Space {
            let next = grapheme(text, point, false);
            if next == point { return point }
            point = next;
        }
        let current = class(text, point, big);
        while point > 0 {
            let previous = grapheme(text, point, false);
            if previous == point || class(text, previous, big) != current { break }
            point = previous;
        }
    }
    point
}

fn word_end(text: &Rope, mut point: usize, forward: bool, big: bool) -> usize {
    let original = class(text, point, big);
    point = grapheme(text, point, forward);
    if !forward && original != WordClass::Space && original != WordClass::End {
        while point > 0 && class(text, point, big) == original {
            let previous = grapheme(text, point, false);
            if previous == point { return point }
            point = previous;
        }
    }
    while class(text, point, big) == WordClass::Space {
        let next = grapheme(text, point, forward);
        if next == point { return point }
        point = next;
    }
    if forward {
        let current = class(text, point, big);
        while point < text.len() {
            let next = grapheme(text, point, true);
            if next == point || class(text, next, big) != current { break }
            point = next;
        }
    }
    point
}

pub(super) fn word_object(text: &Rope, point: usize, count: usize, around: bool, big: bool) -> Range<usize> {
    let current = class(text, point, big);
    let mut start = point;
    while start > 0 {
        let previous = grapheme(text, start, false);
        if previous == start || class(text, previous, big) != current { break }
        start = previous;
    }
    let last = if count == 1 && current == WordClass::Space {
        word_start(text, point, true, big)
    } else {
        let next = grapheme(text, point, true);
        let last = if class(text, next, big) == current {
            word_end(text, point, true, big)
        } else {
            point
        };
        grapheme(text, walk(last, count - 1, |point| word_end(text, point, true, big)), true)
    };
    let mut end = last;
    if around {
        while end < text.len() && class(text, end, big) == WordClass::Space && row(text, end) == row(text, point) {
            let next = grapheme(text, end, true);
            if next == end { break }
            end = next;
        }
        if end == last {
            while start > 0 {
                let previous = grapheme(text, start, false);
                if previous == start || class(text, previous, big) != WordClass::Space
                    || row(text, previous) != row(text, point)
                {
                    break;
                }
                start = previous;
            }
        }
    }
    start..end
}

fn paragraph(text: &Rope, row: usize, forward: bool) -> usize {
    let boundary = if forward { last_row(text) } else { 0 };
    let mut next = move_row(text, row, 1, forward);
    while next != boundary && line_content(text, next).is_empty() {
        next = move_row(text, next, 1, forward);
    }
    while next != boundary && !line_content(text, next).is_empty() {
        next = move_row(text, next, 1, forward);
    }
    next
}
