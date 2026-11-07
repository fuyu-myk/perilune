use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::{Rgb, Style};
use crate::{ConfigError, parse_toml};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub name: String,
    pub variant: Variant,
    pub palette: Palette,
    #[serde(default)]
    pub roles: Roles,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub cursor_text: Rgb,
    pub selection_background: Rgb,
    pub selection_foreground: Option<Rgb>,
    pub black: Rgb,
    pub red: Rgb,
    pub green: Rgb,
    pub yellow: Rgb,
    pub blue: Rgb,
    pub magenta: Rgb,
    pub cyan: Rgb,
    pub white: Rgb,
    pub bright_black: Rgb,
    pub bright_red: Rgb,
    pub bright_green: Rgb,
    pub bright_yellow: Rgb,
    pub bright_blue: Rgb,
    pub bright_magenta: Rgb,
    pub bright_cyan: Rgb,
    pub bright_white: Rgb,
}

impl Palette {
    pub fn ansi(&self) -> [Rgb; 16] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
            self.bright_black,
            self.bright_red,
            self.bright_green,
            self.bright_yellow,
            self.bright_blue,
            self.bright_magenta,
            self.bright_cyan,
            self.bright_white,
        ]
    }
}

/// Semantic roles shared by the prompt, previews and the app chrome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Roles {
    pub path: Style,
    pub git_branch: Style,
    pub git_staged: Style,
    pub git_modified: Style,
    pub git_untracked: Style,
    pub git_conflict: Style,
    pub git_ahead_behind: Style,
    pub status_error: Style,
    pub status_success: Style,
    pub prompt_success: Style,
    pub prompt_error: Style,
    pub prompt_prefix: Style,
    pub duration: Style,
    pub time: Style,
    pub host: Style,
    pub root: Style,
    pub jobs: Style,
    pub trust_warning: Style,
    pub warning: Style,
    pub danger: Style,
    pub muted: Style,
    pub accent: Style,
}

impl Roles {
    /// A role by the name it has in theme files and config.toml.
    pub fn named(&self, name: &str) -> Option<Style> {
        Some(match name {
            "path" => self.path,
            "git_branch" => self.git_branch,
            "git_staged" => self.git_staged,
            "git_modified" => self.git_modified,
            "git_untracked" => self.git_untracked,
            "git_conflict" => self.git_conflict,
            "git_ahead_behind" => self.git_ahead_behind,
            "status_error" => self.status_error,
            "status_success" => self.status_success,
            "prompt_success" => self.prompt_success,
            "prompt_error" => self.prompt_error,
            "prompt_prefix" => self.prompt_prefix,
            "duration" => self.duration,
            "time" => self.time,
            "host" => self.host,
            "root" => self.root,
            "jobs" => self.jobs,
            "trust_warning" => self.trust_warning,
            "warning" => self.warning,
            "danger" => self.danger,
            "muted" => self.muted,
            "accent" => self.accent,
            _ => return None,
        })
    }
}

impl Default for Roles {
    fn default() -> Self {
        const RED: u8 = 1;
        const GREEN: u8 = 2;
        const YELLOW: u8 = 3;
        const BLUE: u8 = 4;
        const MAGENTA: u8 = 5;
        const CYAN: u8 = 6;
        const BRIGHT_BLACK: u8 = 8;
        Self {
            path: Style::ansi(CYAN).bold(),
            git_branch: Style::ansi(MAGENTA),
            git_staged: Style::ansi(GREEN),
            git_modified: Style::ansi(YELLOW),
            git_untracked: Style::ansi(BLUE),
            git_conflict: Style::ansi(RED).bold(),
            git_ahead_behind: Style::ansi(CYAN),
            status_error: Style::ansi(RED).bold(),
            status_success: Style::ansi(GREEN),
            prompt_success: Style::ansi(GREEN).bold(),
            prompt_error: Style::ansi(RED).bold(),
            prompt_prefix: Style::ansi(MAGENTA),
            duration: Style::ansi(YELLOW),
            time: Style::ansi(BRIGHT_BLACK),
            host: Style::ansi(YELLOW).bold(),
            root: Style::ansi(RED).bold(),
            jobs: Style::ansi(BLUE),
            trust_warning: Style::ansi(YELLOW).bold(),
            warning: Style::ansi(YELLOW),
            danger: Style::ansi(RED).bold(),
            muted: Style::ansi(BRIGHT_BLACK),
            accent: Style::ansi(BLUE),
        }
    }
}

macro_rules! builtin_themes {
    ($($id:literal),* $(,)?) => {
        /// Theme ids that ship with Perilune.
        pub const BUILTIN_THEMES: &[&str] = &[$($id),*];

        fn builtin_source(id: &str) -> Option<&'static str> {
            match id {
                $($id => Some(include_str!(concat!("../themes/", $id, ".toml"))),)*
                _ => None,
            }
        }
    };
}

builtin_themes!(
    "perilune-dark",
    "perilune-light",
    "catppuccin-mocha",
    "catppuccin-latte",
    "tokyo-night",
    "gruvbox-dark",
    "solarized-dark",
    "solarized-light",
);

impl Theme {
    pub fn builtin(id: &str) -> Option<Theme> {
        let source = builtin_source(id)?;
        Some(parse_toml(source, Path::new(id)).expect("built-in themes are valid"))
    }

    /// Looks the theme up in the user's themes directory first, then among the built-ins.
    pub fn resolve(id: &str, themes_dir: &Path) -> Result<Theme, ConfigError> {
        let valid_id = !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !valid_id {
            return Err(ConfigError::message(format!(
                "theme names use letters, digits, - and _ only; got {id:?}"
            )));
        }
        let file = themes_dir.join(format!("{id}.toml"));
        match std::fs::read_to_string(&file) {
            Ok(text) => parse_toml(&text, &file),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Theme::builtin(id)
                .ok_or_else(|| {
                    ConfigError::message(format!(
                        "no theme named {id:?}; built-in themes: {}",
                        BUILTIN_THEMES.join(", ")
                    ))
                }),
            Err(err) => Err(ConfigError::io(&file, err)),
        }
    }

    pub fn default_dark() -> Theme {
        Theme::builtin("perilune-dark").expect("perilune-dark is built in")
    }

    pub fn default_light() -> Theme {
        Theme::builtin("perilune-light").expect("perilune-light is built in")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_theme_parses_with_the_right_variant() {
        for id in BUILTIN_THEMES {
            let theme = Theme::builtin(id).unwrap();
            let light = theme.palette.background.luminance() > 0.5;
            assert_eq!(light, theme.variant == Variant::Light, "{id}");
        }
    }

    #[test]
    fn user_themes_shadow_builtins() {
        let dir = tempfile::tempdir().unwrap();
        let mut custom = std::fs::read_to_string("themes/perilune-dark.toml").unwrap();
        custom = custom.replace("name = \"Perilune Dark\"", "name = \"Mine\"");
        std::fs::write(dir.path().join("perilune-dark.toml"), custom).unwrap();
        assert_eq!(
            Theme::resolve("perilune-dark", dir.path()).unwrap().name,
            "Mine"
        );
        assert_eq!(
            Theme::resolve("tokyo-night", dir.path()).unwrap().name,
            "Tokyo Night"
        );
    }

    #[test]
    fn theme_names_cannot_escape_the_themes_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Theme::resolve("../config", dir.path()).is_err());
        assert!(Theme::resolve("missing", dir.path()).is_err());
    }
}
