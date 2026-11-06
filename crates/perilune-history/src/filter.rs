use std::fmt;

use perilune_config::HistoryConfig;
use regex::Regex;

use crate::secrets::{self, SecretKind};

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum RecordOutcome {
    Saved,
    Skipped(SkipReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    Disabled,
    Empty,
    LeadingSpace,
    Secret(SecretKind),
    Ignored(String),
    /// An ignore pattern that does not compile; nothing is saved until it is fixed, since
    /// the commands it was meant to keep out cannot be recognised.
    InvalidPattern {
        pattern: String,
        message: String,
    },
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => f.write_str("history is turned off"),
            Self::Empty => f.write_str("the command is empty"),
            Self::LeadingSpace => f.write_str("the command starts with a space"),
            Self::Secret(kind) => write!(f, "it looks like it contains a secret ({kind})"),
            Self::Ignored(pattern) => write!(f, "it matches the ignore pattern `{pattern}`"),
            Self::InvalidPattern { pattern, message } => write!(
                f,
                "the ignore pattern `{pattern}` is not a valid regular expression: {message}"
            ),
        }
    }
}

/// Decides whether `command` may be saved, without touching the database.
pub fn should_save(command: &str, config: &HistoryConfig) -> Result<(), SkipReason> {
    if !config.enabled || config.max_entries == 0 {
        return Err(SkipReason::Disabled);
    }
    if command.trim().is_empty() {
        return Err(SkipReason::Empty);
    }
    if command.starts_with([' ', '\t']) {
        return Err(SkipReason::LeadingSpace);
    }
    check_ignore_patterns(command, &config.ignore_patterns)?;
    if config.filter_secrets
        && let Some(kind) = secrets::detect(command)
    {
        return Err(SkipReason::Secret(kind));
    }
    Ok(())
}

fn check_ignore_patterns(command: &str, patterns: &[String]) -> Result<(), SkipReason> {
    patterns.iter().try_for_each(|pattern| {
        let regex = Regex::new(pattern).map_err(|err| SkipReason::InvalidPattern {
            pattern: pattern.clone(),
            message: err.to_string(),
        })?;
        if regex.is_match(command) {
            Err(SkipReason::Ignored(pattern.clone()))
        } else {
            Ok(())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> HistoryConfig {
        HistoryConfig::default()
    }

    #[test]
    fn ordinary_commands_are_saved() {
        assert_eq!(should_save("git status", &config()), Ok(()));
    }

    #[test]
    fn disabled_history_saves_nothing() {
        let off = HistoryConfig {
            enabled: false,
            ..config()
        };
        assert_eq!(should_save("ls", &off), Err(SkipReason::Disabled));
        let empty = HistoryConfig {
            max_entries: 0,
            ..config()
        };
        assert_eq!(should_save("ls", &empty), Err(SkipReason::Disabled));
    }

    #[test]
    fn blank_and_space_prefixed_commands_are_skipped() {
        assert_eq!(should_save("  \n", &config()), Err(SkipReason::Empty));
        assert_eq!(
            should_save(" secret-thing", &config()),
            Err(SkipReason::LeadingSpace)
        );
        assert_eq!(
            should_save("\tsecret-thing", &config()),
            Err(SkipReason::LeadingSpace)
        );
    }

    #[test]
    fn ignore_patterns_are_regular_expressions() {
        let config = HistoryConfig {
            ignore_patterns: vec!["^vault ".into()],
            ..config()
        };
        assert_eq!(
            should_save("vault read x", &config),
            Err(SkipReason::Ignored("^vault ".into()))
        );
        assert_eq!(should_save("echo vault ", &config), Ok(()));
    }

    #[test]
    fn invalid_ignore_patterns_fail_closed() {
        let config = HistoryConfig {
            ignore_patterns: vec!["(unclosed".into()],
            ..config()
        };
        assert!(matches!(
            should_save("ls", &config),
            Err(SkipReason::InvalidPattern { pattern, .. }) if pattern == "(unclosed"
        ));
    }

    #[test]
    fn secret_filtering_can_be_turned_off() {
        let command = concat!("export GH_TOKEN=", "hunter2");
        assert_eq!(
            should_save(command, &config()),
            Err(SkipReason::Secret(SecretKind::SecretAssignment))
        );
        let unfiltered = HistoryConfig {
            filter_secrets: false,
            ..config()
        };
        assert_eq!(should_save(command, &unfiltered), Ok(()));
    }

    #[test]
    fn reasons_read_as_one_line_notices() {
        assert_eq!(
            SkipReason::Secret(SecretKind::GitHubToken).to_string(),
            "it looks like it contains a secret (GitHub token)"
        );
    }
}
