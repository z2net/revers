mod exact;
mod stream;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

pub use exact::ExactMatcher;
pub use stream::StreamMatcher;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegerWidth {
    One,
    Two,
    Four,
    Eight,
}

#[derive(Clone, Debug)]
pub struct BytePattern(Pattern);

#[derive(Clone, Debug)]
enum Pattern {
    Exact(Vec<u8>),
    Masked { len: usize, fixed: Vec<(usize, u8)> },
}

impl BytePattern {
    pub fn hex(text: &str) -> Result<Self, ScanError> {
        let mut bytes = text.bytes();
        let mut pattern = Vec::new();
        while let Some(first) = bytes.find(|byte| !byte.is_ascii_whitespace()) {
            let second = bytes.next().ok_or(ScanError::InvalidHex)?;
            let byte = if (first, second) == (b'?', b'?') {
                None
            } else {
                let digit = |byte: u8| (byte as char).to_digit(16).ok_or(ScanError::InvalidHex);
                Some(((digit(first)? << 4) | digit(second)?) as u8)
            };
            pattern.push(byte);
        }
        let len = pattern.len();
        if len == 0 {
            return Err(ScanError::EmptyPattern);
        }
        if pattern.iter().all(Option::is_some) {
            return Ok(Self(Pattern::Exact(pattern.into_iter().flatten().collect())));
        }
        let fixed = pattern.into_iter().enumerate().filter_map(|(index, byte)| byte.map(|byte| (index, byte))).collect();
        Ok(Self(Pattern::Masked { len, fixed }))
    }

    pub fn utf8(text: &str) -> Result<Self, ScanError> {
        if text.is_empty() {
            return Err(ScanError::EmptyPattern);
        }
        Ok(Self(Pattern::Exact(text.as_bytes().to_vec())))
    }

    pub fn unsigned_le(value: u64, width: IntegerWidth) -> Result<Self, ScanError> {
        let len = match width {
            IntegerWidth::One => 1,
            IntegerWidth::Two => 2,
            IntegerWidth::Four => 4,
            IntegerWidth::Eight => 8,
        };
        let bytes = value.to_le_bytes();
        if bytes[len..].iter().any(|&byte| byte != 0) {
            return Err(ScanError::NumberOverflow);
        }
        Ok(Self(Pattern::Exact(bytes[..len].to_vec())))
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Pattern::Exact(bytes) => bytes.len(),
            Pattern::Masked { len, .. } => *len,
        }
    }

    pub fn matches(&self, bytes: &[u8]) -> bool {
        match &self.0 {
            Pattern::Exact(pattern) => pattern == bytes,
            Pattern::Masked { len, fixed } => {
                bytes.len() == *len && fixed.iter().all(|&(index, byte)| bytes[index] == byte)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanError {
    EmptyPattern,
    InvalidHex,
    NumberOverflow,
    AddressOverflow,
    AddressOrder,
    Cancelled,
}

impl fmt::Display for ScanError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::EmptyPattern => "Enter a search pattern",
            Self::InvalidHex => "Expected hex byte pairs or ?? wildcards",
            Self::NumberOverflow => "The value does not fit the selected byte width",
            Self::AddressOverflow => "Search address range overflows",
            Self::AddressOrder => "Search chunks overlap or are out of order",
            Self::Cancelled => "The search was cancelled",
        })
    }
}

impl std::error::Error for ScanError {}

fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), ScanError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(ScanError::Cancelled);
    }
    Ok(())
}
