//! One-shot secrets from the OS keychain, exported for a single command and never typed
//! on a command line, so they never reach history.

use std::io::{BufRead, IsTerminal};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};
use clap::Subcommand;

const SERVICE: &str = "perilune";

#[derive(Debug, Subcommand)]
pub enum SecretCommand {
    /// Store a secret; the value is read from the terminal without echo, or from stdin.
    Set { name: String },
    /// Remove a stored secret.
    Delete { name: String },
}

fn validate(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if !valid {
        bail!("secret names look like environment variables, for example GITHUB_TOKEN");
    }
    Ok(())
}

fn entry(name: &str) -> Result<keyring::Entry> {
    validate(name)?;
    keyring::Entry::new(SERVICE, name).context("opening the keychain")
}

pub fn manage(command: SecretCommand) -> Result<ExitCode> {
    match command {
        SecretCommand::Set { name } => {
            let value = read_value(&name)?;
            entry(&name)?
                .set_password(&value)
                .context("saving to the keychain")?;
            println!("Stored {name}. Use it with: with-secret {name} <command>");
        }
        SecretCommand::Delete { name } => {
            entry(&name)?
                .delete_credential()
                .context("removing from the keychain")?;
            println!("Removed {name}.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn read_value(name: &str) -> Result<String> {
    if std::io::stdin().is_terminal() {
        eprint!("Value for {name}: ");
        crossterm::terminal::enable_raw_mode()?;
        let typed = read_hidden();
        crossterm::terminal::disable_raw_mode()?;
        eprintln!();
        return typed;
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}

fn read_hidden() -> Result<String> {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, read};
    let mut value = String::new();
    loop {
        if let Event::Key(KeyEvent {
            code, modifiers, ..
        }) = read()?
        {
            match code {
                KeyCode::Enter => return Ok(value),
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    bail!("cancelled")
                }
                KeyCode::Backspace => {
                    value.pop();
                }
                KeyCode::Char(c) => value.push(c),
                _ => {}
            }
        }
    }
}

/// Runs `command` with `name` exported from the keychain, returning its exit status.
pub fn run_with(name: &str, command: &[String]) -> Result<ExitCode> {
    let Some((program, args)) = command.split_first() else {
        bail!("give a command to run with the secret")
    };
    let value = entry(name)?.get_password().with_context(|| {
        format!("{name} is not in the keychain; add it with: peri secret set {name}")
    })?;
    let status = Command::new(program)
        .args(args)
        .env(name, value)
        .status()
        .with_context(|| format!("running {program}"))?;
    Ok(ExitCode::from(
        status
            .code()
            .map_or(1, |code| u8::try_from(code).unwrap_or(1)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names_must_look_like_variables() {
        assert!(validate("GITHUB_TOKEN").is_ok());
        assert!(validate("1TOKEN").is_err());
        assert!(validate("TOKEN;rm").is_err());
        assert!(validate("").is_err());
    }
}
