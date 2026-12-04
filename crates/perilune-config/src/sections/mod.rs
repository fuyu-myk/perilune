use std::collections::BTreeMap;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::units::Millis;

mod fetch;
mod prompt;
mod quick;
mod remote;
mod triggers;

pub use fetch::*;
pub use prompt::*;
pub use quick::*;
pub use remote::*;
pub use triggers::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct AppConfig {
    /// Characters the font lacks are drawn from system fallback fonts.
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    /// Joins `->`, `!=` and the like into one glyph when the font has ligatures, as Fira
    /// Code and JetBrains Mono do.
    pub ligatures: bool,
    /// Space between the window edge and the terminal grid, in points.
    pub padding: u16,
    /// How much the theme background covers the window, from 0.1 to 1.
    pub opacity: f32,
    /// A blurred, translucent backdrop behind the window on macOS. Lower `opacity` to let
    /// it show through.
    pub glass: bool,
    /// How clear the glass is, from 0 (fully frosted) to 1 (no frosting left).
    pub glass_transparency: f32,
    pub tab_bar: TabBarPosition,
    pub cursor: CursorConfig,
    pub option_as_alt: OptionAsAlt,
    pub close: CloseBehavior,
    pub copy_on_select: bool,
    /// On macOS, while a Perilune window is in front, other apps cannot read what is typed.
    pub secure_keyboard_entry: bool,
    pub notifications: NotificationConfig,
    /// Once a day, asks GitHub for the latest release and says when a newer one is out.
    pub check_for_updates: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            font_family: "Menlo".into(),
            font_size: 13.0,
            line_height: 1.2,
            ligatures: false,
            padding: 8,
            opacity: 1.0,
            glass: false,
            glass_transparency: 0.0,
            tab_bar: TabBarPosition::Top,
            cursor: CursorConfig::default(),
            option_as_alt: OptionAsAlt::Left,
            close: CloseBehavior::Detach,
            copy_on_select: false,
            secure_keyboard_entry: false,
            notifications: NotificationConfig::default(),
            check_for_updates: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TabBarPosition {
    Top,
    Bottom,
    /// Shown only while a window has more than one tab.
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct CursorConfig {
    pub shape: CursorShape,
    pub blink: bool,
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self {
            shape: CursorShape::Block,
            blink: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OptionAsAlt {
    None,
    Left,
    Right,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CloseBehavior {
    /// Closing a pane, tab or window detaches; the session keeps running.
    Detach,
    /// Closing ends the session, asking first if a job is running.
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct NotificationConfig {
    pub enabled: bool,
    /// Commands that run at least this long notify when they finish out of sight.
    pub min_duration: Millis,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            min_duration: Millis(10_000),
        }
    }
}

/// AI agents: coding assistants that run as terminal programs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct AgentsConfig {
    /// Program names that count as agents, matched against the running program and, for
    /// agents run by node or python, the script it runs.
    pub programs: Vec<String>,
    /// Notify when an agent asks for input while its session is detached.
    pub notify_needs_input: bool,
    /// Notify when an agent exits while its session is detached.
    pub notify_finished: bool,
    /// How long finished agents stay listed, at most a week.
    pub history_hours: u32,
    /// Subagents are listed under their agent while they have been active this lately, in
    /// minutes; 0 lists none. At most a week.
    pub subagent_minutes: u32,
}

/// Programs that run agents written as scripts, whose own name says nothing.
const INTERPRETERS: &[&str] = &["node", "bun", "deno", "ruby"];

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl AgentsConfig {
    pub const MAX_HISTORY_HOURS: u32 = 7 * 24;
    pub const MAX_SUBAGENT_MINUTES: u32 = 7 * 24 * 60;

    /// Whether a process is an interpreter, whose arguments tell which agent it runs.
    pub fn needs_args(process: &str) -> bool {
        // macOS runs python scripts in a process named Python.
        let name = base_name(process).to_ascii_lowercase();
        INTERPRETERS.contains(&name.as_str()) || name.starts_with("python")
    }

    /// The agent a process is, by the names it goes by: its process name, the program it
    /// was started as and, for an interpreter, the script it runs.
    pub fn program_of(&self, process: &str, args: &[String]) -> Option<&str> {
        let mut names = vec![base_name(process)];
        names.extend(args.first().map(|first| base_name(first)));
        if names.iter().any(|name| Self::needs_args(name))
            && let Some(script) = args.iter().skip(1).find(|arg| !arg.starts_with('-'))
        {
            names.push(base_name(script).split('.').next().unwrap_or_default());
        }
        // Exact, since desktop apps share their command's name in another case: the
        // Claude app is not the claude command.
        self.programs
            .iter()
            .find(|program| names.contains(&program.as_str()))
            .map(String::as_str)
    }
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            programs: [
                "claude",
                "codex",
                "gemini",
                "aider",
                "opencode",
                "cursor-agent",
                "amp",
                "goose",
                "qwen",
                "crush",
                "copilot",
                "droid",
            ]
            .map(str::to_owned)
            .to_vec(),
            notify_needs_input: true,
            notify_finished: true,
            history_hours: 24,
            subagent_minutes: 30,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ThemeConfig {
    pub mode: ThemeMode,
    pub dark: String,
    pub light: String,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            mode: ThemeMode::System,
            dark: "perilune-dark".into(),
            light: "perilune-light".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SessionConfig {
    /// Shell to start; a name looked up on PATH or an absolute path. Empty picks fish, then $SHELL.
    pub shell: String,
    pub shell_args: Vec<String>,
    pub login: bool,
    pub scrollback: usize,
    /// Replay scrollback into the app's own history when reattaching.
    pub replay_scrollback: bool,
    pub detach_key: String,
    /// End detached sessions after this long; 0ms never does.
    pub detached_timeout: Millis,
    /// Where new tabs and splits start.
    pub start_in: StartIn,
}

/// Where a new tab or split starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StartIn {
    /// The home folder.
    Home,
    /// The folder of the pane that was focused.
    Current,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            shell: String::new(),
            shell_args: Vec::new(),
            login: true,
            scrollback: 10_000,
            replay_scrollback: true,
            detach_key: "ctrl-\\".into(),
            detached_timeout: Millis(0),
            start_in: StartIn::Home,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct HistoryConfig {
    pub enabled: bool,
    pub filter_secrets: bool,
    /// Extra regular expressions; matching commands are never saved.
    pub ignore_patterns: Vec<String>,
    pub max_entries: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            filter_secrets: true,
            ignore_patterns: Vec::new(),
            max_entries: 100_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RuleLevel {
    Off,
    Warn,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SafetyConfig {
    pub enabled: bool,
    /// Offer to move `rm` targets to the system trash instead of deleting them.
    pub trash: bool,
    /// `rm` without `-r` asks only when it removes at least this many files.
    pub rm_file_threshold: usize,
    pub rules: SafetyRules,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            trash: false,
            rm_file_threshold: 10,
            rules: SafetyRules::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SafetyRules {
    pub rm: RuleLevel,
    pub mv: RuleLevel,
    pub cp: RuleLevel,
    pub chmod: RuleLevel,
    pub chown: RuleLevel,
    pub dd: RuleLevel,
    pub mkfs: RuleLevel,
    pub find_delete: RuleLevel,
    pub truncate: RuleLevel,
    pub git_reset_hard: RuleLevel,
    pub git_clean: RuleLevel,
    pub git_force_push: RuleLevel,
    pub pipe_to_shell: RuleLevel,
    pub redirect_overwrite: RuleLevel,
}

impl Default for SafetyRules {
    fn default() -> Self {
        use RuleLevel::*;
        Self {
            rm: Confirm,
            mv: Confirm,
            cp: Confirm,
            chmod: Confirm,
            chown: Confirm,
            dd: Confirm,
            mkfs: Confirm,
            find_delete: Confirm,
            truncate: Confirm,
            git_reset_hard: Confirm,
            git_clean: Confirm,
            git_force_push: Confirm,
            pipe_to_shell: Confirm,
            redirect_overwrite: Warn,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct PasteConfig {
    /// Ask before pasting text that spans several lines.
    pub confirm_multiline: bool,
    /// Ask before pasting text with control, zero-width or bidirectional characters.
    pub confirm_hidden_characters: bool,
}

impl Default for PasteConfig {
    fn default() -> Self {
        Self {
            confirm_multiline: true,
            confirm_hidden_characters: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardAccess {
    /// Ask once per session.
    Ask,
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ClipboardConfig {
    /// What to do when a program writes to the clipboard with OSC 52.
    pub osc52: ClipboardAccess,
    /// What to do when a program reads the clipboard with OSC 52. A read not allowed is
    /// answered as an empty clipboard, so the program does not wait.
    pub osc52_read: ClipboardAccess,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            osc52: ClipboardAccess::Ask,
            osc52_read: ClipboardAccess::Ask,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct TrustConfig {
    /// Repositories under these directories get full git status without `peri trust allow`.
    /// Project settings files still need an explicit allow.
    pub trusted_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct PluginSettings {
    pub enabled: bool,
    /// Values handed to the plugin; it cannot read anything else from config.
    pub settings: BTreeMap<String, String>,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            settings: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginsConfig {
    /// Instructions a plugin may run per call before it is stopped.
    pub fuel: u64,
    pub memory_mb: u32,
    pub timeout: Millis,
    /// Per-plugin tables, keyed by plugin name.
    #[serde(flatten)]
    pub plugins: BTreeMap<String, PluginSettings>,
}

impl Default for PluginsConfig {
    fn default() -> Self {
        Self {
            fuel: 50_000_000,
            memory_mb: 64,
            timeout: Millis(200),
            plugins: BTreeMap::new(),
        }
    }
}
