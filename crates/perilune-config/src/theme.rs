use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::{AnsiColor, ColorRef, Rgb, Style};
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

/// Colour `index` of the 256 a program can ask for: the theme's 16 in `ansi`, then xterm's
/// 6x6x6 cube and 24 greys.
pub fn indexed_color(ansi: &[Rgb; 16], index: u8) -> Rgb {
    let index = usize::from(index);
    let level = |value: usize| {
        if value == 0 {
            0
        } else {
            (55 + value * 40) as u8
        }
    };
    match index {
        0..16 => ansi[index],
        16..232 => {
            let cube = index - 16;
            Rgb(level(cube / 36), level((cube / 6) % 6), level(cube % 6))
        }
        _ => {
            let grey = (8 + (index - 232) * 10) as u8;
            Rgb(grey, grey, grey)
        }
    }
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
    /// A segment's block when blocks are on. One without a background takes the
    /// segment's own color.
    pub host_block: Style,
    pub directory_block: Style,
    pub git_block: Style,
    pub trust_block: Style,
    pub status_block: Style,
    pub duration_block: Style,
    pub time_block: Style,
    pub jobs_block: Style,
    pub plugin_block: Style,
    /// Text on a block whose own style has no color: the theme's background unless set.
    pub block_text: Style,
    /// Toolchain versions, and their blocks.
    pub dotnet: Style,
    pub node: Style,
    pub rust: Style,
    pub python: Style,
    pub go: Style,
    pub java: Style,
    pub ruby: Style,
    pub php: Style,
    pub deno: Style,
    pub bun: Style,
    pub dotnet_block: Style,
    pub node_block: Style,
    pub rust_block: Style,
    pub python_block: Style,
    pub go_block: Style,
    pub java_block: Style,
    pub ruby_block: Style,
    pub php_block: Style,
    pub deno_block: Style,
    pub bun_block: Style,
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
            "host_block" => self.host_block,
            "directory_block" => self.directory_block,
            "git_block" => self.git_block,
            "trust_block" => self.trust_block,
            "status_block" => self.status_block,
            "duration_block" => self.duration_block,
            "time_block" => self.time_block,
            "jobs_block" => self.jobs_block,
            "plugin_block" => self.plugin_block,
            "block_text" => self.block_text,
            "dotnet" => self.dotnet,
            "node" => self.node,
            "rust" => self.rust,
            "python" => self.python,
            "go" => self.go,
            "java" => self.java,
            "ruby" => self.ruby,
            "php" => self.php,
            "deno" => self.deno,
            "bun" => self.bun,
            "dotnet_block" => self.dotnet_block,
            "node_block" => self.node_block,
            "rust_block" => self.rust_block,
            "python_block" => self.python_block,
            "go_block" => self.go_block,
            "java_block" => self.java_block,
            "ruby_block" => self.ruby_block,
            "php_block" => self.php_block,
            "deno_block" => self.deno_block,
            "bun_block" => self.bun_block,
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
            host_block: Style::plain(),
            directory_block: Style::plain(),
            git_block: Style::plain(),
            trust_block: Style::plain(),
            status_block: Style::plain(),
            duration_block: Style::plain(),
            // The clock's own color is muted, too dark to hold text.
            time_block: Style {
                background: Some(ColorRef::Ansi(AnsiColor(BLUE))),
                ..Style::plain()
            },
            jobs_block: Style::plain(),
            plugin_block: Style::plain(),
            block_text: Style::plain(),
            dotnet: Style::ansi(MAGENTA),
            node: Style::ansi(GREEN),
            rust: Style::ansi(RED),
            python: Style::ansi(YELLOW),
            go: Style::ansi(CYAN),
            java: Style::ansi(RED),
            ruby: Style::ansi(RED),
            php: Style::ansi(BLUE),
            deno: Style::ansi(CYAN),
            bun: Style::ansi(YELLOW),
            dotnet_block: Style::plain(),
            node_block: Style::plain(),
            rust_block: Style::plain(),
            python_block: Style::plain(),
            go_block: Style::plain(),
            java_block: Style::plain(),
            ruby_block: Style::plain(),
            php_block: Style::plain(),
            deno_block: Style::plain(),
            bun_block: Style::plain(),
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
        let theme: Theme = parse_toml(source, Path::new(id)).expect("built-in themes are valid");
        Some(theme.completed())
    }

    /// Fills in what a theme may leave out because it follows from the palette.
    fn completed(mut self) -> Self {
        if self.roles.block_text.color.is_none() {
            self.roles.block_text.color = Some(ColorRef::Rgb(self.palette.background));
        }
        self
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
            Ok(text) => parse_toml(&text, &file).map(Theme::completed),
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
    fn the_256_colours_are_the_theme_s_16_then_xterm_s_cube_and_greys() {
        let ansi = Theme::default_dark().palette.ansi();
        assert_eq!(indexed_color(&ansi, 9), ansi[9]);
        let at = |index| indexed_color(&ansi, index);
        assert_eq!(
            [at(16), at(21), at(196), at(231)],
            [
                Rgb(0, 0, 0),
                Rgb(0, 0, 255),
                Rgb(255, 0, 0),
                Rgb(255, 255, 255)
            ]
        );
        assert_eq!([at(232), at(255)], [Rgb(8, 8, 8), Rgb(238, 238, 238)]);
    }

    #[test]
    fn every_builtin_theme_parses_with_the_right_variant() {
        for id in BUILTIN_THEMES {
            let theme = Theme::builtin(id).unwrap();
            let light = theme.palette.background.luminance() > 0.5;
            assert_eq!(light, theme.variant == Variant::Light, "{id}");
        }
    }

    #[test]
    fn block_text_is_the_background_unless_a_theme_says_otherwise() {
        for id in BUILTIN_THEMES {
            let theme = Theme::builtin(id).unwrap();
            assert_eq!(
                theme.roles.block_text.color,
                Some(ColorRef::Rgb(theme.palette.background)),
                "{id}"
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let mut custom = std::fs::read_to_string("themes/perilune-dark.toml").unwrap();
        custom.push_str("\n[roles]\nblock_text = \"bold white\"\n");
        std::fs::write(dir.path().join("mine.toml"), custom).unwrap();
        let theme = Theme::resolve("mine", dir.path()).unwrap();
        assert_eq!(theme.roles.block_text.to_string(), "bold white");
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
