mod clock;
mod directory;
mod git;
mod status;

use perilune_config::{HostVisibility, PromptConfig, Roles};
use perilune_safety::text::strip;

use crate::color::StyledText;
use crate::format::SegmentKind;
use crate::git::GitInfo;
use crate::input::PromptInput;
use crate::toolchain::Toolchain;

pub use clock::{format_duration, format_time};
pub(crate) use directory::directory_depth;

/// Supplies `$plugin.name` segments. Returning `None` or no runs hides the segment.
pub trait SegmentProvider {
    fn segment(&self, plugin: &str, name: &str) -> Option<Vec<StyledText>>;
}

/// A provider for prompts without plugins.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPlugins;

impl SegmentProvider for NoPlugins {
    fn segment(&self, _plugin: &str, _name: &str) -> Option<Vec<StyledText>> {
        None
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    pub input: &'a PromptInput,
    pub config: &'a PromptConfig,
    pub roles: &'a Roles,
    pub git: Option<&'a GitInfo>,
    pub plugins: &'a dyn SegmentProvider,
    /// Overrides `directory.truncate` while the layout shortens an overflowing line.
    pub directory_keep: Option<usize>,
}

pub(crate) fn render(kind: SegmentKind, ctx: &Context<'_>) -> Vec<StyledText> {
    let Context {
        input,
        config,
        roles,
        ..
    } = *ctx;
    match kind {
        SegmentKind::Host => host(input, config, roles),
        SegmentKind::Directory => {
            directory::render(input, &config.directory, roles, ctx.directory_keep)
        }
        SegmentKind::Git => git::render(ctx.git, &config.git, roles),
        SegmentKind::Trust => single(
            input.trust_warning,
            &config.trust.symbol,
            roles.trust_warning,
        ),
        SegmentKind::Status => status::render(input, &config.status, roles),
        SegmentKind::Duration => clock::duration(input.duration_ms, &config.duration, roles),
        SegmentKind::Time => vec![StyledText::new(
            format_time(&config.time.format, input.now),
            roles.time,
        )],
        SegmentKind::Jobs => single(
            input.jobs > 0,
            &format!("{}{}", config.jobs.symbol, input.jobs),
            roles.jobs,
        ),
        SegmentKind::User => single(true, &strip(&input.user), user_style(input, roles)),
        SegmentKind::Hostname => single(true, &strip(&input.hostname), roles.host),
        SegmentKind::Character => character(input, config, roles),
        SegmentKind::Toolchain(tool) => toolchain(input, config, roles, tool),
    }
}

/// The version last asked of the project's toolchain; nothing while it is unknown.
fn toolchain(
    input: &PromptInput,
    config: &PromptConfig,
    roles: &Roles,
    tool: Toolchain,
) -> Vec<StyledText> {
    let Some((_, version)) = input
        .toolchains
        .iter()
        .find(|(known, version)| *known == tool && !version.is_empty())
    else {
        return Vec::new();
    };
    let symbol = &tool.settings(config).symbol;
    let style = match tool {
        Toolchain::Dotnet => roles.dotnet,
        Toolchain::Node => roles.node,
        Toolchain::Rust => roles.rust,
        Toolchain::Python => roles.python,
        Toolchain::Go => roles.go,
        Toolchain::Java => roles.java,
        Toolchain::Ruby => roles.ruby,
        Toolchain::Php => roles.php,
        Toolchain::Deno => roles.deno,
        Toolchain::Bun => roles.bun,
    };
    vec![StyledText::new(
        format!("{symbol}{}", strip(version)),
        style,
    )]
}

/// The prompt character after the last command succeeded or failed, behind the design
/// both share and, when asked for, the status.
pub(crate) fn character(
    input: &PromptInput,
    config: &PromptConfig,
    roles: &Roles,
) -> Vec<StyledText> {
    let mut pieces = vec![StyledText::new(
        &config.character_prefix,
        roles.prompt_prefix,
    )];
    if config.character_status {
        let shown = status::render(input, &config.status, roles);
        if !shown.is_empty() {
            pieces.extend(shown);
            pieces.push(StyledText::plain(" "));
        }
    }
    pieces.push(if input.failed() {
        StyledText::new(&config.error_character, roles.prompt_error)
    } else {
        StyledText::new(&config.character, roles.prompt_success)
    });
    pieces.retain(|piece| !piece.text.is_empty());
    pieces
}

fn user_style(input: &PromptInput, roles: &Roles) -> perilune_config::Style {
    if input.is_root {
        roles.root
    } else {
        roles.host
    }
}

/// Runs from a plugin, with anything that could act as a terminal escape removed.
pub(crate) fn plugin(provider: &dyn SegmentProvider, plugin: &str, name: &str) -> Vec<StyledText> {
    provider
        .segment(plugin, name)
        .unwrap_or_default()
        .into_iter()
        .map(|piece| StyledText::new(strip(&piece.text), piece.style))
        .filter(|piece| !piece.text.is_empty())
        .collect()
}

fn single(shown: bool, text: &str, style: perilune_config::Style) -> Vec<StyledText> {
    if shown && !text.is_empty() {
        vec![StyledText::new(text, style)]
    } else {
        Vec::new()
    }
}

fn host(input: &PromptInput, config: &PromptConfig, roles: &Roles) -> Vec<StyledText> {
    let shown = match config.host.show {
        HostVisibility::Always => true,
        HostVisibility::Never => false,
        HostVisibility::Ssh => input.is_ssh || input.is_root,
    };
    let text = [strip(&input.user), strip(&input.hostname)]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("@");
    single(shown, &text, user_style(input, roles))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(pieces: &[StyledText]) -> String {
        pieces.iter().map(|piece| piece.text.as_str()).collect()
    }

    fn render_with(
        kind: SegmentKind,
        input: &PromptInput,
        config: &PromptConfig,
    ) -> Vec<StyledText> {
        let roles = Roles::default();
        let ctx = Context {
            input,
            config,
            roles: &roles,
            git: None,
            plugins: &NoPlugins,
            directory_keep: None,
        };
        render(kind, &ctx)
    }

    #[test]
    fn host_shows_over_ssh_or_as_root_only() {
        let config = PromptConfig::default();
        let local = PromptInput {
            user: "me".into(),
            hostname: "box".into(),
            ..PromptInput::default()
        };
        assert!(render_with(SegmentKind::Host, &local, &config).is_empty());
        let remote = PromptInput {
            is_ssh: true,
            ..local.clone()
        };
        let shown = render_with(SegmentKind::Host, &remote, &config);
        assert_eq!(text(&shown), "me@box");
        assert_eq!(shown[0].style, Roles::default().host);
        let root = PromptInput {
            is_root: true,
            user: "root".into(),
            ..local
        };
        let shown = render_with(SegmentKind::Host, &root, &config);
        assert_eq!(text(&shown), "root@box");
        assert_eq!(shown[0].style, Roles::default().root);
    }

    #[test]
    fn hostile_hostnames_are_stripped() {
        let config = PromptConfig::default();
        let input = PromptInput {
            is_ssh: true,
            user: "me".into(),
            hostname: "box\x1b]0;owned\x07\u{202e}".into(),
            ..PromptInput::default()
        };
        assert_eq!(
            text(&render_with(SegmentKind::Host, &input, &config)),
            "me@box"
        );
    }

    #[test]
    fn trust_and_jobs_appear_only_when_relevant() {
        let config = PromptConfig::default();
        let quiet = PromptInput::default();
        assert!(render_with(SegmentKind::Trust, &quiet, &config).is_empty());
        assert!(render_with(SegmentKind::Jobs, &quiet, &config).is_empty());
        let busy = PromptInput {
            trust_warning: true,
            jobs: 2,
            ..quiet
        };
        assert_eq!(
            text(&render_with(SegmentKind::Trust, &busy, &config)),
            "⚑ untrusted"
        );
        assert_eq!(text(&render_with(SegmentKind::Jobs, &busy, &config)), "✦2");
    }

    #[test]
    fn plugin_output_is_stripped_and_empty_runs_dropped() {
        struct Hostile;
        impl SegmentProvider for Hostile {
            fn segment(&self, plugin: &str, name: &str) -> Option<Vec<StyledText>> {
                assert_eq!((plugin, name), ("node", "version"));
                Some(vec![
                    StyledText::plain("v22\x1b[2J"),
                    StyledText::plain("\x1b]52;c;aGk=\x07"),
                ])
            }
        }
        assert_eq!(
            plugin(&Hostile, "node", "version"),
            vec![StyledText::plain("v22")]
        );
        assert!(plugin(&NoPlugins, "node", "version").is_empty());
    }
}
