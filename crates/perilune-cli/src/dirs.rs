//! Frecent directories: recorded on every directory change, queried by `z` and Alt-C.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use perilune_config::Paths;
use perilune_fuzzy::frecency::Frecency;
use rustix::fs::{FlockOperation, flock};

use crate::pick::{display_path, frecency_file};

#[derive(Debug, Subcommand)]
pub enum DirCommand {
    /// Record a visit.
    Add { path: PathBuf },
    /// Forget a directory.
    Remove { path: PathBuf },
    /// Print the best match for the keywords.
    Query { keywords: Vec<String> },
    /// List directories by frecency.
    List,
}

pub fn run(paths: &Paths, command: DirCommand) -> Result<ExitCode> {
    paths.private_data_dir()?;
    let _lock = lock(&frecency_file(paths).with_extension("lock"))?;
    let mut store = Frecency::load(frecency_file(paths)).context("reading frecent directories")?;
    match command {
        DirCommand::Add { path } => {
            if path.is_absolute()
                && path.is_dir()
                && Some(&path) != std::env::var_os("HOME").map(PathBuf::from).as_ref()
            {
                store.add(&path)?;
                store.save()?;
            }
        }
        DirCommand::Remove { path } => {
            if store.remove(&path)? {
                store.save()?;
            }
        }
        DirCommand::Query { keywords } => {
            let words: Vec<&str> = keywords.iter().map(String::as_str).collect();
            match store.query(&words) {
                Some(dir) => println!("{}", dir.display()),
                None => bail!("no visited directory matches {}", keywords.join(" ")),
            }
        }
        DirCommand::List => {
            for dir in store.ranked() {
                println!(
                    "{}",
                    perilune_safety::text::reveal_line(&display_path(&dir))
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Directory changes record visits from background processes; the lock keeps
/// concurrent updates from overwriting each other.
fn lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)
        .context("opening the directory lock")?;
    flock(&file, FlockOperation::LockExclusive).context("locking frecent directories")?;
    Ok(file)
}
