//! `peri prompt`: renders the shell prompt from cached state, and refreshes the cache in the background.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use anyhow::Result;
use clap::{Args, ValueEnum};
use perilune_config::{Config, Paths, PromptConfig, Variant};
use perilune_prompt::{
    ColorMode, Format, FormatItem, GitInfo, PromptCache, PromptInput, Repo, SegmentKind, Toolchain,
    VersionKey, ask, detect, find_repo, full_status, read_head, render,
};
use rustix::process::{Pid, Signal};

use crate::trust;

/// How long a toolchain may take to say its version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Fish,
    Zsh,
    Bash,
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
    let search_path = std::env::var_os("PATH");
    let keys = version_keys(
        &input.cwd,
        repo.as_ref(),
        trusted,
        &wanted_toolchains(&config.prompt),
        search_path.as_deref(),
    );

    if args.refresh {
        if let Some(repo) = repo.as_ref().filter(|_| trusted) {
            let git = refresh_git(&cache, repo, &config);
            let versions = refresh_versions(&cache, &keys);
            if git || versions {
                ask_to_repaint(args.notify);
            }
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
    input.toolchains = toolchains(&cache, &keys);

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
        Shell::Bash if args.right => bash_right(&text),
        Shell::Bash => bash_escape(&text),
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()?;
    Ok(ExitCode::SUCCESS)
}

/// zsh measures prompt width itself, so escapes are marked zero-width and `%` is literal.
fn zsh_escape(prompt: &str) -> String {
    mark_escapes(prompt, "%{", "%}", "%%")
}

/// Readline skips what lies between `\x01` and `\x02` when it measures the prompt. The
/// plugin shows this text through a variable, so bash expands nothing in it.
fn bash_escape(prompt: &str) -> String {
    mark_escapes(prompt, "\x01", "\x02", "%")
}

/// bash has no right prompt, so this one is drawn at the right edge with the cursor saved
/// and restored around it, all of it taking no width.
fn bash_right(prompt: &str) -> String {
    let width = perilune_prompt::visible_width(prompt);
    if width == 0 {
        return String::new();
    }
    let back = match width - 1 {
        0 => String::new(),
        columns => format!("\x1b[{columns}D"),
    };
    format!("\x01\x1b7\x1b[999C{back}{prompt}\x1b8\x02")
}

/// Wraps each escape sequence in `open` and `close`, and writes `%` as `percent`.
fn mark_escapes(prompt: &str, open: &str, close: &str, percent: &str) -> String {
    let mut out = String::with_capacity(prompt.len() + 16);
    let mut chars = prompt.chars();
    while let Some(c) = chars.next() {
        match c {
            '%' => out.push_str(percent),
            '\x1b' => {
                out.push_str(open);
                out.push(c);
                for next in chars.by_ref() {
                    out.push(next);
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
                out.push_str(close);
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

/// Recomputes git status; true when it changed.
fn refresh_git(cache: &PromptCache, repo: &Repo, config: &Config) -> bool {
    let fresh = match full_status(repo, config.prompt.git.timeout.as_duration()) {
        Ok(info) => info,
        Err(err) => {
            eprintln!("peri: git status: {err}");
            return false;
        }
    };
    let changed = cache
        .load(&repo.root)
        .is_none_or(|cached| cached.info != fresh);
    if !changed {
        return false;
    }
    if let Err(err) = cache.store(&repo.root, &fresh) {
        eprintln!("peri: could not cache git status: {err}");
        return false;
    }
    true
}

/// The toolchains the formats show, so no tool is asked for a version nobody sees.
fn wanted_toolchains(prompt: &PromptConfig) -> Vec<Toolchain> {
    let mut wanted: Vec<Toolchain> = [
        &prompt.format,
        &prompt.right_format,
        &prompt.transient_format,
    ]
    .into_iter()
    .flat_map(|text| Format::parse_lenient(text).items().to_vec())
    .filter_map(|item| match item {
        FormatItem::Segment(SegmentKind::Toolchain(tool)) => Some(tool),
        _ => None,
    })
    .collect();
    wanted.sort();
    wanted.dedup();
    wanted
}

/// What to ask for versions. Only inside trusted repositories: elsewhere a project could
/// choose which program answers, through a toolchain file or a version manager's shim.
fn version_keys(
    cwd: &Path,
    repo: Option<&Repo>,
    trusted: bool,
    wanted: &[Toolchain],
    search_path: Option<&OsStr>,
) -> Vec<VersionKey> {
    let Some(repo) = repo.filter(|_| trusted && !wanted.is_empty()) else {
        return Vec::new();
    };
    detect(cwd, &repo.root)
        .into_iter()
        .filter(|(tool, _)| wanted.contains(tool))
        .filter_map(|(tool, project)| VersionKey::locate(tool, &project, search_path))
        .collect()
}

/// Versions as last asked, stale or not; the refresh after the prompt catches up.
fn toolchains(cache: &PromptCache, keys: &[VersionKey]) -> Vec<(Toolchain, String)> {
    keys.iter()
        .filter_map(|key| Some((key.tool, cache.load_version(key)?.version)))
        .collect()
}

/// Asks again for versions missing or stale; true when one changed. A tool that gives
/// none is cached as empty, so it waits as long as a version would.
fn refresh_versions(cache: &PromptCache, keys: &[VersionKey]) -> bool {
    let now = SystemTime::now();
    let mut changed = false;
    for key in keys {
        let cached = cache.load_version(key);
        if cached.as_ref().is_some_and(|cached| !cached.stale(now)) {
            continue;
        }
        let version = ask(key, VERSION_TIMEOUT).unwrap_or_default();
        changed |= cached.is_none_or(|cached| cached.version != version);
        if let Err(err) = cache.store_version(key, &version) {
            eprintln!(
                "peri: could not cache the {} version: {err}",
                key.tool.name()
            );
        }
    }
    changed
}

fn ask_to_repaint(notify: Option<i32>) {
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
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn zsh_prompts_mark_escapes_and_keep_percent_literal() {
        assert_eq!(
            zsh_escape("\x1b[1;36m~/a%b\x1b[0m ❯"),
            "%{\x1b[1;36m%}~/a%%b%{\x1b[0m%} ❯"
        );
    }

    #[test]
    fn bash_prompts_mark_escapes_for_readline_and_keep_text_as_is() {
        assert_eq!(
            bash_escape("\x1b[1;36m~/a%b\\$(x)\x1b[0m\n❯ "),
            "\x01\x1b[1;36m\x02~/a%b\\$(x)\x01\x1b[0m\x02\n❯ "
        );
    }

    #[test]
    fn a_bash_right_prompt_is_drawn_at_the_edge_without_moving_the_cursor() {
        assert_eq!(
            bash_right("\x1b[90m16:09\x1b[0m"),
            "\x01\x1b7\x1b[999C\x1b[4D\x1b[90m16:09\x1b[0m\x1b8\x02"
        );
        assert_eq!(bash_right("x"), "\x01\x1b7\x1b[999Cx\x1b8\x02");
        assert_eq!(bash_right(""), "");
    }

    fn project_with_rustc(dir: &std::path::Path) -> (Repo, std::ffi::OsString, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let root = dir.join("repo");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ran = dir.join("ran");
        let rustc = bin.join("rustc");
        std::fs::write(
            &rustc,
            format!(
                "#!/bin/sh\necho x >> '{}'\necho 'rustc 1.2.3 (abc)'\n",
                ran.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).unwrap();
        let repo = Repo {
            root: root.clone(),
            git_dir: root.join(".git"),
            owned_by_us: true,
        };
        (repo, bin.into_os_string(), ran)
    }

    #[test]
    fn untrusted_repositories_never_ask_a_toolchain() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, path, _) = project_with_rustc(dir.path());
        let wanted = [Toolchain::Rust];
        assert!(version_keys(&repo.root, Some(&repo), false, &wanted, Some(&path)).is_empty());
        assert!(version_keys(&repo.root, None, true, &wanted, Some(&path)).is_empty());
        let keys = version_keys(&repo.root, Some(&repo), true, &wanted, Some(&path));
        assert_eq!(keys.len(), 1);
        assert!(version_keys(&repo.root, Some(&repo), true, &[], Some(&path)).is_empty());
    }

    #[test]
    fn only_toolchains_in_the_formats_are_wanted() {
        let mut config = Config::default();
        assert!(wanted_toolchains(&config.prompt).is_empty());
        config.prompt.format = "$directory$rust".into();
        config.prompt.right_format = "$go$time".into();
        assert_eq!(
            wanted_toolchains(&config.prompt),
            [Toolchain::Rust, Toolchain::Go]
        );
    }

    #[test]
    fn refreshing_asks_only_for_missing_or_stale_versions() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, path, ran) = project_with_rustc(dir.path());
        let cache = PromptCache::new(dir.path().join("cache"));
        let keys = version_keys(
            &repo.root,
            Some(&repo),
            true,
            &[Toolchain::Rust],
            Some(&path),
        );
        assert!(refresh_versions(&cache, &keys), "a new version is a change");
        assert!(
            !refresh_versions(&cache, &keys),
            "a fresh one is not asked again"
        );
        assert_eq!(std::fs::read_to_string(&ran).unwrap().lines().count(), 1);
        assert_eq!(
            toolchains(&cache, &keys),
            [(Toolchain::Rust, "1.2.3".to_owned())]
        );
    }

    #[test]
    fn pipestatus_ignores_junk() {
        assert_eq!(parse_pipestatus("0 1  141 x"), vec![0, 1, 141]);
        assert!(parse_pipestatus("").is_empty());
    }
}
