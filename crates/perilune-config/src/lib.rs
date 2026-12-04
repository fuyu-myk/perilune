//! Configuration and file locations shared by every Perilune binary.
//!
//! Config is declarative TOML. Unknown fields are errors that point at the
//! exact line and column, and nothing in it is ever executed. Loading leaves out what this
//! version cannot read, such as a setting a newer Perilune added, and keeps the rest.

mod color;
mod install;
pub mod integration;
mod keys;
pub mod layouts;
mod lenient;
mod paths;
mod saved;
mod sections;
mod theme;
mod toolchain;
mod units;
#[cfg(feature = "watch")]
mod watch;

use std::fmt;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub use color::{AnsiColor, ColorRef, InvalidColor, InvalidStyle, Rgb, Style};
pub use install::{binaries_root, command_dir, hold_lease, install_binaries, prune_binaries};
pub use keys::{
    AppAction, Chord, InvalidChord, KeysConfig, Modifiers, ShellAction, default_app_bindings,
    default_shell_bindings,
};
use lenient::{Invalid, Step};
pub use lenient::{Loaded, Skipped};
pub use paths::{PathError, Paths, ensure_private_dir, verify_private_file};
pub use saved::{GroupColor, SavedGroup, SavedLayout, SavedNode, SavedWindow};
pub use sections::*;
pub use theme::{BUILTIN_THEMES, Palette, Roles, Theme, Variant, indexed_color};
pub use toolchain::ToolchainSegment;
pub use units::{InvalidDuration, Millis};
#[cfg(feature = "watch")]
pub use watch::ConfigWatcher;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub app: AppConfig,
    pub theme: ThemeConfig,
    pub prompt: PromptConfig,
    pub keys: KeysConfig,
    pub session: SessionConfig,
    pub history: HistoryConfig,
    pub safety: SafetyConfig,
    pub paste: PasteConfig,
    pub clipboard: ClipboardConfig,
    pub trust: TrustConfig,
    pub plugins: PluginsConfig,
    pub fetch: FetchConfig,
    pub agents: AgentsConfig,
    pub quick_terminal: QuickTerminalConfig,
    /// Regexes matched against program output, written as `[[triggers]]` tables.
    pub triggers: Vec<TriggerConfig>,
    pub remote: RemoteConfig,
}

impl Config {
    /// Reads the config file, or the defaults when there is none. A setting this version
    /// cannot read, such as one a newer Perilune added, is left out and the rest kept.
    pub fn load(paths: &Paths) -> Result<Config, ConfigError> {
        Self::load_reporting(paths).map(|loaded| loaded.config)
    }

    /// As [`Config::load`], saying what was left out.
    pub fn load_reporting(paths: &Paths) -> Result<Loaded, ConfigError> {
        match std::fs::read_to_string(&paths.config_file) {
            Ok(text) => Config::parse_reporting(&text, &paths.config_file),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Loaded {
                config: Config::default(),
                skipped: Vec::new(),
            }),
            Err(err) => Err(ConfigError::io(&paths.config_file, err)),
        }
    }

    /// Parses a config whole: anything this version cannot read is an error.
    pub fn parse(text: &str, origin: &Path) -> Result<Config, ConfigError> {
        let config: Config = parse_toml(text, origin)?;
        config
            .validate()
            .map_err(|invalid| invalid.error(text, origin))?;
        Ok(config)
    }

    /// Parses a config, leaving out what this version cannot read.
    pub fn parse_reporting(text: &str, origin: &Path) -> Result<Loaded, ConfigError> {
        lenient::parse_reporting(text, origin)
    }

    pub(crate) fn validate(&self) -> Result<(), Invalid> {
        let problem = |keys: &[&str], message: String| Err(Invalid::new(keys, message));
        if !(6.0..=72.0).contains(&self.app.font_size) {
            return problem(
                &["app", "font_size"],
                format!(
                    "app.font_size must be between 6 and 72, got {}",
                    self.app.font_size
                ),
            );
        }
        if !(0.8..=3.0).contains(&self.app.line_height) {
            return problem(
                &["app", "line_height"],
                format!(
                    "app.line_height must be between 0.8 and 3, got {}",
                    self.app.line_height
                ),
            );
        }
        if !(0.1..=1.0).contains(&self.app.opacity) {
            return problem(
                &["app", "opacity"],
                format!(
                    "app.opacity must be between 0.1 and 1, got {}",
                    self.app.opacity
                ),
            );
        }
        if !(0.0..=1.0).contains(&self.app.glass_transparency) {
            return problem(
                &["app", "glass_transparency"],
                format!(
                    "app.glass_transparency must be between 0 and 1, got {}",
                    self.app.glass_transparency
                ),
            );
        }
        if let Err(err) = self.session.detach_key.parse::<Chord>() {
            return problem(
                &["session", "detach_key"],
                format!("session.detach_key: {err}"),
            );
        }
        if self.agents.history_hours > AgentsConfig::MAX_HISTORY_HOURS {
            return problem(
                &["agents", "history_hours"],
                format!(
                    "agents.history_hours must be at most {}, got {}",
                    AgentsConfig::MAX_HISTORY_HOURS,
                    self.agents.history_hours
                ),
            );
        }
        if self.agents.subagent_minutes > AgentsConfig::MAX_SUBAGENT_MINUTES {
            return problem(
                &["agents", "subagent_minutes"],
                format!(
                    "agents.subagent_minutes must be at most {}, got {}",
                    AgentsConfig::MAX_SUBAGENT_MINUTES,
                    self.agents.subagent_minutes
                ),
            );
        }
        // The art itself is checked by perilune-fetch, which depends on this crate.
        if let Err(message) = self.fetch.check() {
            return problem(&["fetch"], message);
        }
        if let Err(message) = self.quick_terminal.check() {
            return problem(&["quick_terminal"], message);
        }
        if let Err(message) = check_triggers(&self.triggers) {
            let mut invalid = Invalid::new(&["triggers"], message);
            // The trigger to blame, unless there are too many of them.
            if self.triggers.len() <= TriggerConfig::MAX_TRIGGERS {
                let index = self
                    .triggers
                    .iter()
                    .position(|trigger| trigger.check().is_err());
                invalid.path.extend(index.map(Step::Index));
            }
            return Err(invalid);
        }
        if let Err(message) = self.remote.check() {
            return problem(&["remote"], message);
        }
        Ok(())
    }

    /// The theme for the given system appearance, honouring `theme.mode`.
    pub fn theme_for(&self, system: Variant, paths: &Paths) -> Result<Theme, ConfigError> {
        let variant = match self.theme.mode {
            ThemeMode::System => system,
            ThemeMode::Dark => Variant::Dark,
            ThemeMode::Light => Variant::Light,
        };
        let id = match variant {
            Variant::Dark => &self.theme.dark,
            Variant::Light => &self.theme.light,
        };
        Theme::resolve(id, &paths.themes_dir())
    }

    pub fn json_schema() -> String {
        let schema = schemars::schema_for!(Config);
        serde_json::to_string_pretty(&schema).expect("schemas serialize")
    }

    pub fn theme_json_schema() -> String {
        let schema = schemars::schema_for!(Theme);
        serde_json::to_string_pretty(&schema).expect("schemas serialize")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub origin: Option<PathBuf>,
    pub line: Option<(usize, usize)>,
    pub message: String,
}

impl ConfigError {
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            origin: None,
            line: None,
            message: message.into(),
        }
    }

    fn io(path: &Path, err: std::io::Error) -> Self {
        Self {
            origin: Some(path.to_path_buf()),
            line: None,
            message: err.to_string(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(origin) = &self.origin {
            write!(f, "{}", origin.display())?;
            if let Some((line, column)) = self.line {
                write!(f, ":{line}:{column}")?;
            }
            f.write_str(": ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

pub(crate) fn parse_toml<T: DeserializeOwned>(text: &str, origin: &Path) -> Result<T, ConfigError> {
    toml::from_str(text).map_err(|err| ConfigError {
        origin: Some(origin.to_path_buf()),
        line: err.span().map(|span| line_and_column(text, span.start)),
        message: err.message().trim().to_owned(),
    })
}

pub(crate) fn line_and_column(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |last| last.chars().count())
        + 1;
    (line, column)
}

#[cfg(test)]
mod tests {
    #[test]
    fn prompt_colors_override_theme_roles_and_reject_unknown_ones() {
        let config = Config::parse(
            "[prompt.colors]\npath = \"bold #89b4fa\"\n",
            Path::new("config.toml"),
        )
        .unwrap();
        let roles = config.prompt.colors.apply(&Roles::default());
        assert_eq!(roles.path.to_string(), "bold #89b4fa");
        assert_eq!(roles.time, Roles::default().time);
        let blocks = Config::parse(
            "[prompt]\nblocks = \"powerline\"\n[prompt.colors]\ngit_block = \"black on #ffeb3b\"\n",
            Path::new("config.toml"),
        )
        .unwrap();
        assert_eq!(blocks.prompt.blocks, PromptBlocks::Powerline);
        assert_eq!(Config::default().prompt.blocks, PromptBlocks::Off);
        let roles = blocks.prompt.colors.apply(&Roles::default());
        assert_eq!(roles.git_block.to_string(), "black on #ffeb3b");
        let tools = Config::parse(
            "[prompt.rust]\nsymbol = \"R \"\n[prompt.colors]\nnode = \"bold green\"\nnode_block = \"on #303030\"\n",
            Path::new("config.toml"),
        )
        .unwrap();
        assert_eq!(tools.prompt.rust.symbol, "R ");
        assert_eq!(tools.prompt.dotnet.symbol, ".NET ");
        let roles = tools.prompt.colors.apply(&Roles::default());
        assert_eq!(roles.node.to_string(), "bold green");
        assert_eq!(roles.node_block.to_string(), "on #303030");
        assert_eq!(Roles::default().named("go"), Some(Roles::default().go));
        let unknown = Config::parse(
            "[prompt.colors]\nnope = \"red\"\n",
            Path::new("config.toml"),
        );
        assert!(unknown.unwrap_err().to_string().contains("nope"));
    }

    use super::*;

    fn parse(text: &str) -> Result<Config, ConfigError> {
        Config::parse(text, Path::new("config.toml"))
    }

    #[test]
    fn empty_config_is_the_default() {
        assert_eq!(parse("").unwrap(), Config::default());
    }

    #[test]
    fn updates_are_checked_until_turned_off() {
        assert!(Config::default().app.check_for_updates);
        let config = parse("[app]\ncheck_for_updates = false\n").expect("parses");
        assert!(!config.app.check_for_updates);
    }

    #[test]
    fn secure_keyboard_entry_is_off_until_asked_for() {
        assert!(!Config::default().app.secure_keyboard_entry);
        let config = parse("[app]\nsecure_keyboard_entry = true\n").expect("parses");
        assert!(config.app.secure_keyboard_entry);
    }

    #[test]
    fn new_tabs_start_at_home_unless_told_to_follow_the_pane() {
        assert_eq!(Config::default().session.start_in, StartIn::Home);
        let config = parse("[session]\nstart_in = \"current\"\n").expect("parses");
        assert_eq!(config.session.start_in, StartIn::Current);
        assert!(parse("[session]\nstart_in = \"desktop\"\n").is_err());
    }

    #[test]
    fn sections_override_defaults() {
        let config = parse(
            r#"
            [app]
            font_size = 15
            close = "end"

            [prompt]
            layout = "single-line"

            [prompt.git]
            show_counts = false

            [keys]
            tab_accepts_suggestion = false

            [keys.app]
            "cmd-e" = "split-right"

            [safety.rules]
            rm = "warn"

            [plugins]
            fuel = 1000

            [plugins.project]
            settings = { show_version = "yes" }
            "#,
        )
        .unwrap();
        assert_eq!(config.app.font_size, 15.0);
        assert_eq!(config.app.close, CloseBehavior::End);
        assert_eq!(config.prompt.layout, PromptLayout::SingleLine);
        assert!(!config.prompt.git.show_counts);
        assert!(!config.keys.tab_accepts_suggestion);
        assert!(Config::default().keys.tab_accepts_suggestion);
        assert_eq!(config.safety.rules.rm, RuleLevel::Warn);
        assert_eq!(config.plugins.fuel, 1000);
        assert_eq!(
            config.plugins.plugins["project"].settings["show_version"],
            "yes"
        );
    }

    #[test]
    fn unknown_fields_point_at_their_line() {
        let err = parse("[app]\nfont_size = 13\nfonts = 2\n").unwrap_err();
        assert_eq!(err.line, Some((3, 1)));
        assert!(
            err.message.contains("unknown field `fonts`"),
            "{}",
            err.message
        );
        assert!(err.to_string().starts_with("config.toml:3:1: "));
    }

    #[test]
    fn invalid_values_are_explained() {
        assert!(
            parse("[app]\nfont_size = 400\n")
                .unwrap_err()
                .message
                .contains("font_size")
        );
        assert!(parse("[app.cursor]\nshape = \"triangle\"\n").is_err());
        assert!(parse("[keys.app]\n\"hyper-x\" = \"new-tab\"\n").is_err());
        assert!(parse("[prompt.duration]\nmin = \"soon\"\n").is_err());
        assert!(
            parse("[app]\nglass_transparency = 1.5\n")
                .unwrap_err()
                .message
                .contains("glass_transparency")
        );
    }

    #[test]
    fn fetch_colors_are_set_per_part_and_checked() {
        let config = parse("[fetch.colors]\nhostname = \"#cba6f7\"\nos = \"blue\"\n").unwrap();
        assert_eq!(config.fetch.colors.get("hostname"), Some("#cba6f7"));
        assert_eq!(config.fetch.colors.get("os"), Some("blue"));
        assert_eq!(config.fetch.colors.get("cpu"), None);
        assert!(parse("[fetch.colors]\nwallpaper = \"red\"\n").is_err());
        let bad = parse("[fetch.colors]\nhostname = \"glow\"\n").unwrap_err();
        assert!(
            bad.message.contains("fetch.colors.hostname"),
            "{}",
            bad.message
        );
    }

    #[test]
    fn agents_have_a_starting_list_and_a_bounded_history() {
        let agents = Config::default().agents;
        assert!(agents.programs.iter().any(|program| program == "claude"));
        assert!(agents.notify_needs_input && agents.notify_finished);
        assert_eq!(agents.history_hours, 24);
        assert_eq!(agents.subagent_minutes, 30);
        let few = parse("[agents]\nsubagent_minutes = 0\n").unwrap();
        assert_eq!(few.agents.subagent_minutes, 0);
        let many = parse("[agents]\nsubagent_minutes = 20000\n").unwrap_err();
        assert!(
            many.message.contains("agents.subagent_minutes"),
            "{}",
            many.message
        );
        let own = parse("[agents]\nprograms = [\"my-agent\"]\nhistory_hours = 6\n").unwrap();
        assert_eq!(own.agents.programs, ["my-agent"]);
        let long = parse("[agents]\nhistory_hours = 2000\n").unwrap_err();
        assert!(
            long.message.contains("agents.history_hours"),
            "{}",
            long.message
        );
    }

    #[test]
    fn agents_are_known_by_name_or_by_the_script_an_interpreter_runs() {
        let agents = AgentsConfig {
            programs: ["claude", "gemini", "aider"].map(str::to_owned).to_vec(),
            ..AgentsConfig::default()
        };
        let args = |list: &[&str]| list.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            agents.program_of("claude", &args(&["claude"])),
            Some("claude")
        );
        assert_eq!(
            agents.program_of("node", &args(&["node", "/opt/homebrew/bin/gemini", "-p"])),
            Some("gemini")
        );
        assert_eq!(
            agents.program_of("python3.12", &args(&["python3.12", "-m", "/x/aider.py"])),
            Some("aider")
        );
        assert_eq!(agents.program_of("vim", &args(&["vim", "claude"])), None);
        assert_eq!(
            agents.program_of("Claude", &args(&["/Applications/Claude.app"])),
            None
        );
        assert_eq!(
            agents.program_of("node", &args(&["node", "server.js"])),
            None
        );
        assert!(AgentsConfig::needs_args("/usr/local/bin/node"));
        assert_eq!(
            agents.program_of("Python", &args(&["/usr/bin/python3", "/opt/bin/aider"])),
            Some("aider")
        );
        assert!(!AgentsConfig::needs_args("claude"));
    }

    #[test]
    fn glass_starts_fully_frosted() {
        assert_eq!(Config::default().app.glass_transparency, 0.0);
        let clearer = parse("[app]\nglass = true\nglass_transparency = 0.4\n").unwrap();
        assert_eq!(clearer.app.glass_transparency, 0.4);
    }

    #[test]
    fn theme_follows_mode_and_system_appearance() {
        let paths =
            Paths::from_lookup(|key| (key == "HOME").then(|| "/nonexistent".into())).unwrap();
        let config = Config::default();
        assert_eq!(
            config.theme_for(Variant::Light, &paths).unwrap().variant,
            Variant::Light
        );
        let forced = parse("[theme]\nmode = \"dark\"\ndark = \"tokyo-night\"\n").unwrap();
        assert_eq!(
            forced.theme_for(Variant::Light, &paths).unwrap().name,
            "Tokyo Night"
        );
    }

    #[test]
    fn json_schema_lists_every_section() {
        let schema = Config::json_schema();
        for section in [
            "app",
            "theme",
            "prompt",
            "keys",
            "session",
            "history",
            "safety",
            "paste",
            "clipboard",
            "trust",
            "plugins",
            "fetch",
            "quick_terminal",
            "triggers",
        ] {
            assert!(schema.contains(&format!("\"{section}\"")), "{section}");
        }
    }

    #[test]
    fn fetch_settings_parse() {
        let config = parse(concat!(
            "[fetch]\n",
            "on_new_session = true\n",
            "art = '''\n /\\\n/__\\\n'''\n",
            "art_colors = [\"#ff8800\", \"bright-blue\"]\n",
            "key_color = \"magenta\"\n",
            "fields = [\"title\", \"separator\", \"os\", \"memory\", \"colors\"]\n",
            "gap = 2\n",
        ))
        .unwrap();
        assert!(config.fetch.on_new_session);
        assert_eq!(config.fetch.art, " /\\\n/__\\\n");
        assert_eq!(config.fetch.art_colors, ["#ff8800", "bright-blue"]);
        assert_eq!(config.fetch.key_color, "magenta");
        assert_eq!(
            config.fetch.fields,
            [
                FetchField::Title,
                FetchField::Separator,
                FetchField::Os,
                FetchField::Memory,
                FetchField::Colors
            ]
        );
        assert_eq!(config.fetch.gap, 2);
    }

    #[test]
    fn fetch_defaults_list_every_field_and_stay_quiet() {
        let fetch = FetchConfig::default();
        assert!(!fetch.on_new_session);
        assert!(fetch.art.is_empty());
        assert_eq!(fetch.gap, 4);
        assert_eq!(fetch.fields.len(), 14);
        assert_eq!(fetch.fields.first(), Some(&FetchField::Title));
        assert_eq!(fetch.fields.last(), Some(&FetchField::Colors));
    }

    #[test]
    fn fetch_colors_and_fields_are_validated() {
        let err = parse("[fetch]\nart_colors = [\"blue\", \"#12345\"]\n").unwrap_err();
        assert!(
            err.message.starts_with("fetch.art_colors[1]: "),
            "{}",
            err.message
        );
        let err = parse("[fetch]\nkey_color = \"teal\"\n").unwrap_err();
        assert!(
            err.message.starts_with("fetch.key_color: "),
            "{}",
            err.message
        );
        assert!(parse("[fetch]\nkey_color = \"\"\n").is_ok());
        let err = parse("[fetch]\nfields = [\"os\", \"weather\"]\n").unwrap_err();
        assert_eq!(err.line, Some((2, 17)), "{err}");
        assert!(parse("[fetch]\nlogo = \"x\"\n").is_err());
        assert!(parse("[fetch]\ngap = 40\n").is_ok());
        assert_eq!(
            parse("[fetch]\ngap = 41\n").unwrap_err().message,
            "fetch.gap must be at most 40, got 41"
        );
    }

    #[test]
    fn the_quick_terminal_is_set_in_its_own_section_and_checked() {
        let config =
            parse("[quick_terminal]\nenabled = true\nhotkey = \"cmd-shift-t\"\nheight = 0.5\n")
                .unwrap();
        assert!(config.quick_terminal.enabled);
        assert_eq!(config.quick_terminal.hotkey.to_string(), "cmd-shift-t");
        assert_eq!(config.quick_terminal.height, 0.5);
        let bare = parse("[quick_terminal]\nhotkey = \"t\"\n").unwrap_err();
        assert!(
            bare.message.starts_with("quick_terminal.hotkey: "),
            "{bare}"
        );
        let tall = parse("[quick_terminal]\nheight = 2\n").unwrap_err();
        assert!(tall.message.starts_with("quick_terminal.height "), "{tall}");
        assert!(parse("[quick_terminal]\nhotkey = \"hyper-x\"\n").is_err());
        assert!(parse("[quick_terminal]\nwidth = 1\n").is_err());
    }

    #[test]
    fn triggers_are_listed_in_order_and_checked() {
        let config = parse(concat!(
            "[[triggers]]\n",
            "regex = \"(?i)error\"\n",
            "foreground = \"bright-red\"\n",
            "[[triggers]]\n",
            "name = \"Build\"\n",
            "regex = \"build (failed|passed)\"\n",
            "background = \"#303030\"\n",
            "notify = true\n",
            "mark_tab = true\n",
            "enabled = false\n",
        ))
        .unwrap();
        assert!(Config::default().triggers.is_empty());
        let [error, build] = config.triggers.as_slice() else {
            panic!("two triggers: {:?}", config.triggers);
        };
        assert_eq!(error.foreground, Some("bright-red".parse().unwrap()));
        assert!(error.enabled && !error.notify && !error.mark_tab && error.name.is_none());
        assert_eq!(build.name.as_deref(), Some("Build"));
        assert_eq!(build.background, Some(ColorRef::Rgb(Rgb(0x30, 0x30, 0x30))));
        assert!(build.notify && build.mark_tab && !build.enabled);
        let text = toml::to_string(&config).unwrap();
        assert_eq!(parse(&text).unwrap(), config);
    }

    #[test]
    fn a_wrong_trigger_is_named_by_its_place() {
        let bad = parse(concat!(
            "[[triggers]]\nregex = \"ok\"\nnotify = true\n",
            "[[triggers]]\nregex = \"a*\"\nmark_tab = true\n",
        ))
        .unwrap_err();
        assert!(
            bad.message
                .starts_with("triggers[1]: regex can match empty"),
            "{bad}"
        );
        let idle = parse("[[triggers]]\nregex = \"ok\"\n").unwrap_err();
        assert!(
            idle.message.starts_with("triggers[0]: does nothing"),
            "{idle}"
        );
        let colour = parse("[[triggers]]\nregex = \"ok\"\nforeground = \"glow\"\n").unwrap_err();
        assert_eq!(colour.line, Some((3, 14)), "{colour}");
        assert!(
            parse("[[triggers]]\nnotify = true\n").is_err(),
            "the regex is needed"
        );
        assert!(parse("[[triggers]]\nregex = \"x\"\nsound = true\n").is_err());
    }

    #[test]
    fn default_config_round_trips_through_toml() {
        let text = toml::to_string(&Config::default()).unwrap();
        assert_eq!(parse(&text).unwrap(), Config::default());
    }
}
