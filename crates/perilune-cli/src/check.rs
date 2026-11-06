//! `peri check`: the destructive-command preview the shell runs when Enter is pressed.
//!
//! Exit status: 0 runs the command, 1 cancels it, 3 moves the targets to the trash
//! instead (their paths are printed to stdout, NUL separated).

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context as _, Result};
use clap::Args;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, read};
use perilune_config::{Config, Paths, RuleLevel};
use perilune_safety::lexer::split_line;
use perilune_safety::preview::render;
use perilune_safety::rules::{CommandLine, Context, analyze};

const RUN: u8 = 0;
const CANCEL: u8 = 1;
const TRASH: u8 = 3;

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// The command line exactly as typed.
    #[arg(long)]
    line: String,
    /// Print the line's process segments, NUL separated, and exit.
    #[arg(long)]
    segments: bool,
    /// How many expanded words belong to each segment, in order.
    #[arg(long, num_args = 0..)]
    counts: Vec<usize>,
    /// The shell could not expand words; check the words as written.
    #[arg(long)]
    unexpanded: bool,
    /// Every segment's expanded words, concatenated.
    #[arg(last = true)]
    words: Vec<String>,
}

pub fn run(paths: &Paths, args: CheckArgs) -> Result<ExitCode> {
    let Ok(segments) = split_line(&args.line) else {
        return Ok(ExitCode::from(RUN));
    };
    if args.segments {
        let mut stdout = std::io::stdout().lock();
        for segment in &segments {
            stdout.write_all(segment.raw.as_bytes())?;
            stdout.write_all(b"\0")?;
        }
        return Ok(ExitCode::from(RUN));
    }

    let config = Config::load(paths).unwrap_or_default();
    if !config.safety.enabled {
        return Ok(ExitCode::from(RUN));
    }
    let (command, mismatch) = if args.unexpanded {
        (CommandLine::unexpanded(segments), false)
    } else {
        match CommandLine::from_parts(segments.clone(), regroup(&args.words, &args.counts)) {
            Ok(command) => (command, false),
            Err(_) => (CommandLine::unexpanded(segments), true),
        }
    };
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let project_root = perilune_prompt::find_repo(&cwd).map(|repo| repo.root);
    let analysis = analyze(
        &command,
        &Context {
            cwd,
            home,
            project_root,
        },
        &config.safety,
    );
    let level = if mismatch {
        RuleLevel::Confirm
    } else {
        analysis.level()
    };
    if analysis.findings.is_empty() && !mismatch || level == RuleLevel::Off {
        return Ok(ExitCode::from(RUN));
    }

    let mut tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .context("opening the terminal")?;
    let color = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    write!(
        tty,
        "\r\n{}",
        render(&analysis, color).replace('\n', "\r\n")
    )?;
    if mismatch {
        write!(
            tty,
            "\r\nThe shell and Perilune read this line differently, so it is shown as typed.\r\n"
        )?;
    }
    if level == RuleLevel::Warn {
        write!(tty, "\r\n")?;
        return Ok(ExitCode::from(RUN));
    }
    let trash = analysis.trash_targets().filter(|_| config.safety.trash);
    let decision = match analysis.typed_confirmation() {
        Some(target) => typed(&mut tty, &target)?,
        None => keypress(&mut tty, trash.is_some())?,
    };
    if decision == TRASH
        && let Some(targets) = trash
    {
        let mut stdout = std::io::stdout().lock();
        for target in targets {
            stdout.write_all(target.as_os_str().as_encoded_bytes())?;
            stdout.write_all(b"\0")?;
        }
    }
    Ok(ExitCode::from(decision))
}

fn regroup(words: &[String], counts: &[usize]) -> Vec<Vec<String>> {
    let mut rest = words;
    let mut groups = Vec::with_capacity(counts.len());
    for &count in counts {
        let take = count.min(rest.len());
        groups.push(rest[..take].to_vec());
        rest = &rest[take..];
    }
    if !rest.is_empty() {
        groups.push(rest.to_vec());
    }
    groups
}

fn keypress(tty: &mut File, offer_trash: bool) -> Result<u8> {
    let hint = if offer_trash {
        "Enter runs it, t moves to the trash, Ctrl-C cancels"
    } else {
        "Enter runs it, Ctrl-C cancels"
    };
    write!(tty, "\r\n{hint} ")?;
    tty.flush()?;
    crossterm::terminal::enable_raw_mode()?;
    let decision = loop {
        let Event::Key(KeyEvent {
            code, modifiers, ..
        }) = read()?
        else {
            continue;
        };
        match code {
            KeyCode::Enter => break RUN,
            KeyCode::Char('t' | 'T') if offer_trash => break TRASH,
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => break CANCEL,
            KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q') => break CANCEL,
            _ => {}
        }
    };
    crossterm::terminal::disable_raw_mode()?;
    write!(tty, "\r\n")?;
    Ok(decision)
}

/// Removing `/`, your home or a mount root needs the target typed out.
fn typed(tty: &mut File, target: &str) -> Result<u8> {
    write!(tty, "\r\nType {target} to run it, anything else cancels: ")?;
    tty.flush()?;
    let mut line = String::new();
    BufReader::new(tty.try_clone()?).read_line(&mut line)?;
    Ok(if line.trim_end_matches(['\n', '\r']) == target {
        RUN
    } else {
        CANCEL
    })
}

/// `peri trash`: move paths to the system trash instead of deleting them.
pub fn trash(paths: &[PathBuf]) -> Result<ExitCode> {
    trash::delete_all(paths).context("moving to the trash")?;
    let noun = if paths.len() == 1 { "item" } else { "items" };
    println!("Moved {} {noun} to the trash.", paths.len());
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_regrouped_by_counts() {
        let words: Vec<String> = ["rm", "-rf", "a", "echo", "hi"].map(String::from).into();
        assert_eq!(
            regroup(&words, &[3, 2]),
            vec![vec!["rm", "-rf", "a"], vec!["echo", "hi"]]
        );
    }

    #[test]
    fn extra_words_become_their_own_group_so_counts_cannot_hide_them() {
        let words: Vec<String> = ["rm", "-rf", "/"].map(String::from).into();
        let groups = regroup(&words, &[1]);
        assert_eq!(
            groups.len(),
            2,
            "a mismatch is detected instead of dropping words"
        );
    }
}
