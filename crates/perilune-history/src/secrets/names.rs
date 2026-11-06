//! Which variable names hold secrets.

const SECRET_WORDS: &[&str] = &["TOKEN", "SECRET", "PASSWORD", "PASSWD", "APIKEY"];
const SECRET_PAIRS: &[(&str, &str)] = &[("API", "KEY"), ("PRIVATE", "KEY"), ("ACCESS", "KEY")];
const REFERENCE_SUFFIXES: &[&str] = &[
    "FILE", "PATH", "DIR", "URL", "URI", "NAME", "ID", "TYPE", "TTL",
];

/// Whether a variable name says it holds a secret, like `GH_TOKEN` or `DB_PASSWORD`, rather
/// than where to find one (`PASSWORD_FILE`) or something unrelated (`TOKENIZERS_PARALLELISM`).
pub(super) fn is_secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let words: Vec<&str> = upper.split('_').filter(|word| !word.is_empty()).collect();
    let Some(&last) = words.last() else {
        return false;
    };
    if REFERENCE_SUFFIXES.contains(&last) {
        return false;
    }
    let has_word = words
        .iter()
        .any(|word| SECRET_WORDS.iter().any(|secret| word.ends_with(secret)));
    let has_pair = words
        .windows(2)
        .any(|pair| SECRET_PAIRS.contains(&(pair[0], pair[1])));
    // `MYSQL_PWD` is a password, but a bare `PWD` or `OLDPWD` is a directory.
    let prefixed_pwd = words.len() > 1 && last == "PWD";
    has_word || has_pair || prefixed_pwd
}

/// fish `set` flags that make the following words names rather than a name and its value.
pub(super) fn set_takes_names(flags: &str) -> bool {
    flags
        .split_whitespace()
        .any(|flag| match flag.strip_prefix("--") {
            Some(long) => matches!(long, "erase" | "query" | "names" | "show"),
            None => flag.contains(['e', 'q', 'n', 'S']),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names_are_recognised_by_their_words() {
        for name in [
            "GH_TOKEN",
            "github_token",
            "DB_PASSWORD",
            "OPENAI_API_KEY",
            "SSH_PRIVATE_KEY",
            "NPMTOKEN",
            "CLIENT_SECRET",
            "MYSQL_PWD",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in [
            "TOKENIZERS_PARALLELISM",
            "PASSWORD_FILE",
            "SSH_PRIVATE_KEY_PATH",
            "AWS_ACCESS_KEY_ID",
            "SECRET_NAME",
            "KEYBOARD",
            "PATH",
            "PWD",
            "OLDPWD",
            "_",
        ] {
            assert!(!is_secret_name(name), "{name}");
        }
    }

    #[test]
    fn erase_and_query_flags_take_names() {
        assert!(set_takes_names(" -e"));
        assert!(set_takes_names(" -ge"));
        assert!(set_takes_names(" --query"));
        assert!(!set_takes_names(" -gx"));
        assert!(!set_takes_names(" --export --global"));
        assert!(!set_takes_names(""));
    }
}
