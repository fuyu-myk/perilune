//! Display-safe text and paste analysis: what is shown never carries a hidden character,
//! and pasted text never keeps a bracketed paste marker.

#![no_main]

use libfuzzer_sys::fuzz_target;
use perilune_safety::paste::{analyze_paste, bracketed_payload};
use perilune_safety::text::{classify, find_hidden, reveal, reveal_line, strip};

const MARKERS: &[&str] = &["\u{1b}[200~", "\u{1b}[201~", "\u{9b}200~", "\u{9b}201~"];

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);

    let stripped = strip(&text);
    assert!(stripped.chars().all(|c| classify(c).is_none()));
    assert_eq!(strip(&stripped), stripped);

    assert!(reveal_line(&text).chars().all(|c| classify(c).is_none()));
    assert!(
        reveal(&text)
            .chars()
            .all(|c| matches!(c, '\n' | '\t') || classify(c).is_none())
    );

    for hidden in find_hidden(&text) {
        assert!(text[hidden.byte_offset..].starts_with(hidden.ch));
    }

    analyze_paste(&text).summary();
    let payload = bracketed_payload(&text);
    assert!(MARKERS.iter().all(|marker| !payload.contains(marker)));
});
