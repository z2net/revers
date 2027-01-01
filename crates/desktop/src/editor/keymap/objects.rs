use std::ops::Range;

use gpui_kit::component::input::{Rope, RopeExt};

use super::motion::{line_content, move_row, row, whole_lines, word_object};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TextObject {
    Word { big: bool },
    Paragraph,
    File,
    Pair { left: char, right: char },
    Quote(char),
}

impl TextObject {
    pub(super) fn range(self, text: &Rope, point: usize, around: bool, count: usize) -> Option<(Range<usize>, bool)> {
        let pair = match self {
            Self::Word { big } => return Some((word_object(text, point, count, around, big), false)),
            Self::File => return Some((0..text.len(), true)),
            Self::Paragraph => return Some((paragraph(text, row(text, point), count, around), true)),
            Self::Pair { left, right } => pair(text, point, left, right, count),
            Self::Quote(marker) => quotation(text, point, marker),
        }?;
        Some((if around { pair.start..pair.end + 1 } else { pair.start + 1..pair.end }, false))
    }
}

fn quotation(text: &Rope, point: usize, marker: char) -> Option<Range<usize>> {
    let line = line_content(text, row(text, point));
    let mut opening = None;
    let mut escaped = false;
    for (offset, ch) in text.slice(line.clone()).char_indices() {
        let offset = line.start + offset;
        if ch == marker && !escaped {
            if let Some(start) = opening.take() {
                if offset >= point { return Some(start..offset) }
            } else {
                opening = Some(offset);
            }
        }
        escaped = ch == '\\' && !escaped;
    }
    None
}

fn bracket_tokens(text: &Rope, left: char, right: char) -> impl Iterator<Item = (usize, bool)> + '_ {
    let mut quote = None;
    let mut escaped = false;
    text.char_indices().filter_map(move |(offset, ch)| {
        let escaped_here = escaped;
        escaped = ch == '\\' && !escaped;
        if ch == '\n' {
            quote = None;
        } else if matches!(ch, '\'' | '"' | '`') && !escaped_here {
            if quote == Some(ch) { quote = None }
            else if quote.is_none() { quote = Some(ch) }
        } else if quote.is_none() && !escaped_here && (ch == left || ch == right) {
            return Some((offset, ch == left));
        }
        None
    })
}

fn pair(text: &Rope, point: usize, left: char, right: char, count: usize) -> Option<Range<usize>> {
    let mut depth = 0usize;
    let mut at_point = 0usize;
    let mut next_open = None;
    for (offset, opens) in bracket_tokens(text, left, right) {
        if offset < point || offset == point && opens {
            depth = if opens { depth + 1 } else { depth.saturating_sub(1) };
            at_point = depth;
        } else if at_point == 0 && opens {
            next_open = Some(offset);
            break;
        } else if offset >= point {
            break;
        }
    }
    let target_depth = if next_open.is_some() && count == 1 { 1 } else { at_point.checked_sub(count - 1)? };
    if target_depth == 0 { return None }
    let mut opening = None;
    let mut depth = 0usize;
    for (offset, opens) in bracket_tokens(text, left, right) {
        if opens {
            depth += 1;
            if depth == target_depth && (offset <= point || next_open == Some(offset)) { opening = Some(offset) }
        } else {
            if depth == target_depth {
                if offset >= point {
                    if let Some(opening) = opening { return Some(opening..offset) }
                }
                opening = None;
            }
            depth = depth.saturating_sub(1);
        }
    }
    None
}

fn paragraph(text: &Rope, row: usize, count: usize, around: bool) -> Range<usize> {
    let last = text.lines_len().saturating_sub(1);
    let blank = |row| text.slice(line_content(text, row)).chars().all(char::is_whitespace);
    let starting_blank = blank(row);
    let mut first = row;
    while first > 0 && blank(first - 1) == starting_blank { first -= 1 }
    let mut end = row;
    for index in 0..count {
        let kind = blank(end);
        while end < last && blank(end + 1) == kind { end += 1 }
        if index + 1 == count || end == last { break }
        end = move_row(text, end, 1, true);
        if blank(end) && end < last {
            while end < last && blank(end) { end += 1 }
        }
    }
    if around {
        while end < last && blank(end + 1) { end += 1 }
        if starting_blank && end < last {
            end += 1;
            while end < last && !blank(end + 1) { end += 1 }
        }
    }
    whole_lines(text, first, end)
}
