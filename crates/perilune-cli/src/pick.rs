//! `peri pick`: fuzzy pickers that the shell's key bindings insert from.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Subcommand;
use perilune_client::live_sessions;
use perilune_config::Paths;
use perilune_fuzzy::frecency::Frecency;
use perilune_fuzzy::{Item, PickOptions, Preview, Source, directories, files, lines, pick};

pub const NEW_SESSION: &str = "new";

#[derive(Debug, Subcommand)]
pub enum PickSource {
    /// Files under a directory, respecting .gitignore.
    Files {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long, default_value = "")]
        query: String,
    },
    /// Frecent directories, then directories under the current one.
    Dirs {
        #[arg(long, default_value = "")]
        query: String,
    },
    /// Running sessions, with a new session first.
    Sessions,
    /// Commands from the shared history.
    History {
        #[arg(long, default_value = "")]
        query: String,
    },
}

pub fn run(paths: &Paths, source: PickSource) -> Result<ExitCode> {
    let chosen = match source {
        PickSource::Files { root, query } => {
            let root = root
                .map_or_else(std::env::current_dir, Ok)
                .context("reading the current directory")?;
            pick(options("files> ", query, true), files(root))?
        }
        PickSource::Dirs { query } => {
            let cwd = std::env::current_dir().context("reading the current directory")?;
            pick(
                options("dirs> ", query, true),
                frecent(paths).then(directories(cwd)),
            )?
        }
        PickSource::Sessions => pick_session(paths)?,
        PickSource::History { query } => return crate::history::pick_command(paths, query),
    };
    Ok(match chosen {
        Some(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        None => ExitCode::from(1),
    })
}

fn options(prompt: &str, query: String, preview: bool) -> PickOptions {
    PickOptions {
        prompt: prompt.into(),
        initial_query: query,
        preview,
        ..PickOptions::default()
    }
}

pub fn frecency_file(paths: &Paths) -> PathBuf {
    paths.data_dir.join("frecent-dirs")
}

fn frecent(paths: &Paths) -> Source {
    let ranked = Frecency::load(frecency_file(paths))
        .map(|store| store.ranked())
        .unwrap_or_default();
    let items = ranked
        .into_iter()
        .filter(|dir| dir.is_dir())
        .map(|dir| {
            Item::new(display_path(&dir), dir.display().to_string())
                .with_preview(Preview::Directory(dir))
        })
        .collect();
    lines(items)
}

pub fn display_path(path: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if path.starts_with(&home) => format!(
            "~/{}",
            path.strip_prefix(&home)
                .map(Path::display)
                .map(|p| p.to_string())
                .unwrap_or_default()
        ),
        _ => path.display().to_string(),
    }
}

/// The session picker keeps "New session" selected so Enter stays the fast path.
pub fn pick_session(paths: &Paths) -> Result<Option<String>> {
    let sessions = live_sessions(paths)?;
    let items = sessions
        .iter()
        .map(|info| {
            let state = if info.attached {
                "attached"
            } else {
                "detached"
            };
            let place = info
                .cwd
                .as_deref()
                .map(Path::new)
                .map(display_path)
                .unwrap_or_default();
            let job = info.foreground.as_deref().unwrap_or("");
            let display = [info.label().as_str(), state, &place, job]
                .iter()
                .filter(|part| !part.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join("  ");
            Item::new(display, info.id.to_string())
        })
        .collect();
    let options = PickOptions {
        prompt: "session> ".into(),
        header: Some("Enter attaches; the first row starts a new session".into()),
        pinned_first: Some(Item::new("New session", NEW_SESSION)),
        ..PickOptions::default()
    };
    Ok(pick(options, lines(items))?)
}
