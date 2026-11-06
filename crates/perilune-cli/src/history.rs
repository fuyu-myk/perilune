//! `peri history`: the shared command history, with secrets kept out.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use perilune_config::{Config, Paths};
use perilune_fuzzy::{Item, PickOptions, Preview, lines, pick};
use perilune_history::{Entry, HistoryStore, NewEntry, RecordOutcome, SkipReason, should_save};

const PICK_LIMIT: usize = 20_000;

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Exit 0 when a command may be saved; the shell asks before every command.
    /// The command comes from stdin when not given, which keeps it out of `ps`.
    #[command(hide = true)]
    Check { command: Option<String> },
    /// Record a finished command.
    #[command(hide = true)]
    Record {
        #[arg(long, allow_negative_numbers = true)]
        status: Option<i32>,
        #[arg(long, default_value_t = 0)]
        duration: u64,
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Read from stdin when not given.
        command: Option<String>,
    },
    /// Recent distinct commands, newest first.
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Commands containing the text.
    Search { query: String },
    /// Remove the most recent command from this session.
    ForgetLast,
    /// Pick a command and delete every copy of it.
    Delete,
    /// Import another shell's history, keeping secrets out.
    Import {
        #[arg(value_enum)]
        shell: crate::import::Source,
        /// The history file; defaults to the shell's usual location.
        file: Option<PathBuf>,
    },
}

pub fn run(paths: &Paths, command: HistoryCommand) -> Result<ExitCode> {
    let config = Config::load(paths).unwrap_or_default();
    match command {
        HistoryCommand::Check { command } => {
            let command = command_or_stdin(command)?;
            return Ok(if should_save(&command, &config.history).is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            });
        }
        HistoryCommand::Record {
            status,
            duration,
            cwd,
            command,
        } => record(
            paths,
            &config,
            status,
            duration,
            cwd,
            command_or_stdin(command)?,
        )?,
        HistoryCommand::List { limit } => {
            print_entries(&HistoryStore::open_in(paths)?.recent_unique(limit)?)
        }
        HistoryCommand::Search { query } => {
            print_entries(&HistoryStore::open_in(paths)?.search(&query, 200)?)
        }
        HistoryCommand::ForgetLast => {
            let session = std::env::var("PERILUNE_SESSION").ok();
            match HistoryStore::open_in(paths)?.forget_last(session.as_deref())? {
                Some(entry) => println!("Forgot: {}", entry.display_command()),
                None => bail!("there is nothing to forget"),
            }
        }
        HistoryCommand::Import { shell, file } => return crate::import::run(paths, shell, file),
        HistoryCommand::Delete => {
            let store = HistoryStore::open_in(paths)?;
            let Some(choice) = pick_entry(&store, String::new())? else {
                return Ok(ExitCode::from(1));
            };
            let id: i64 = choice
                .parse()
                .context("the picker returned an unexpected value")?;
            let removed = store.delete(id)?;
            println!(
                "Deleted {removed} entr{}.",
                if removed == 1 { "y" } else { "ies" }
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn command_or_stdin(command: Option<String>) -> Result<String> {
    if let Some(command) = command {
        return Ok(command);
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
        .context("reading the command")?;
    Ok(text)
}

fn record(
    paths: &Paths,
    config: &Config,
    status: Option<i32>,
    duration: u64,
    cwd: Option<PathBuf>,
    command: String,
) -> Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    let entry = NewEntry {
        command,
        cwd: cwd
            .map_or_else(std::env::current_dir, Ok)
            .context("reading the current directory")?,
        started_at: now - duration as i64,
        duration_ms: duration,
        exit_code: status,
        session: std::env::var("PERILUNE_SESSION").ok(),
        host: rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned(),
    };
    match HistoryStore::open_in(paths)?.record(&entry, &config.history)? {
        RecordOutcome::Saved => {}
        RecordOutcome::Skipped(
            reason @ (SkipReason::Secret(_)
            | SkipReason::Ignored(_)
            | SkipReason::InvalidPattern { .. }),
        ) => {
            eprintln!("perilune: kept out of history: {reason}");
        }
        RecordOutcome::Skipped(_) => {}
    }
    Ok(())
}

fn print_entries(entries: &[Entry]) {
    for entry in entries {
        println!("{}", entry.display_command());
    }
}

fn pick_entry(store: &HistoryStore, query: String) -> Result<Option<String>> {
    let items = store
        .recent_unique(PICK_LIMIT)?
        .into_iter()
        .map(|entry| {
            let details = format!(
                "{}\nin {}\nstatus {}  took {} ms",
                entry.display_command(),
                entry.cwd.display(),
                entry
                    .exit_code
                    .map_or_else(|| "unknown".into(), |code| code.to_string()),
                entry.duration_ms
            );
            Item::new(entry.display_command(), entry.id.to_string())
                .with_preview(Preview::Text(details))
        })
        .collect();
    let options = PickOptions {
        prompt: "history> ".into(),
        initial_query: query,
        preview: true,
        ..PickOptions::default()
    };
    Ok(pick(options, lines(items))?)
}

/// The picker inserts the command itself, so the shell never sees an id.
pub fn pick_command(paths: &Paths, query: String) -> Result<ExitCode> {
    let store = HistoryStore::open_in(paths)?;
    let Some(id) = pick_entry(&store, query)? else {
        return Ok(ExitCode::from(1));
    };
    let entries = store.recent_unique(PICK_LIMIT)?;
    match entries.into_iter().find(|entry| entry.id.to_string() == id) {
        Some(entry) => {
            println!("{}", entry.command);
            Ok(ExitCode::SUCCESS)
        }
        None => Ok(ExitCode::from(1)),
    }
}
