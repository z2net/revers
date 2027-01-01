use std::ops::ControlFlow::{Break, Continue};
use std::sync::atomic::{AtomicBool, Ordering};

use revers_scan::{BytePattern, IntegerWidth, ScanError, StreamMatcher};

#[test]
fn shared_patterns_match_literal_utf8_hex_and_unsigned_values() -> Result<(), ScanError> {
    let hex = BytePattern::hex("aB??00")?;
    assert_eq!(hex.len(), 3);
    assert!(hex.matches(&[0xab, 0x7f, 0]));
    assert!(BytePattern::hex("AB \t?? 00")?.matches(&[0xab, 0xff, 0]));
    assert!(!hex.matches(&[0xab, 0]));
    for invalid in ["", "A B", "AB ?F", "?? ?", "0x12"] {
        assert!(BytePattern::hex(invalid).is_err(), "{invalid:?}");
    }
    assert!(BytePattern::hex("????")?.matches(&[0x01, 0xff]));
    let utf8 = BytePattern::utf8(" я")?;
    assert_eq!(utf8.len(), 3);
    assert!(utf8.matches(" я".as_bytes()));
    assert!(!utf8.matches(" Я".as_bytes()));
    assert!(BytePattern::unsigned_le(0x1234, IntegerWidth::Two)?.matches(&[0x34, 0x12]));
    assert!(BytePattern::unsigned_le(0, IntegerWidth::Four)?.matches(&[0; 4]));
    assert!(BytePattern::unsigned_le(u64::MAX, IntegerWidth::Eight)?.matches(&[0xff; 8]));
    assert_eq!(BytePattern::unsigned_le(0x100, IntegerWidth::One).unwrap_err(), ScanError::NumberOverflow);
    Ok(())
}

#[test]
fn exact_and_masked_streams_handle_reverse_overlaps_seams_and_gaps() -> Result<(), ScanError> {
    let cancel = AtomicBool::new(false);
    for pattern in [BytePattern::hex("ABAB")?, BytePattern::hex("??AB")?] {
        for reverse in [false, true] {
            let mut matcher = if reverse { StreamMatcher::reversed(&pattern) } else { StreamMatcher::new(&pattern) };
            let mut hits = Vec::new();
            let chunks = [(4, &[0xab][..]), (5, &[0xab, 0xab][..]), (8, &[0xab][..])];
            for index in 0..chunks.len() {
                let (start, bytes) = chunks[if reverse { chunks.len() - 1 - index } else { index }];
                assert_eq!(matcher.push(start, bytes, &cancel, |at| {
                    hits.push(at);
                    Continue(())
                })?, Continue(()));
            }
            assert_eq!(hits.as_slice(), if reverse { &[5, 4] } else { &[4, 5] });
        }
    }
    let pattern = BytePattern::hex("ABCD")?;
    let mut matcher = StreamMatcher::new(&pattern);
    assert_eq!(matcher.push(4, &[0xab], &cancel, |_| panic!("incomplete"))?, Continue(()));
    matcher.reset();
    assert_eq!(matcher.push(5, &[0xcd], &cancel, |_| panic!("reset"))?, Continue(()));
    assert_eq!(matcher.push(5, &[0xab], &cancel, |_| panic!("overlap")), Err(ScanError::AddressOrder));
    assert_eq!(matcher.push(u64::MAX, &[0xab, 0xcd], &cancel, |_| panic!("overflow")),
        Err(ScanError::AddressOverflow));
    Ok(())
}

#[test]
fn visitor_stops_on_break_or_cancellation_and_hits_the_maximum_address() -> Result<(), ScanError> {
    let cancel = AtomicBool::new(false);
    let pattern = BytePattern::hex("??")?;
    let mut matcher = StreamMatcher::new(&pattern);
    let mut hits = Vec::new();
    assert_eq!(matcher.push(u64::MAX - 1, &[1, 2], &cancel, |at| {
        hits.push(at);
        Continue(())
    })?, Continue(()));
    assert_eq!(hits, [u64::MAX - 1, u64::MAX]);

    let mut hits = 0;
    let mut matcher = StreamMatcher::new(&pattern);
    assert_eq!(matcher.push(0, &[1, 2], &cancel, |_| { hits += 1; Break(()) })?, Break(()));
    assert_eq!(hits, 1);
    let mut matcher = StreamMatcher::new(&pattern);
    assert_eq!(matcher.push(0, &[1, 2], &cancel, |_| {
        cancel.store(true, Ordering::Relaxed);
        hits += 1;
        Continue(())
    }), Err(ScanError::Cancelled));
    assert_eq!(hits, 2);
    let mut matcher = StreamMatcher::new(&pattern);
    assert_eq!(matcher.push(0, &[1], &cancel, |_| panic!("cancelled")), Err(ScanError::Cancelled));
    Ok(())
}
