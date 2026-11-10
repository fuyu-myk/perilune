use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::ColorRef;

/// A regular expression matched against the lines programs print, and what to do when it
/// matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TriggerConfig {
    /// Matched within one line, its wrapped rows joined. Case counts unless it starts
    /// with `(?i)`.
    pub regex: String,
    /// The title of its notifications; without one they take the tab's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Colours the text it matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<ColorRef>,
    /// Fills the cells behind the text it matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<ColorRef>,
    /// Sends a desktop notification with the line while its pane is out of sight.
    #[serde(default)]
    pub notify: bool,
    /// Puts a dot on the pane's tab until the tab is looked at.
    #[serde(default)]
    pub mark_tab: bool,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

/// Why a trigger's regex cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidTrigger {
    #[error("regex is empty")]
    Empty,
    #[error("regex is {0} bytes long, more than the {max} allowed", max = TriggerConfig::MAX_REGEX_BYTES)]
    TooLong(usize),
    #[error("regex is too large once compiled; make it simpler")]
    TooLarge,
    #[error(
        "regex can match empty text, so it would match every line; require at least one character"
    )]
    MatchesEmpty,
    #[error("regex is not valid: {0}")]
    Regex(String),
    #[error("does nothing; set foreground, background, notify or mark_tab")]
    NoAction,
}

impl TriggerConfig {
    /// More would cost every line of output more than it is worth.
    pub const MAX_TRIGGERS: usize = 64;
    pub const MAX_REGEX_BYTES: usize = 1024;
    /// The most memory one compiled regex may take.
    pub const COMPILED_LIMIT: usize = 1 << 20;

    /// A trigger listening for `regex` and doing nothing yet.
    pub fn new(regex: &str) -> Self {
        Self {
            regex: regex.to_owned(),
            name: None,
            foreground: None,
            background: None,
            notify: false,
            mark_tab: false,
            enabled: true,
        }
    }

    /// Whether it colours what it matches.
    pub fn highlights(&self) -> bool {
        self.foreground.is_some() || self.background.is_some()
    }

    /// Whether a matched line is news: a notification or a tab mark.
    pub fn reports(&self) -> bool {
        self.notify || self.mark_tab
    }

    /// The regex, which runs in time linear in the line it reads.
    pub fn compile(&self) -> Result<regex::Regex, InvalidTrigger> {
        let pattern = self.regex.as_str();
        if pattern.is_empty() {
            return Err(InvalidTrigger::Empty);
        }
        if pattern.len() > Self::MAX_REGEX_BYTES {
            return Err(InvalidTrigger::TooLong(pattern.len()));
        }
        let regex = regex::RegexBuilder::new(pattern)
            .size_limit(Self::COMPILED_LIMIT)
            .build()
            .map_err(|err| match err {
                regex::Error::CompiledTooBig(_) => InvalidTrigger::TooLarge,
                other => InvalidTrigger::Regex(other.to_string()),
            })?;
        // The regex crate parsed it already, so this parse succeeds too.
        let hir =
            regex_syntax::parse(pattern).map_err(|err| InvalidTrigger::Regex(err.to_string()))?;
        if hir.properties().minimum_len() == Some(0) {
            return Err(InvalidTrigger::MatchesEmpty);
        }
        Ok(regex)
    }

    /// Checks the regex and that the trigger does something.
    pub fn check(&self) -> Result<(), InvalidTrigger> {
        self.compile()?;
        if !self.highlights() && !self.reports() {
            return Err(InvalidTrigger::NoAction);
        }
        Ok(())
    }
}

/// Checks every trigger, naming the first one that is wrong.
pub fn check_triggers(triggers: &[TriggerConfig]) -> Result<(), String> {
    if triggers.len() > TriggerConfig::MAX_TRIGGERS {
        return Err(format!(
            "triggers: at most {} are allowed, got {}",
            TriggerConfig::MAX_TRIGGERS,
            triggers.len()
        ));
    }
    for (index, trigger) in triggers.iter().enumerate() {
        trigger
            .check()
            .map_err(|err| format!("triggers[{index}]: {err}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coloured(regex: &str) -> TriggerConfig {
        TriggerConfig {
            foreground: Some("red".parse().unwrap()),
            ..TriggerConfig::new(regex)
        }
    }

    #[test]
    fn a_trigger_does_something_with_what_its_regex_matches() {
        assert_eq!(coloured("error").check(), Ok(()));
        let notify = TriggerConfig {
            notify: true,
            ..TriggerConfig::new("(?i)build failed")
        };
        assert_eq!(notify.check(), Ok(()));
        assert!(notify.reports() && !notify.highlights());
        assert_eq!(
            TriggerConfig::new("error").check(),
            Err(InvalidTrigger::NoAction)
        );
    }

    #[test]
    fn a_regex_that_does_not_parse_is_explained() {
        let err = coloured("warn(ing").check().unwrap_err();
        assert!(matches!(err, InvalidTrigger::Regex(_)), "{err:?}");
        assert!(err.to_string().contains("not valid"), "{err}");
    }

    #[test]
    fn a_regex_must_need_at_least_one_character() {
        assert_eq!(coloured("").check(), Err(InvalidTrigger::Empty));
        for empty in ["a*", r"\b", "(?m)^$", "x?|y", "(?:)"] {
            assert_eq!(
                coloured(empty).check(),
                Err(InvalidTrigger::MatchesEmpty),
                "{empty}"
            );
        }
        assert_eq!(coloured(r"\berror\b").check(), Ok(()));
    }

    #[test]
    fn regexes_are_limited_in_length_and_compiled_size() {
        let long = "a".repeat(TriggerConfig::MAX_REGEX_BYTES + 1);
        assert_eq!(
            coloured(&long).check(),
            Err(InvalidTrigger::TooLong(TriggerConfig::MAX_REGEX_BYTES + 1))
        );
        assert_eq!(
            coloured(r"\w{200}\w{200}\w{200}").check(),
            Err(InvalidTrigger::TooLarge)
        );
    }

    #[test]
    fn there_are_at_most_sixty_four_and_the_wrong_one_is_named() {
        let many = vec![coloured("x"); TriggerConfig::MAX_TRIGGERS];
        assert_eq!(check_triggers(&many), Ok(()));
        let more = vec![coloured("x"); TriggerConfig::MAX_TRIGGERS + 1];
        let err = check_triggers(&more).unwrap_err();
        assert!(err.contains("at most 64"), "{err}");
        let err = check_triggers(&[coloured("x"), TriggerConfig::new("y")]).unwrap_err();
        assert!(err.starts_with("triggers[1]: does nothing"), "{err}");
    }
}
