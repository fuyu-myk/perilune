//! A fastfetch-style summary of this machine beside configurable art, for `peri fetch`
//! and the settings preview.
//!
//! [`gather`] reads the machine, [`render`] lays it out as styled [`Line`]s, and
//! [`to_ansi`] turns those into terminal output.

pub mod art;
mod render;
pub mod system;

use perilune_config::FetchConfig;

pub use art::{Art, ArtIssue};
pub use render::{Line, Span, render, to_ansi};
pub use system::{Battery, Memory, SystemInfo, Title, gather};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchConfigError {
    /// The first problem in `fetch.art`.
    #[error("fetch.art: {0}")]
    Art(ArtIssue),
    /// A color that does not parse, or a gap that is too wide.
    #[error("{0}")]
    Setting(String),
}

/// Checks what the config crate cannot: that `fetch.art` passes [`art::check`]. Colors
/// and the gap are checked too, so a settings screen needs only this call.
pub fn validate_config(config: &FetchConfig) -> Result<(), FetchConfigError> {
    config.check().map_err(FetchConfigError::Setting)?;
    match art::check(&config.art) {
        Ok(_) => Ok(()),
        Err(issues) => issues
            .into_iter()
            .next()
            .map_or(Ok(()), |issue| Err(FetchConfigError::Art(issue))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_settings_pass() {
        assert_eq!(validate_config(&FetchConfig::default()), Ok(()));
        let custom = FetchConfig {
            art: " /\\\n/__\\".into(),
            art_colors: vec!["#89dceb".into(), "bright-magenta".into()],
            key_color: "yellow".into(),
            ..FetchConfig::default()
        };
        assert_eq!(validate_config(&custom), Ok(()));
    }

    #[test]
    fn the_first_art_problem_is_reported_with_its_position() {
        let config = FetchConfig {
            art: "ok\nalso ok\nmoon \u{202e}rise\tx".into(),
            ..FetchConfig::default()
        };
        let err = validate_config(&config).unwrap_err();
        assert_eq!(
            err.to_string(),
            "fetch.art: line 3, column 6: U+202E changes text direction"
        );
        assert!(matches!(
            err,
            FetchConfigError::Art(ArtIssue {
                line: 3,
                column: 6,
                ..
            })
        ));
    }

    #[test]
    fn bad_colors_are_reported_before_the_art() {
        let config = FetchConfig {
            art: "\x07".into(),
            key_color: "chartreuse".into(),
            ..FetchConfig::default()
        };
        let err = validate_config(&config).unwrap_err();
        assert!(matches!(err, FetchConfigError::Setting(_)));
        assert!(err.to_string().starts_with("fetch.key_color: "), "{err}");
    }
}
