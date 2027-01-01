use std::collections::VecDeque;
use std::io::{self, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::input::{Position, Rope, RopeExt as _};

#[derive(Clone)]
pub(super) struct Match {
    pub(super) position: Position,
    pub(super) preview: String,
}

pub(super) struct Pattern {
    chars: Vec<char>,
    prefixes: Vec<usize>,
}

impl Pattern {
    pub(super) fn new(query: &str) -> Self {
        let chars: Vec<_> = query.chars().collect();
        let mut prefixes = vec![0; chars.len()];
        for index in 1..chars.len() {
            let mut prefix = prefixes[index - 1];
            while prefix > 0 && chars[index] != chars[prefix] {
                prefix = prefixes[prefix - 1];
            }
            if chars[index] == chars[prefix] {
                prefix += 1;
            }
            prefixes[index] = prefix;
        }
        Self { chars, prefixes }
    }

    pub(super) fn matcher(&self, preview_width: usize, limit: usize) -> Matcher<'_> {
        Matcher {
            pattern: self, preview_width: preview_width.max(1), limit, row: 0, column: 0, prefix: 0,
            context: VecDeque::new(), previews: VecDeque::new(), matches: Vec::new(), truncated: false,
        }
    }
}

pub(super) struct Matcher<'a> {
    pattern: &'a Pattern,
    preview_width: usize,
    limit: usize,
    row: usize,
    column: usize,
    prefix: usize,
    context: VecDeque<char>,
    previews: VecDeque<(usize, usize)>,
    matches: Vec<Match>,
    truncated: bool,
}

impl Matcher<'_> {
    fn push(&mut self, ch: char) {
        if ch == '\n' {
            self.row += 1;
            self.column = 0;
            self.prefix = 0;
            self.context.clear();
            self.previews.clear();
            return;
        }
        self.column += 1;
        let visible = if ch.is_control() { ' ' } else { ch };
        for &(index, _) in &self.previews {
            self.matches[index].preview.push(visible);
        }
        while self.previews.front().is_some_and(|(_, end)| *end <= self.column) {
            self.previews.pop_front();
        }
        if self.truncated || self.pattern.chars.is_empty() {
            return;
        }
        let right = self.preview_width / 2;
        self.context.push_back(visible);
        if self.context.len() > self.preview_width - right {
            self.context.pop_front();
        }
        while self.prefix > 0 && ch != self.pattern.chars[self.prefix] {
            self.prefix = self.pattern.prefixes[self.prefix - 1];
        }
        if ch == self.pattern.chars[self.prefix] {
            self.prefix += 1;
        }
        if self.prefix == self.pattern.chars.len() {
            let line = u32::try_from(self.row).ok();
            let column = u32::try_from(self.column - self.prefix).ok();
            match (line, column) {
                (Some(line), Some(column)) if self.matches.len() < self.limit => {
                    if right > 0 {
                        self.previews.push_back((self.matches.len(), self.column.saturating_add(right)));
                    }
                    self.matches.push(Match {
                        position: Position::new(line, column), preview: self.context.iter().collect(),
                    });
                }
                _ => self.truncated = true,
            }
            self.prefix = 0;
        }
    }

    pub(super) fn rope(mut self, rope: &Rope, cancel: &AtomicBool) -> io::Result<(Vec<Match>, bool)> {
        for (index, ch) in rope.chars().enumerate() {
            if index % self.preview_width == 0 && cancel.load(Ordering::Relaxed) {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            self.push(ch);
            if self.truncated && self.previews.is_empty() {
                break;
            }
        }
        Ok((self.matches, self.truncated))
    }

    pub(super) fn file(mut self, reader: impl Read, cancel: &AtomicBool) -> io::Result<(Vec<Match>, bool)> {
        let mut reader = BufReader::new(reader);
        let mut bytes = vec![0; reader.capacity()];
        let mut trailing = 0;
        let mut start = true;
        let mut cr = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            let count = reader.read(&mut bytes[trailing..])?;
            if count == 0 {
                if trailing > 0 {
                    return Err(io::Error::from(io::ErrorKind::InvalidData));
                }
                if cr {
                    self.push('\r');
                }
                return Ok((self.matches, self.truncated));
            }
            let end = trailing + count;
            let input = match std::str::from_utf8(&bytes[..end]) {
                Ok(input) => input,
                Err(error) if error.error_len().is_none() => {
                    std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(io::Error::other)?
                }
                Err(_) => return Err(io::Error::from(io::ErrorKind::InvalidData)),
            };
            if input.contains('\0') {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            let valid = input.len();
            for ch in input.chars() {
                if std::mem::take(&mut start) && ch == '\u{feff}' {
                    continue;
                }
                if cr && ch != '\n' {
                    self.push('\r');
                }
                cr = ch == '\r';
                if !cr {
                    self.push(ch);
                }
            }
            bytes.copy_within(valid..end, 0);
            trailing = end - valid;
        }
    }
}

pub(super) fn still_matches(text: &Rope, position: Position, query: &str) -> bool {
    let row = position.line as usize;
    if row >= text.lines_len() {
        return false;
    }
    let line = text.slice_line(row);
    let column = position.character as usize;
    let count = query.chars().count();
    let Some(end) = column.checked_add(count).filter(|end| *end <= line.len_chars()) else { return false };
    line.slice(line.char_to_byte_idx(column)..line.char_to_byte_idx(end)).chars().eq(query.chars())
}
