use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::sync::atomic::AtomicBool;

use crate::{BytePattern, ExactMatcher, Pattern, ScanError, check_cancel};

pub struct StreamMatcher<'a> {
    pattern: &'a BytePattern,
    exact: Option<ExactMatcher<'a>>,
    window: VecDeque<u8>,
    last: Option<u64>,
    reverse: bool,
}

impl<'a> StreamMatcher<'a> {
    pub fn new(pattern: &'a BytePattern) -> Self {
        Self { pattern, exact: None, window: VecDeque::new(), last: None, reverse: false }
    }

    pub fn reversed(pattern: &'a BytePattern) -> Self {
        Self { reverse: true, ..Self::new(pattern) }
    }

    /// Break a contiguous run without resetting the required address order.
    pub fn reset(&mut self) {
        if let Some(exact) = &mut self.exact {
            exact.reset();
        }
        self.window.clear();
    }

    /// Supply bytes in ascending address order within each chunk.
    /// Discard this matcher after a break or cancellation.
    pub fn push(
        &mut self, start: u64, bytes: &[u8], cancel: &AtomicBool, mut on_match: impl FnMut(u64) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, ScanError> {
        let cancel = Some(cancel);
        check_cancel(cancel)?;
        if bytes.is_empty() {
            return Ok(ControlFlow::Continue(()));
        }
        let end = start.checked_add((bytes.len() - 1) as u64).ok_or(ScanError::AddressOverflow)?;
        if let Some(last) = self.last {
            let (low, high) = if self.reverse { (end, last) } else { (last, start) };
            if low >= high {
                return Err(ScanError::AddressOrder);
            }
            if low + 1 != high {
                self.reset();
            }
        }
        if let Pattern::Exact(needle) = &self.pattern.0
            && self.exact.is_none()
        {
            self.exact = Some(ExactMatcher::prepare(needle, self.reverse, cancel)?);
        }
        for i in 0..bytes.len() {
            check_cancel(cancel)?;
            let index = if self.reverse { bytes.len() - 1 - i } else { i };
            let byte = bytes[index];
            let matched = match &mut self.exact {
                Some(exact) => exact.advance(byte, cancel)?,
                None => self.match_masked(byte, cancel)?,
            };
            if matched {
                let address = start + index as u64;
                let hit = if self.reverse { address } else { address - (self.pattern.len() - 1) as u64 };
                check_cancel(cancel)?;
                if on_match(hit).is_break() {
                    return Ok(ControlFlow::Break(()));
                }
            }
        }
        self.last = Some(if self.reverse { start } else { end });
        Ok(ControlFlow::Continue(()))
    }

    fn match_masked(&mut self, byte: u8, cancel: Option<&AtomicBool>) -> Result<bool, ScanError> {
        let Pattern::Masked { len, fixed } = &self.pattern.0 else {
            unreachable!("Exact matching was prepared before reading the chunk");
        };
        if self.reverse {
            if self.window.len() == *len {
                self.window.pop_back();
            }
            self.window.push_front(byte);
        } else {
            if self.window.len() == *len {
                self.window.pop_front();
            }
            self.window.push_back(byte);
        }
        if self.window.len() != *len {
            return Ok(false);
        }
        for &(index, expected) in fixed {
            check_cancel(cancel)?;
            if self.window[index] != expected {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
