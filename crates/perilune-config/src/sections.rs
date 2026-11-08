use std::collections::BTreeMap;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::color::ColorRef;
use crate::toolchain::ToolchainSegment;
use crate::units::Millis;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct AppConfig {
    /// Characters the font lacks are drawn from system fallback fonts.
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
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
    pub notifications: NotificationConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            font_family: "Menlo".into(),
            font_size: 13.0,
            line_height: 1.2,
            padding: 8,
            opacity: 1.0,
            glass: false,
            glass_transparency: 0.0,
            tab_bar: TabBarPosition::Top,
            cursor: CursorConfig::default(),
            option_as_alt: OptionAsAlt::Left,
            close: CloseBehavior::Detach,
            copy_on_select: false,
            notifications: NotificationConfig::default(),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PromptLayout {
    TwoLine,
    SingleLine,
}

/// Segments drawn as colored blocks, and the shape where one block meets the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PromptBlocks {
    #[default]
    Off,
    /// Arrows.
    Powerline,
    /// Rounded ends.
    Round,
    /// Slanted edges.
    Slant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct PromptConfig {
    pub layout: PromptLayout,
    /// Draws segments that sit side by side as colored blocks, joined by `powerline`
    /// arrows, `round` ends or `slant` edges. Each block's colors are its `_block` role
    /// under [prompt.colors], such as `git_block = "black on #ffeb3b"`.
    pub blocks: PromptBlocks,
    /// Segments on the left, written as `$name`. Plugin segments are `$plugin.segment`,
    /// for example `$project-info.project`.
    pub format: String,
    /// Segments aligned to the right edge of the info line.
    pub right_format: String,
    /// The prompt character after a command succeeds.
    pub character: String,
    /// The prompt character after a command fails.
    pub error_character: String,
    /// Shown before the prompt character either way, such as a mascot.
    pub character_prefix: String,
    /// Show the last command's status between the design and the prompt character.
    pub character_status: bool,
    /// Collapse finished prompts in scrollback to `transient_format`.
    pub transient: bool,
    pub transient_format: String,
    pub directory: DirectorySegment,
    pub git: GitSegment,
    pub status: StatusSegment,
    pub duration: DurationSegment,
    pub time: TimeSegment,
    pub host: HostSegment,
    pub trust: TrustSegment,
    pub jobs: JobsSegment,
    pub dotnet: ToolchainSegment,
    pub node: ToolchainSegment,
    pub rust: ToolchainSegment,
    pub python: ToolchainSegment,
    pub go: ToolchainSegment,
    /// Styles that replace the theme's for parts of the prompt, such as `path = "bold #89b4fa"`.
    pub colors: PromptColors,
}

macro_rules! prompt_colors {
    ($($role:ident),* $(,)?) => {
        /// Prompt styles from config.toml; each one set replaces the theme's role of the
        /// same name.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields, default)]
        pub struct PromptColors {
            $(pub $role: Option<crate::Style>,)*
        }

        impl PromptColors {
            /// Role names, as they appear in config.toml and theme files.
            pub const ROLES: &[&str] = &[$(stringify!($role)),*];

            pub fn get(&self, role: &str) -> Option<crate::Style> {
                match role {
                    $(stringify!($role) => self.$role,)*
                    _ => None,
                }
            }

            /// The theme's roles with these styles laid over them.
            pub fn apply(&self, roles: &crate::Roles) -> crate::Roles {
                let mut roles = roles.clone();
                $(if let Some(style) = self.$role {
                    roles.$role = style;
                })*
                roles
            }
        }
    };
}

prompt_colors!(
    path,
    git_branch,
    git_staged,
    git_modified,
    git_untracked,
    git_conflict,
    git_ahead_behind,
    status_error,
    status_success,
    prompt_success,
    prompt_error,
    prompt_prefix,
    duration,
    time,
    host,
    root,
    jobs,
    trust_warning,
    host_block,
    directory_block,
    git_block,
    trust_block,
    status_block,
    duration_block,
    time_block,
    jobs_block,
    plugin_block,
    block_text,
    dotnet,
    node,
    rust,
    python,
    go,
    dotnet_block,
    node_block,
    rust_block,
    python_block,
    go_block,
);

impl Default for PromptConfig {
    fn default() -> Self {
        Self {
            layout: PromptLayout::TwoLine,
            blocks: PromptBlocks::Off,
            format: "$host$directory$git$trust$status".into(),
            right_format: "$duration$time".into(),
            character: "❯".into(),
            error_character: "❯".into(),
            character_prefix: String::new(),
            character_status: false,
            transient: true,
            transient_format: "❯".into(),
            directory: DirectorySegment::default(),
            git: GitSegment::default(),
            status: StatusSegment::default(),
            duration: DurationSegment::default(),
            time: TimeSegment::default(),
            host: HostSegment::default(),
            trust: TrustSegment::default(),
            jobs: JobsSegment::default(),
            dotnet: ToolchainSegment::named(".NET "),
            node: ToolchainSegment::named("node "),
            rust: ToolchainSegment::named("rust "),
            python: ToolchainSegment::named("py "),
            go: ToolchainSegment::named("go "),
            colors: PromptColors::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct DirectorySegment {
    /// Shown before the path, such as a folder icon.
    pub symbol: String,
    /// Keep at most this many trailing path components; 0 keeps the whole path.
    pub truncate: usize,
    /// Show the repository root name in place of the leading path inside git repositories.
    pub repo_relative: bool,
    pub home_symbol: String,
    pub read_only_symbol: String,
}

impl Default for DirectorySegment {
    fn default() -> Self {
        Self {
            symbol: String::new(),
            truncate: 4,
            repo_relative: false,
            home_symbol: "~".into(),
            read_only_symbol: " ro".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct GitSegment {
    pub symbol: String,
    /// Staged, modified and untracked counts; only computed in trusted repositories.
    pub show_counts: bool,
    pub show_ahead_behind: bool,
    pub timeout: Millis,
    pub staged_symbol: String,
    pub modified_symbol: String,
    pub untracked_symbol: String,
    pub conflict_symbol: String,
    pub ahead_symbol: String,
    pub behind_symbol: String,
}

impl Default for GitSegment {
    fn default() -> Self {
        Self {
            symbol: String::new(),
            show_counts: true,
            show_ahead_behind: true,
            timeout: Millis(800),
            staged_symbol: "+".into(),
            modified_symbol: "!".into(),
            untracked_symbol: "?".into(),
            conflict_symbol: "=".into(),
            ahead_symbol: "⇡".into(),
            behind_symbol: "⇣".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct StatusSegment {
    pub symbol: String,
    /// Shown after a command succeeds, such as `✓`. Empty shows nothing.
    pub success_symbol: String,
    /// Show `SIGINT` rather than 130 for commands ended by a signal.
    pub signal_names: bool,
    /// Show every stage's status when a pipeline fails part way.
    pub pipestatus: bool,
}

impl Default for StatusSegment {
    fn default() -> Self {
        Self {
            symbol: "✘".into(),
            success_symbol: String::new(),
            signal_names: true,
            pipestatus: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct DurationSegment {
    pub min: Millis,
}

impl Default for DurationSegment {
    fn default() -> Self {
        Self { min: Millis(2_000) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct TimeSegment {
    /// `strftime`-style: %H, %M, %S, %I and %p are supported.
    pub format: String,
}

impl Default for TimeSegment {
    fn default() -> Self {
        Self {
            format: "%H:%M".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum HostVisibility {
    /// Over SSH or as root only.
    Ssh,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct HostSegment {
    pub show: HostVisibility,
}

impl Default for HostSegment {
    fn default() -> Self {
        Self {
            show: HostVisibility::Ssh,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct TrustSegment {
    pub symbol: String,
}

impl Default for TrustSegment {
    fn default() -> Self {
        Self {
            symbol: "⚑ untrusted".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct JobsSegment {
    pub symbol: String,
}

impl Default for JobsSegment {
    fn default() -> Self {
        Self {
            symbol: "✦".into()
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
pub enum ClipboardWrites {
    /// Ask once per session.
    Ask,
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ClipboardConfig {
    /// What to do when a program writes to the clipboard with OSC 52. Reading is never allowed.
    pub osc52: ClipboardWrites,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            osc52: ClipboardWrites::Ask,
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

/// A row of the system summary that `peri fetch` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FetchField {
    /// user@host
    Title,
    /// Dashes as wide as the title.
    Separator,
    Os,
    Host,
    Kernel,
    Uptime,
    Packages,
    Terminal,
    Cpu,
    Gpu,
    Memory,
    Battery,
    /// An empty row.
    Blank,
    /// The theme's eight ANSI colors.
    Colors,
}

macro_rules! fetch_colors {
    ($($part:ident: $doc:literal),* $(,)?) => {
        /// Colors for the title and each label of `peri fetch`. Empty ones fall back to
        /// `key_color`, except the @ and the dashes, which stay plain.
        #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
        #[serde(deny_unknown_fields, default)]
        pub struct FetchColors {
            $(#[doc = $doc] pub $part: String,)*
        }

        impl FetchColors {
            /// Part names, as they appear in config.toml.
            pub const PARTS: &[&str] = &[$(stringify!($part)),*];

            /// The color set for `part`, if one is.
            pub fn get(&self, part: &str) -> Option<&str> {
                let color = match part {
                    $(stringify!($part) => &self.$part,)*
                    _ => return None,
                };
                (!color.is_empty()).then_some(color.as_str())
            }
        }
    };
}

fetch_colors!(
    user: "The user name in the title.",
    at: "The @ in the title.",
    hostname: "The machine's name in the title.",
    separator: "The dashes under the title.",
    os: "The OS label.",
    host: "The Host label, beside the machine's model.",
    kernel: "The Kernel label.",
    uptime: "The Uptime label.",
    packages: "The Packages label.",
    terminal: "The Terminal label.",
    cpu: "The CPU label.",
    gpu: "The GPU label.",
    memory: "The Memory label.",
    battery: "The Battery label.",
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct FetchConfig {
    /// Print the summary when the shell plugin loads in a session.
    pub on_new_session: bool,
    /// Art drawn left of the summary, at most 40 lines by 80 columns. Empty draws the
    /// built-in moon.
    pub art: String,
    /// One color per art row; rows past the end reuse the last. Empty uses the theme accent.
    pub art_colors: Vec<String>,
    /// Color of the title and the keys. Empty uses the theme accent.
    pub key_color: String,
    pub colors: FetchColors,
    pub fields: Vec<FetchField>,
    /// Spaces between the art and the summary, at most 40.
    pub gap: u16,
}

impl FetchConfig {
    pub const MAX_GAP: u16 = 40;

    /// The first color that does not parse or a gap that is too wide, as a message naming
    /// its key. The art is checked by perilune-fetch.
    pub fn check(&self) -> Result<(), String> {
        if self.gap > Self::MAX_GAP {
            return Err(format!(
                "fetch.gap must be at most {}, got {}",
                Self::MAX_GAP,
                self.gap
            ));
        }
        for (index, color) in self.art_colors.iter().enumerate() {
            if let Err(err) = color.parse::<ColorRef>() {
                return Err(format!("fetch.art_colors[{index}]: {err}"));
            }
        }
        if !self.key_color.is_empty()
            && let Err(err) = self.key_color.parse::<ColorRef>()
        {
            return Err(format!("fetch.key_color: {err}"));
        }
        for part in FetchColors::PARTS {
            if let Some(Err(err)) = self.colors.get(part).map(str::parse::<ColorRef>) {
                return Err(format!("fetch.colors.{part}: {err}"));
            }
        }
        Ok(())
    }
}

impl Default for FetchConfig {
    fn default() -> Self {
        use FetchField::*;
        Self {
            on_new_session: false,
            art: String::new(),
            art_colors: Vec::new(),
            key_color: String::new(),
            colors: FetchColors::default(),
            fields: vec![
                Title, Separator, Os, Host, Kernel, Uptime, Packages, Terminal, Cpu, Gpu, Memory,
                Battery, Blank, Colors,
            ],
            gap: 4,
        }
    }
}
