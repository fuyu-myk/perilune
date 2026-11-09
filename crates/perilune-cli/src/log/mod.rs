//! `peri log`: the history of the repository here, as a graph.

mod actions;
mod diff;
#[cfg(test)]
mod fixtures;
mod git;
mod graph;
mod interact;
mod state;
mod view;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

use git::{Commit, Git, GitRef};
use graph::{Cell, Graph};

pub fn run(path: Option<PathBuf>, print: bool, count: usize) -> Result<ExitCode> {
    let dir = match path {
        Some(path) => path,
        None => std::env::current_dir().context("reading the current directory")?,
    };
    let repo = Git::new(&dir);
    if print || !io::stdout().is_terminal() {
        print_log(&repo, count)?;
        return Ok(ExitCode::SUCCESS);
    }
    let root = match repo.root() {
        Ok(root) => root,
        Err(err) => {
            // Opened over a window, the view would vanish before the reason could be read.
            println!("No history here: {err:#}\r\nPress any key.");
            wait_for_key()?;
            return Ok(ExitCode::FAILURE);
        }
    };
    let name = root.file_name().map_or_else(
        || root.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mut log = state::Log::new(Git::new(&root), name);
    log.read_more()?;
    let open = crate::announce::opened("log");
    let mut terminal = ratatui::init();
    let outcome = interact::interact(&mut terminal, &mut log, &root);
    ratatui::restore();
    drop(open);
    outcome?;
    Ok(ExitCode::SUCCESS)
}

fn wait_for_key() -> Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    let pressed = loop {
        match crossterm::event::read() {
            Ok(crossterm::event::Event::Key(_)) => break Ok(()),
            Ok(_) => {}
            Err(err) => break Err(err),
        }
    };
    crossterm::terminal::disable_raw_mode()?;
    Ok(pressed?)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn print_log(repo: &Git, count: usize) -> Result<()> {
    let commits = repo.log(0, count)?;
    let mut graph = Graph::new();
    let rows: Vec<_> = commits
        .iter()
        .map(|commit| graph.push(&commit.hash, &commit.parents))
        .collect();
    let lanes = rows.iter().map(|row| row.cells.len()).max().unwrap_or(1);
    let now = now_unix();
    let mut out = io::stdout().lock();
    for (commit, row) in commits.iter().zip(&rows) {
        writeln!(
            out,
            "{:width$} {} {}{} · {} · {}",
            text(&row.cells),
            short(commit),
            labels(&commit.refs),
            commit.subject,
            commit.author,
            perilune_client::ago(now, commit.time_unix),
            width = lanes * 2
        )?;
    }
    Ok(())
}

fn text(cells: &[Cell]) -> String {
    cells
        .iter()
        .flat_map(|cell| [cell.own.0, cell.right.0])
        .collect()
}

fn short(commit: &Commit) -> &str {
    commit.hash.get(..7).unwrap_or(&commit.hash)
}

/// `(main, origin/main, v1) ` for the refs at a commit.
fn labels(refs: &[GitRef]) -> String {
    let names: Vec<String> = refs
        .iter()
        .map(|git_ref| match git_ref {
            GitRef::Head => "HEAD".to_owned(),
            GitRef::Local { name, head: true } => format!("HEAD → {name}"),
            GitRef::Local { name, .. } | GitRef::Remote(name) | GitRef::Tag(name) => name.clone(),
        })
        .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!("({}) ", names.join(", "))
    }
}
