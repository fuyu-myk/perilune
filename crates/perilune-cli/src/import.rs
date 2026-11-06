//! `peri history import`: bring zsh, fish or bash history into the shared store, filtering
//! secrets on the way in exactly as live commands are filtered.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::ValueEnum;
use perilune_config::{Config, Paths};
use perilune_history::{HistoryStore, NewEntry, RecordOutcome, SkipReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Source {
    Zsh,
    Fish,
    Bash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Imported {
    command: String,
    unix_seconds: Option<i64>,
}

pub fn run(paths: &Paths, source: Source, file: Option<PathBuf>) -> Result<ExitCode> {
    let file = match file {
        Some(file) => file,
        None => default_file(source).context("HOME is not set; name the history file")?,
    };
    let bytes = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let entries = match source {
        Source::Zsh => parse_zsh(&text),
        Source::Fish => parse_fish(&text),
        Source::Bash => parse_bash(&text),
    };
    let config = Config::load(paths).unwrap_or_default();
    let store = HistoryStore::open_in(paths)?;
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    let host = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    let (mut saved, mut secrets, mut other) = (0usize, 0usize, 0usize);
    for entry in entries {
        let record = NewEntry {
            command: entry.command,
            cwd: home.clone(),
            started_at: entry.unix_seconds.unwrap_or(0).saturating_mul(1000),
            duration_ms: 0,
            exit_code: None,
            session: None,
            host: host.clone(),
        };
        match store.record(&record, &config.history)? {
            RecordOutcome::Saved => saved += 1,
            RecordOutcome::Skipped(SkipReason::Secret(_)) => secrets += 1,
            RecordOutcome::Skipped(_) => other += 1,
        }
    }
    println!(
        "Imported {saved} commands from {}; kept out {secrets} that look like secrets and {other} others.",
        file.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn default_file(source: Source) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(match source {
        Source::Zsh => {
            std::env::var_os("HISTFILE").map_or_else(|| home.join(".zsh_history"), PathBuf::from)
        }
        Source::Fish => std::env::var_os("XDG_DATA_HOME")
            .map_or_else(|| home.join(".local/share"), PathBuf::from)
            .join("fish/fish_history"),
        Source::Bash => home.join(".bash_history"),
    })
}

/// Plain lines, or extended `: <start>:<duration>;<command>` entries; a trailing
/// backslash continues a command on the next line.
fn parse_zsh(text: &str) -> Vec<Imported> {
    let mut entries = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let (unix_seconds, mut command) = match line
            .strip_prefix(": ")
            .and_then(|rest| rest.split_once(';'))
        {
            Some((meta, command)) => (
                meta.split(':')
                    .next()
                    .and_then(|start| start.trim().parse().ok()),
                command.to_owned(),
            ),
            None => (None, line.to_owned()),
        };
        while command.ends_with('\\') {
            command.pop();
            command.push('\n');
            match lines.next() {
                Some(next) => command.push_str(next),
                None => break,
            }
        }
        if !command.trim().is_empty() {
            entries.push(Imported {
                command,
                unix_seconds,
            });
        }
    }
    entries
}

/// fish's YAML-like format: `- cmd: <escaped>` followed by `  when: <unix seconds>`.
fn parse_fish(text: &str) -> Vec<Imported> {
    let mut entries: Vec<Imported> = Vec::new();
    for line in text.lines() {
        if let Some(command) = line.strip_prefix("- cmd: ") {
            entries.push(Imported {
                command: unescape_fish(command),
                unix_seconds: None,
            });
        } else if let Some(when) = line.trim_start().strip_prefix("when: ")
            && let Some(last) = entries.last_mut()
        {
            last.unix_seconds = when.trim().parse().ok();
        }
    }
    entries
}

fn unescape_fish(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// One command per line, optionally preceded by `#<unix seconds>` lines.
fn parse_bash(text: &str) -> Vec<Imported> {
    let mut entries = Vec::new();
    let mut pending_time = None;
    for line in text.lines() {
        if let Some(stamp) = line
            .strip_prefix('#')
            .and_then(|rest| rest.parse::<i64>().ok())
        {
            pending_time = Some(stamp);
            continue;
        }
        if !line.trim().is_empty() {
            entries.push(Imported {
                command: line.to_owned(),
                unix_seconds: pending_time.take(),
            });
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_extended_history_and_continuations() {
        let text = ": 1700000000:0;git status\n: 1700000005:2;echo one\\\ntwo\nls\n";
        let entries = parse_zsh(text);
        assert_eq!(
            entries[0],
            Imported {
                command: "git status".into(),
                unix_seconds: Some(1_700_000_000)
            }
        );
        assert_eq!(entries[1].command, "echo one\ntwo");
        assert_eq!(
            entries[2],
            Imported {
                command: "ls".into(),
                unix_seconds: None
            }
        );
    }

    #[test]
    fn fish_entries_unescape_and_keep_times() {
        let text = "- cmd: echo a\\nb\n  when: 1700000000\n  paths:\n    - b\n- cmd: ls \\\\tmp\n  when: 1700000010\n";
        let entries = parse_fish(text);
        assert_eq!(
            entries[0],
            Imported {
                command: "echo a\nb".into(),
                unix_seconds: Some(1_700_000_000)
            }
        );
        assert_eq!(entries[1].command, "ls \\tmp");
    }

    #[test]
    fn bash_timestamps_attach_to_the_next_command() {
        let entries = parse_bash("#1700000000\nmake\nls\n");
        assert_eq!(entries[0].unix_seconds, Some(1_700_000_000));
        assert_eq!(entries[1].unix_seconds, None);
    }
}
