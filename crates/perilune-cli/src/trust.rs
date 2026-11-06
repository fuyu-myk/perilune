//! `peri trust`, and the trust decisions the prompt and project settings rely on.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use perilune_config::{Config, Paths};
use perilune_prompt::Repo;
use perilune_trust::{Decision, TrustStatus, TrustStore, find_local_config, read_local_config};

#[derive(Debug, Subcommand)]
pub enum TrustCommand {
    /// Trust a directory's .perilune.toml, or a repository for full git status.
    Allow {
        path: Option<PathBuf>,
        /// Skip the review prompt.
        #[arg(long)]
        yes: bool,
    },
    /// Never load this directory's settings, even after it changes.
    Deny { path: Option<PathBuf> },
    /// Forget a decision.
    Revoke { path: Option<PathBuf> },
    /// Every decision.
    List,
    /// What applies to the current directory.
    Status,
}

/// Full git status runs only in repositories you own that you trust.
pub fn repo_trusted(paths: &Paths, config: &Config, repo: &Repo) -> bool {
    repo.owned_by_us
        && TrustStore::load(paths).is_ok_and(|store| store.repo_trusted(&repo.root, &config.trust))
}

pub fn untrusted_local_config(paths: &Paths, cwd: &Path) -> bool {
    match TrustStore::load(paths).and_then(|store| store.status(cwd)) {
        Ok(TrustStatus::Untrusted(_) | TrustStatus::Changed { .. }) => true,
        Ok(_) => false,
        Err(_) => find_local_config(cwd).is_some(),
    }
}

pub fn run(paths: &Paths, command: TrustCommand) -> Result<ExitCode> {
    paths.private_data_dir()?;
    let mut store = TrustStore::load(paths)?;
    let cwd = std::env::current_dir().context("reading the current directory")?;
    match command {
        TrustCommand::Allow { path, yes } => allow(&mut store, path, &cwd, yes)?,
        TrustCommand::Deny { path } => {
            let target = target(&store, path, &cwd)?;
            for record in store.deny(&target)? {
                println!("Denied {}", record.path.display());
            }
            store.save()?;
        }
        TrustCommand::Revoke { path } => {
            let target = target(&store, path, &cwd)?;
            let removed = store.revoke(&target)?;
            store.save()?;
            println!(
                "Removed {removed} decision{} for {}",
                if removed == 1 { "" } else { "s" },
                target.display()
            );
        }
        TrustCommand::List => {
            for record in store.list() {
                let decision = if record.decision == Decision::Allow {
                    "allow"
                } else {
                    "deny"
                };
                println!(
                    "{decision:<6} {:<10} {}",
                    format!("{:?}", record.kind).to_lowercase(),
                    record.path.display()
                );
            }
        }
        TrustCommand::Status => match store.status(&cwd)? {
            TrustStatus::NoLocalConfig => println!("No .perilune.toml applies here."),
            TrustStatus::Trusted(path) => println!("Trusted: {}", path.display()),
            TrustStatus::Untrusted(path) => println!(
                "Not trusted yet: {}\nReview it, then run: peri trust allow",
                path.display()
            ),
            TrustStatus::Changed { path, diff } => {
                println!("Changed since you approved {}:\n{diff}", path.display())
            }
            TrustStatus::Denied(path) => println!("Denied: {}", path.display()),
        },
    }
    Ok(ExitCode::SUCCESS)
}

/// The directory a command acts on: the one named, else the one whose settings apply here.
fn target(store: &TrustStore, path: Option<PathBuf>, cwd: &Path) -> Result<PathBuf> {
    if let Some(path) = path {
        return Ok(path);
    }
    let config = match store.status(cwd)? {
        TrustStatus::Trusted(path)
        | TrustStatus::Untrusted(path)
        | TrustStatus::Denied(path)
        | TrustStatus::Changed { path, .. } => Some(path),
        TrustStatus::NoLocalConfig => None,
    };
    if let Some(dir) = config.as_deref().and_then(Path::parent) {
        return Ok(dir.to_path_buf());
    }
    Ok(perilune_prompt::find_repo(cwd).map_or_else(|| cwd.to_path_buf(), |repo| repo.root))
}

fn allow(store: &mut TrustStore, path: Option<PathBuf>, cwd: &Path, yes: bool) -> Result<()> {
    let target = target(store, path, cwd)?;
    let config = target.join(perilune_trust::LOCAL_CONFIG_NAME);
    let records = if config.is_file() {
        let contents = read_local_config(&config)?;
        println!("{}:\n", config.display());
        println!("{}", perilune_safety::text::reveal(&contents));
        if !yes && !confirm("Load these settings whenever you are in this directory?")? {
            bail!("nothing was trusted");
        }
        store.allow_reviewed(&target, &contents)?
    } else {
        store.allow(&target)?
    };
    store.save()?;
    for record in records {
        println!("Trusted {:?} {}", record.kind, record.path.display());
    }
    Ok(())
}

fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("run this in a terminal to review it, or pass --yes");
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}
