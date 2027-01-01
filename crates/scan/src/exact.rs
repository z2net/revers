use std::sync::atomic::AtomicBool;

use crate::{ScanError, check_cancel};

/// Prefix matcher for a nonempty exact byte sequence.
pub struct ExactMatcher<'a> {
    needle: &'a [u8],
    suffix: Vec<usize>,
    matched: usize,
    reverse: bool,
}

impl<'a> ExactMatcher<'a> {
    pub fn new(needle: &'a [u8]) -> Self {
        Self::prepare(needle, false, None).expect("An uncancellable exact search can be prepared")
    }

    pub(crate) fn prepare(
        needle: &'a [u8], reverse: bool, cancel: Option<&AtomicBool>,
    ) -> Result<Self, ScanError> {
        if needle.is_empty() {
            return Err(ScanError::EmptyPattern);
        }
        let mut matcher = Self { needle, suffix: vec![0], matched: 0, reverse };
        for i in 1..needle.len() {
            check_cancel(cancel)?;
            matcher.advance(matcher.byte(i), cancel)?;
            matcher.suffix.push(matcher.matched);
        }
        matcher.reset();
        Ok(matcher)
    }

    pub fn reset(&mut self) {
        self.matched = 0;
    }

    pub fn push(&mut self, byte: u8) -> bool {
        self.advance(byte, None).expect("An uncancellable exact search can advance")
    }

    pub(crate) fn advance(&mut self, byte: u8, cancel: Option<&AtomicBool>) -> Result<bool, ScanError> {
        while self.matched > 0 && self.byte(self.matched) != byte {
            check_cancel(cancel)?;
            self.matched = self.suffix[self.matched - 1];
        }
        if self.byte(self.matched) == byte {
            self.matched += 1;
        }
        if self.matched == self.needle.len() {
            self.matched = self.suffix[self.matched - 1];
            return Ok(true);
        }
        Ok(false)
    }

    fn byte(&self, index: usize) -> u8 {
        self.needle[if self.reverse { self.needle.len() - 1 - index } else { index }]
    }
}
