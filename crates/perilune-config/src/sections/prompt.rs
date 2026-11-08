use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::toolchain::ToolchainSegment;
use crate::units::Millis;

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
    pub java: ToolchainSegment,
    pub ruby: ToolchainSegment,
    pub php: ToolchainSegment,
    pub deno: ToolchainSegment,
    pub bun: ToolchainSegment,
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
    java,
    ruby,
    php,
    deno,
    bun,
    dotnet_block,
    node_block,
    rust_block,
    python_block,
    go_block,
    java_block,
    ruby_block,
    php_block,
    deno_block,
    bun_block,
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
            java: ToolchainSegment::named("java "),
            ruby: ToolchainSegment::named("ruby "),
            php: ToolchainSegment::named("php "),
            deno: ToolchainSegment::named("deno "),
            bun: ToolchainSegment::named("bun "),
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
