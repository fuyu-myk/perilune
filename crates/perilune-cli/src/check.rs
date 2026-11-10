//! `peri check`: the destructive-command preview the shell runs when Enter is pressed.
//!
//! Exit status: 0 runs the command, 1 cancels it, 3 moves the targets to the trash
//! instead (their paths are printed to stdout, NUL separated).

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context as _, Result};
use clap::Args;
use perilune_config::{Config, Paths, RuleLevel};
use perilune_safety::lexer::split_line;
use perilune_safety::preview::render;
use perilune_safety::rules::{CommandLine, Context, analyze};
use rustix::termios::{
    InputModes, LocalModes, OptionalActions, QueueSelector, Termios, tcflush, tcgetattr, tcsetattr,
};

const RUN: u8 = 0;
const CANCEL: u8 = 1;
const TRASH: u8 = 3;
/// What `--dry-run` reports for a line that would be previewed.
const WOULD_PREVIEW: u8 = 1;

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// The command line exactly as typed.
    #[arg(long, required_unless_present = "stdin")]
    line: Option<String>,
    /// Read the line (and, unless --segments or --unexpanded, NUL-separated
    /// `line, segment count, counts..., words...`) from stdin, keeping it out of `ps`.
    #[arg(long)]
    stdin: bool,
    /// Print the line's process segments, NUL separated, and exit.
    #[arg(long)]
    segments: bool,
    /// How many expanded words belong to each segment, in order.
    #[arg(long, num_args = 0..)]
    counts: Vec<usize>,
    /// The shell could not expand words, so they are checked as written, and the line
    /// uses POSIX quoting (zsh and similar) rather than fish's.
    #[arg(long)]
    unexpanded: bool,
    /// Show nothing: exit 0 when the line would run as it is, 1 when it would be previewed.
    #[arg(long)]
    dry_run: bool,
    /// Every segment's expanded words, concatenated.
    #[arg(last = true)]
    words: Vec<String>,
}

struct Input {
    line: String,
    counts: Vec<usize>,
    words: Vec<String>,
}

impl Input {
    fn gather(args: &CheckArgs) -> Result<Self> {
        if !args.stdin {
            return Ok(Self {
                line: args.line.clone().unwrap_or_default(),
                counts: args.counts.clone(),
                words: args.words.clone(),
            });
        }
        let mut raw = Vec::new();
        std::io::stdin()
            .read_to_end(&mut raw)
            .context("reading the command line")?;
        if args.segments || args.unexpanded {
            let line = String::from_utf8_lossy(&raw).into_owned();
            return Ok(Self {
                line,
                counts: Vec::new(),
                words: Vec::new(),
            });
        }
        Ok(parse_fields(&raw))
    }
}

/// `line \0 N \0 count_1 .. count_N \0 word ...`, with an optional trailing NUL.
fn parse_fields(raw: &[u8]) -> Input {
    let body = raw.strip_suffix(b"\0").unwrap_or(raw);
    let mut fields = body
        .split(|byte| *byte == 0)
        .map(|field| String::from_utf8_lossy(field).into_owned());
    let line = fields.next().unwrap_or_default();
    let segments: usize = fields
        .next()
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
    let counts = fields
        .by_ref()
        .take(segments)
        .filter_map(|count| count.parse().ok())
        .collect();
    Input {
        line,
        counts,
        words: fields.collect(),
    }
}

pub fn run(paths: &Paths, args: CheckArgs) -> Result<ExitCode> {
    let input = Input::gather(&args)?;
    let line = if args.unexpanded {
        posix_escapes(&input.line)
    } else {
        input.line.clone()
    };
    let lexed = split_line(&line);
    if args.segments {
        let mut stdout = std::io::stdout().lock();
        for segment in lexed.iter().flatten() {
            stdout.write_all(segment.raw.as_bytes())?;
            stdout.write_all(b"\0")?;
        }
        return Ok(ExitCode::from(RUN));
    }

    let config = Config::load(paths).unwrap_or_default();
    if !config.safety.enabled {
        return Ok(ExitCode::from(RUN));
    }
    let (command, note) = match lexed {
        Ok(segments) if args.unexpanded => (CommandLine::unexpanded(segments), None),
        Ok(segments) => {
            match CommandLine::from_parts(segments.clone(), regroup(&input.words, &input.counts)) {
                Ok(command) => (command, None),
                Err(_) => (
                    CommandLine::unexpanded(segments),
                    Some(
                        "The shell and Perilune read this line differently, so it is shown as typed.",
                    ),
                ),
            }
        }
        Err(_) => (
            CommandLine {
                segments: Vec::new(),
            },
            Some("Perilune could not read this line, so it cannot preview what it does."),
        ),
    };
    let mismatch = note.is_some();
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
    if args.dry_run {
        return Ok(ExitCode::from(WOULD_PREVIEW));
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
    if let Some(note) = note {
        write!(tty, "\r\n{note}\r\n")?;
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

/// In POSIX shells a backslash outside quotes makes the next character literal, so
/// `\rm` runs `rm`. The lexer follows fish, where `\r` is a carriage return, so those
/// escapes are resolved first.
fn posix_escapes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    let mut quote = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '\\') => match chars.next() {
                Some(next) if next.is_ascii_alphanumeric() => out.push(next),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            },
            (None, '\'' | '"') => {
                quote = Some(c);
                out.push(c);
            }
            (Some(open), _) if c == open => {
                quote = None;
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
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
    // Raw before the hint shows, so a Ctrl-C pressed as soon as it appears is read as a
    // key rather than sent as an interrupt that would take the line with it.
    let decision = {
        let _mode = TtyMode::raw(tty)?;
        let mut out: &File = tty;
        write!(out, "\r\n{hint} ")?;
        out.flush()?;
        decide(tty, offer_trash)?
    };
    write!(tty, "\r\n")?;
    Ok(decision)
}

/// Reads keys straight from the terminal. Any escape sequence cancels, which also covers
/// Ctrl-C as the kitty keyboard protocol encodes it.
fn decide(mut tty: &File, offer_trash: bool) -> Result<u8> {
    let mut byte = [0u8; 1];
    loop {
        tty.read_exact(&mut byte).context("reading the answer")?;
        match byte[0] {
            b'\r' | b'\n' => return Ok(RUN),
            b't' | b'T' if offer_trash => return Ok(TRASH),
            0x03 | 0x1b | b'n' | b'N' | b'q' => return Ok(CANCEL),
            _ => {}
        }
    }
}

/// Removing `/`, your home or a mount root needs the target typed out.
fn typed(tty: &mut File, target: &str) -> Result<u8> {
    write!(tty, "\r\nType {target} to run it, anything else cancels: ")?;
    tty.flush()?;
    let mut line = String::new();
    {
        let _mode = TtyMode::line(tty)?;
        BufReader::new(tty.try_clone()?).read_line(&mut line)?;
    }
    Ok(if line.trim_end_matches(['\n', '\r']) == target {
        RUN
    } else {
        CANCEL
    })
}

/// Switches the terminal's mode for one question and restores it, dropping any
/// unread input so leftover key bytes never reach the shell.
struct TtyMode<'a> {
    tty: &'a File,
    original: Termios,
}

impl<'a> TtyMode<'a> {
    fn raw(tty: &'a File) -> Result<Self> {
        Self::set(tty, Termios::make_raw)
    }

    fn line(tty: &'a File) -> Result<Self> {
        Self::set(tty, |termios| {
            termios.local_modes |= LocalModes::ICANON | LocalModes::ECHO;
            termios.input_modes |= InputModes::ICRNL;
        })
    }

    fn set(tty: &'a File, change: impl FnOnce(&mut Termios)) -> Result<Self> {
        let original = tcgetattr(tty).context("reading the terminal mode")?;
        let mut adjusted = original.clone();
        change(&mut adjusted);
        tcsetattr(tty, OptionalActions::Now, &adjusted).context("setting the terminal mode")?;
        Ok(Self { tty, original })
    }
}

impl Drop for TtyMode<'_> {
    fn drop(&mut self) {
        if tcflush(self.tty, QueueSelector::IFlush).is_err()
            || tcsetattr(self.tty, OptionalActions::Now, &self.original).is_err()
        {
            eprintln!("peri: could not restore the terminal mode");
        }
    }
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
    fn posix_backslashes_resolve_outside_quotes_only() {
        assert_eq!(posix_escapes("\\rm -rf x"), "rm -rf x");
        assert_eq!(posix_escapes("r\\m x"), "rm x");
        assert_eq!(posix_escapes("echo '\\rm' \"\\n\""), "echo '\\rm' \"\\n\"");
        assert_eq!(posix_escapes("a\\ b"), "a\\ b");
    }

    #[test]
    fn stdin_fields_parse_with_or_without_a_trailing_nul() {
        let input = parse_fields(b"rm -rf a | cat\x002\x003\x001\x00rm\x00-rf\x00a\x00cat\x00");
        assert_eq!(input.line, "rm -rf a | cat");
        assert_eq!(input.counts, vec![3, 1]);
        assert_eq!(input.words, vec!["rm", "-rf", "a", "cat"]);
        let bare = parse_fields(b"ls\x000");
        assert!(bare.counts.is_empty() && bare.words.is_empty());
    }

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
