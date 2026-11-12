//! The names a session's machine went by, as its host tells them. A shell keeps the
//! name it started under, which the network may have changed since.

/// Most names kept from one answer.
const MAX_LOCAL_NAMES: usize = 8;
/// Longest name kept, as long as a DNS name may be.
const MAX_NAME_LEN: usize = 253;

/// The names fit to compare with: stripped of escapes and hidden characters, without
/// those left empty or longer than a host name may be, and only the first few.
pub(crate) fn tidy(names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|name| perilune_safety::text::strip(name).trim().to_owned())
        .filter(|name| !name.is_empty() && name.len() <= MAX_NAME_LEN)
        .take(MAX_LOCAL_NAMES)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_stripped_capped_and_few() {
        let names = vec![
            "cafe-12.example.net".to_owned(),
            "evil\x1b]0;owned\x07\u{202e}box".to_owned(),
            " \u{200b} ".to_owned(),
            "x".repeat(MAX_NAME_LEN + 1),
            "x".repeat(MAX_NAME_LEN),
        ];
        assert_eq!(
            tidy(&names),
            [
                "cafe-12.example.net".to_owned(),
                "evilbox".to_owned(),
                "x".repeat(MAX_NAME_LEN),
            ]
        );
        let many: Vec<_> = (0..20).map(|n| format!("host-{n}")).collect();
        let kept = tidy(&many);
        assert_eq!(kept.len(), MAX_LOCAL_NAMES);
        assert_eq!(kept[0], "host-0");
    }
}
