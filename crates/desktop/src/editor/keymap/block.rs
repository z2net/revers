use std::ops::Range;

use gpui_kit::component::input::{Rope, RopeExt};

use super::modal_edit::Selection;
use super::motion::{grapheme, line_content, row};

#[derive(Clone, Copy)]
pub(super) struct Block {
    pub(super) anchor: usize,
    pub(super) head: usize,
}

fn next_column(text: &Rope, point: usize, column: usize, tab: usize) -> usize {
    column + if text.char_at(point) == Some('\t') { tab - column % tab } else { 1 }
}

pub(super) fn column(text: &Rope, point: usize, tab: usize) -> usize {
    let mut at = line_content(text, row(text, point)).start;
    let mut column = 0;
    while at < point {
        let next = grapheme(text, at, true);
        if next == at { break }
        column = next_column(text, at, column, tab);
        at = next;
    }
    column
}

pub(super) fn offset(text: &Rope, line: Range<usize>, requested: usize, tab: usize) -> (usize, usize) {
    let mut at = line.start;
    let mut column = 0;
    while at < line.end && column < requested {
        let next = grapheme(text, at, true);
        if next == at { break }
        let following = next_column(text, at, column, tab);
        if following > requested { return (at, column) }
        column = following;
        at = next;
    }
    (at, column)
}

impl Block {
    pub(super) fn selections(self, text: &Rope, tab: usize) -> Vec<Selection> {
        let anchor_row = row(text, self.anchor);
        let head_row = row(text, self.head);
        let anchor = column(text, self.anchor, tab);
        let head = column(text, self.head, tab);
        let left = anchor.min(head);
        let right = anchor.max(head);
        let reversed = head < anchor;
        let range = anchor_row.min(head_row)..=anchor_row.max(head_row);
        let mut selections = Vec::new();
        for row in std::iter::once(head_row).chain(range.filter(|row| *row != head_row)) {
            let line = line_content(text, row);
            let (start, width) = offset(text, line.clone(), left, tab);
            if start == line.end && width < left && row != head_row { continue }
            let (end, _) = offset(text, line.clone(), right, tab);
            let end = grapheme(text, end, true).min(line.end);
            selections.push((start..end, reversed));
        }
        selections
    }
}
