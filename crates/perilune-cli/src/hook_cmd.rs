//! `peri hook`: tells plugins what the shell is doing. The shells run it in the
//! background, and only for events some installed plugin asked for: each kind has a
//! marker file the shell can test without starting a process.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use perilune_config::{Config, Paths};
use perilune_plugin::{HOOKS_DIR, HookEvent, HookKind, PluginHost};

/// A command line longer than this is cut; no plugin needs more to know what ran.
const MAX_COMMAND: u64 = 64 << 10;
const KINDS: [HookKind; 4] = [
    HookKind::Preexec,
    HookKind::Postexec,
    HookKind::Chdir,
    HookKind::Prompt,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Kind {
    Preexec,
    Postexec,
    Chdir,
    Prompt,
}

impl From<Kind> for HookKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Preexec => HookKind::Preexec,
            Kind::Postexec => HookKind::Postexec,
            Kind::Chdir => HookKind::Chdir,
            Kind::Prompt => HookKind::Prompt,
        }
    }
}

#[derive(Debug, clap::Args)]
pub struct HookArgs {
    kind: Kind,
    /// The shell's working directory.
    #[arg(long)]
    cwd: PathBuf,
    /// The command's exit status, after it ran.
    #[arg(long)]
    status: Option<i32>,
    /// How long it ran, in milliseconds.
    #[arg(long)]
    duration: Option<u64>,
}

/// The folder of marker files, one per event some plugin wants.
pub fn markers_dir(paths: &Paths) -> PathBuf {
    paths.plugins_dir().join(HOOKS_DIR)
}

fn marker_name(kind: HookKind) -> &'static str {
    match kind {
        HookKind::Preexec => "preexec",
        HookKind::Postexec => "postexec",
        HookKind::Chdir => "chdir",
        HookKind::Prompt => "prompt",
    }
}

pub fn run(paths: &Paths, args: HookArgs) -> Result<ExitCode> {
    let kind = HookKind::from(args.kind);
    // The command line comes on stdin, so it never shows in the process list.
    let command = if matches!(kind, HookKind::Preexec | HookKind::Postexec) {
        let mut text = String::new();
        std::io::stdin()
            .take(MAX_COMMAND)
            .read_to_string(&mut text)
            .context("reading the command line")?;
        Some(text)
    } else {
        None
    };
    let config = Config::load(paths)?;
    let (host, _) = PluginHost::load(paths, &config.plugins)?;
    let event = HookEvent {
        kind,
        cwd: args.cwd,
        command,
        status: args.status,
        duration: args.duration.map(Duration::from_millis),
    };
    for failure in host.hook(&event) {
        eprintln!(
            "peri: a plugin's {} hook failed: {failure}",
            marker_name(kind)
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Rewrites the marker files to match what the installed plugins ask for.
pub fn refresh_markers(paths: &Paths) -> Result<()> {
    let config = Config::load(paths)?;
    let (host, _) = PluginHost::load(paths, &config.plugins)?;
    write_markers(
        &markers_dir(paths),
        &host.hooks().into_iter().collect::<Vec<_>>(),
    )
}

fn write_markers(dir: &Path, wanted: &[HookKind]) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    for kind in KINDS {
        let marker = dir.join(marker_name(kind));
        if wanted.contains(&kind) {
            std::fs::write(&marker, b"")
                .with_context(|| format!("writing {}", marker.display()))?;
        } else if let Err(err) = std::fs::remove_file(&marker)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err).with_context(|| format!("removing {}", marker.display()));
        }
    }
    Ok(())
}

/// `path` as one word for zsh, or for fish, inside single quotes.
pub fn quoted(path: &Path, fish: bool) -> String {
    let text = path.to_string_lossy();
    let inner = if fish {
        text.replace('\\', "\\\\").replace('\'', "\\'")
    } else {
        text.replace('\'', "'\\''")
    };
    format!("'{inner}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_follow_what_plugins_want() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let markers = dir.path().join("hooks");
        write_markers(&markers, &[HookKind::Preexec, HookKind::Chdir]).expect("markers");
        assert!(markers.join("preexec").exists() && markers.join("chdir").exists());
        assert!(!markers.join("prompt").exists());
        write_markers(&markers, &[HookKind::Prompt]).expect("markers");
        assert!(!markers.join("preexec").exists());
        assert!(markers.join("prompt").exists());
    }

    #[test]
    fn paths_are_one_quoted_word_in_each_shell() {
        let path = Path::new("/Users/o'neil/a\\b");
        assert_eq!(quoted(path, false), "'/Users/o'\\''neil/a\\b'");
        assert_eq!(quoted(path, true), "'/Users/o\\'neil/a\\\\b'");
    }
}
