//! Catches credentials in formats no rule knows by how random they look.

use std::sync::LazyLock;

use regex::Regex;

use super::rules::mixes_cases_and_digits;

const MIN_LEN: usize = 24;
const MIN_BITS_PER_CHAR: f64 = 4.0;
const MIN_DIGITS: usize = 2;

/// Base64 and base64url runs; `=` only as trailing padding so `NAME=value` splits apart.
static CANDIDATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9+/_-]{24,}={0,2}").expect("the candidate pattern is valid")
});

pub(super) fn has_random_token(command: &str) -> bool {
    command
        .split_whitespace()
        .map(scannable_part)
        .flat_map(|text| CANDIDATE.find_iter(text))
        .any(|token| looks_random(token.as_str()))
}

/// A URL's host and path are addresses, not secrets; only its query is worth a look.
fn scannable_part(word: &str) -> &str {
    if word.contains("://") {
        word.split_once('?').map_or("", |(_, query)| query)
    } else {
        word
    }
}

fn looks_random(token: &str) -> bool {
    if is_path_like(token) {
        token.split('/').any(is_random)
    } else {
        is_random(token)
    }
}

fn is_path_like(token: &str) -> bool {
    token.starts_with('/') || token.matches('/').count() >= 2
}

/// Random text scatters digits throughout; a lone digit usually ends an identifier like
/// `UserServiceTest2`.
fn is_random(text: &str) -> bool {
    text.len() >= MIN_LEN
        && mixes_cases_and_digits(text)
        && text.bytes().filter(u8::is_ascii_digit).count() >= MIN_DIGITS
        && shannon_entropy(text) > MIN_BITS_PER_CHAR
}

fn shannon_entropy(text: &str) -> f64 {
    let mut counts = [0u32; 256];
    for byte in text.bytes() {
        counts[usize::from(byte)] += 1;
    }
    let len = text.len() as f64;
    counts
        .iter()
        .filter(|&&count| count > 0)
        .map(|&count| {
            let p = f64::from(count) / len;
            -p * p.log2()
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entropy_counts_bits_per_character() {
        assert_eq!(shannon_entropy("aaaa"), 0.0);
        assert!((shannon_entropy("abcd") - 2.0).abs() < 1e-9);
    }

    #[test]
    fn random_tokens_need_length_mixed_classes_and_entropy() {
        assert!(is_random("Zx9Qm2Lp8Rt4Vw6Yb1Nc3Kd5"));
        assert!(!is_random("Zx9Qm2Lp8Rt4Vw6Yb1Nc3K"));
        assert!(!is_random("zx9qm2lp8rt4vw6yb1nc3kd5"));
        assert!(!is_random("ThisIsAVeryLongClassName2"));
    }

    #[test]
    fn paths_are_judged_by_their_segments() {
        assert!(!looks_random(
            "/home/user1/Projects/MyApp2/src/Button2Group"
        ));
        assert!(looks_random("/tmp/Zx9Qm2Lp8Rt4Vw6Yb1Nc3Kd5"));
        assert!(looks_random("q8Wz3Rk1Lm9Xv4Bn7/Tc2Hy6Jd5Fg0Ps"));
    }

    #[test]
    fn urls_are_scanned_only_in_their_query() {
        assert_eq!(scannable_part("https://example.com/a/b"), "");
        assert_eq!(scannable_part("https://example.com/a?sig=x"), "sig=x");
        assert_eq!(scannable_part("plain"), "plain");
    }
}
