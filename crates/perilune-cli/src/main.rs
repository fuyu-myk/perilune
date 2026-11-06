//! `peri`: reach Perilune sessions from any terminal, and the helpers the shell plugin calls.

mod attach;
mod sessions;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};
use perilune_config::Paths;

#[derive(Debug, Parser)]
#[command(
    name = "peri",
    version,
    about = "Persistent Perilune sessions from any terminal"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Attach to a session by id or name; with no target, start a new one.
    Attach {
        target: Option<String>,
        /// Replay the session's scrollback into this terminal.
        #[arg(long)]
        scrollback: bool,
    },
    /// Start a new session and attach to it.
    New {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Start it in the background without attaching.
        #[arg(short, long)]
        detached: bool,
        /// Command to run instead of the default shell.
        #[arg(last = true)]
        command: Vec<OsString>,
    },
    /// List running sessions.
    #[command(alias = "ls")]
    List {
        /// Print one session id per line.
        #[arg(long)]
        ids: bool,
    },
    /// Rename a session, or clear its name.
    Rename {
        target: String,
        name: Option<String>,
    },
    /// End a session and everything running in it.
    Kill { target: String },
    /// Remove files left behind by sessions that crashed.
    Prune,
    /// Print the output of the last finished command in a session.
    LastOutput { target: Option<String> },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("peri: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let paths = Paths::discover()?;
    match cli.command.unwrap_or(Command::Attach {
        target: None,
        scrollback: false,
    }) {
        Command::Attach { target, scrollback } => {
            attach::attach(&paths, target.as_deref(), scrollback)
        }
        Command::New {
            name,
            cwd,
            detached,
            command,
        } => sessions::new(&paths, name, cwd, detached, command),
        Command::List { ids } => sessions::list(&paths, ids),
        Command::Rename { target, name } => sessions::rename(&paths, &target, name),
        Command::Kill { target } => sessions::kill(&paths, &target),
        Command::Prune => sessions::prune(&paths),
        Command::LastOutput { target } => sessions::last_output(&paths, target.as_deref()),
    }
}
