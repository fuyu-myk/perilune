//! Shell integration markers: scanning in chunks must find exactly what one pass finds.

#![no_main]

use libfuzzer_sys::fuzz_target;
use perilune_term::{Marker, MarkerScanner};

fuzz_target!(|data: &[u8]| {
    let Some((&chunk, bytes)) = data.split_first() else {
        return;
    };
    let whole = MarkerScanner::default().scan(bytes);
    let mut previous = 0;
    for (offset, _) in &whole {
        assert!(*offset >= previous && *offset <= bytes.len());
        previous = *offset;
    }
    assert_eq!(chunked(bytes, usize::from(chunk) + 1), whole);
});

/// Scans `bytes` as reads of `size` bytes, with offsets made relative to the start.
fn chunked(bytes: &[u8], size: usize) -> Vec<(usize, Marker)> {
    let mut scanner = MarkerScanner::default();
    let mut found = Vec::new();
    for (index, chunk) in bytes.chunks(size).enumerate() {
        let start = index * size;
        found.extend(
            scanner
                .scan(chunk)
                .into_iter()
                .map(|(offset, marker)| (start + offset, marker)),
        );
    }
    found
}
