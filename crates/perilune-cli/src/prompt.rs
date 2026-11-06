//! `peri prompt`: renders the shell prompt from cached state, and refreshes the cache in the background.

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Args, ValueEnum};
use perilune_config::{Config, Paths, Variant};
use perilune_prompt::{
    ColorMode, GitInfo, PromptCache, PromptInput, Repo, find_repo, full_status, read_head, render,
};
use rustix::process::{Pid, Signal};

use crate::trust;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Fish,
    Zsh,
}

#[derive(Debug, Args)]
pub struct PromptArgs {
    /// The shell that prints the prompt, which decides how escapes are marked.
    #[arg(long, value_enum, default_value_t = Shell::Fish)]
    shell: Shell,
    /// Exit status of the last command.
    #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
    status: i32,
    /// Every stage's status, space separated.
    #[arg(long)]
    pipestatus: Option<String>,
    /// How long the last command took, in milliseconds.
    #[arg(long)]
    duration: Option<u64>,
    #[arg(long, default_value_t = 0)]
    jobs: usize,
    #[arg(long)]
    columns: Option<u16>,
    /// The collapsed form shown once a command runs.
    #[arg(long = "final")]
    final_rendering: bool,
    /// Print the right prompt instead of the left one.
    #[arg(long)]
    right: bool,
    /// The terminal background, as reported to the shell.
    #[arg(long, value_enum)]
    appearance: Option<Appearance>,
    /// Recompute slow segments, store them and exit.
    #[arg(long)]
    refresh: bool,
    /// Process to signal with SIGUSR1 once refreshed segments changed.
    #[arg(long, requires = "refresh")]
    notify: Option<i32>,
}

pub fn run(paths: &Paths, args: PromptArgs) -> Result<ExitCode> {
    let config = Config::load(paths).unwrap_or_default();
    let mut input = PromptInput::gather(|key| {
        std::env::var_os(key).filter(|value: &OsString| !value.is_empty())
    });
    let repo = find_repo(&input.cwd);
    let trusted = repo
        .as_ref()
        .is_some_and(|repo| trust::repo_trusted(paths, &config, repo));
    let cache = PromptCache::new(paths.cache_dir.join("prompt"));

    if args.refresh {
        if let Some(repo) = repo.as_ref().filter(|_| trusted) {
            refresh(&cache, repo, &config, args.notify);
        }
        return Ok(ExitCode::SUCCESS);
    }

    input.status = args.status;
    input.pipestatus = args
        .pipestatus
        .as_deref()
        .map(parse_pipestatus)
        .unwrap_or_default();
    input.duration_ms = args.duration;
    input.jobs = args.jobs;
    input.final_rendering = args.final_rendering;
    if let Some(columns) = args.columns.filter(|columns| *columns > 0) {
        input.columns = columns;
    }
    input.repo_root = repo.as_ref().map(|repo| repo.root.clone());
    input.trust_warning = trust::untrusted_local_config(paths, &input.cwd);

    let git = repo
        .as_ref()
        .and_then(|repo| git_info(&cache, repo, trusted));
    let variant = match args.appearance {
        Some(Appearance::Light) => Variant::Light,
        _ => Variant::Dark,
    };
    let theme = config
        .theme_for(variant, paths)
        .unwrap_or_else(|_| perilune_config::Theme::default_dark());
    let colors = ColorMode::detect(|key: &str| std::env::var_os(key));
    let request = perilune_plugin::SegmentRequest {
        cwd: input.cwd.clone(),
        status: Some(input.status),
        duration: input.duration_ms.map(std::time::Duration::from_millis),
    };
    let roles = config.prompt.colors.apply(&theme.roles);
    let plugins = crate::plugin_cmd::PluginSegments::load(paths, &config, request, &roles);
    let rendered = render(
        &input,
        &config.prompt,
        &roles,
        git.as_ref(),
        &plugins,
        colors,
    );
    let text = if args.right {
        rendered.right
    } else {
        rendered.left
    };
    let text = match args.shell {
        Shell::Fish => text,
        Shell::Zsh => zsh_escape(&text),
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()?;
    Ok(ExitCode::SUCCESS)
}

/// zsh measures prompt width itself, so escapes are marked zero-width and `%` is literal.
fn zsh_escape(prompt: &str) -> String {
    let mut out = String::with_capacity(prompt.len() + 16);
    let mut chars = prompt.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '%' => out.push_str("%%"),
            '\x1b' => {
                out.push_str("%{\x1b");
                for next in chars.by_ref() {
                    out.push(next);
                    if next.is_ascii_alphabetic() && next != '[' {
                        break;
                    }
                }
                out.push_str("%}");
            }
            _ => out.push(c),
        }
    }
    out
}

fn parse_pipestatus(text: &str) -> Vec<i32> {
    text.split_whitespace()
        .filter_map(|status| status.parse().ok())
        .collect()
}

/// Untrusted repositories only ever show the branch read straight from HEAD.
fn git_info(cache: &PromptCache, repo: &Repo, trusted: bool) -> Option<GitInfo> {
    let head = read_head(&repo.git_dir).ok()?;
    if !trusted {
        return Some(GitInfo::head_only(head));
    }
    Some(match cache.load(&repo.root) {
        Some(cached) => cached.for_head(head),
        None => GitInfo::head_only(head),
    })
}

fn refresh(cache: &PromptCache, repo: &Repo, config: &Config, notify: Option<i32>) {
    let fresh = match full_status(repo, config.prompt.git.timeout.as_duration()) {
        Ok(info) => info,
        Err(err) => {
            eprintln!("peri: git status: {err}");
            return;
        }
    };
    let changed = cache
        .load(&repo.root)
        .is_none_or(|cached| cached.info != fresh);
    if !changed {
        return;
    }
    if let Err(err) = cache.store(&repo.root, &fresh) {
        eprintln!("peri: could not cache git status: {err}");
        return;
    }
    if let Some(pid) = notify
        .and_then(Pid::from_raw)
        .filter(|pid| pid.as_raw_nonzero().get() > 1)
        && let Err(err) = rustix::process::kill_process(pid, Signal::USR1)
    {
        eprintln!("peri: could not ask the shell to repaint: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_prompts_mark_escapes_and_keep_percent_literal() {
        assert_eq!(
            zsh_escape("\x1b[1;36m~/a%b\x1b[0m ❯"),
            "%{\x1b[1;36m%}~/a%%b%{\x1b[0m%} ❯"
        );
    }

    #[test]
    fn pipestatus_ignores_junk() {
        assert_eq!(parse_pipestatus("0 1  141 x"), vec![0, 1, 141]);
        assert!(parse_pipestatus("").is_empty());
    }
}
