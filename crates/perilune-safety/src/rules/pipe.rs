//! Downloads that are executed straight away: `curl x | sh`, `bash -c "$(curl x)"`,
//! `source (curl x | psub)`.

use super::checker::{Checker, Draft, note};
use super::prefix::{self, Command, basename, is_option};
use super::{CommandLine, Finding, Rule};
use crate::lexer;

const DOWNLOADERS: &[&str] = &[
    "curl", "wget", "fetch", "http", "https", "xh", "xhs", "aria2c",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "ksh"];
const INTERPRETERS: &[&str] = &[
    "python",
    "perl",
    "ruby",
    "node",
    "php",
    "pwsh",
    "osascript",
    "source",
    ".",
    "eval",
];
/// Options that give a non-shell interpreter its program, leaving stdin as data.
const PROGRAM_OPTIONS: &[&str] = &["-c", "-m", "-e", "-E", "-r"];
const MAX_DEPTH: usize = 3;

struct Detected {
    downloader: String,
    interpreter: String,
    sudo: bool,
    piped: bool,
}

pub(crate) fn pipes_download_to_shell(line: &CommandLine) -> bool {
    let commands: Vec<Command> = line
        .segments
        .iter()
        .map(|process| prefix::strip(&process.argv))
        .collect();
    detect(line, &commands, 0).is_some()
}

pub(super) fn check(
    line: &CommandLine,
    commands: &[Command],
    checker: &Checker,
) -> Option<Finding> {
    let found = detect(line, commands, 0)?;
    let summary = if found.piped {
        format!(
            "pipes a download from {} into {}",
            found.downloader, found.interpreter
        )
    } else {
        format!(
            "{} runs code downloaded by {}",
            found.interpreter, found.downloader
        )
    };
    let flags = vec![note(
        &found.interpreter,
        "runs whatever the server sends, without showing it first",
    )];
    checker.finish(
        Draft::new(Rule::PipeToShell, summary).flags(flags),
        found.sudo,
    )
}

fn detect(line: &CommandLine, commands: &[Command], depth: usize) -> Option<Detected> {
    piped_into_interpreter(line, commands)
        .or_else(|| substituted_into_interpreter(line, commands))
        .or_else(|| nested_script(commands, depth))
}

fn is_downloader(name: &str) -> bool {
    DOWNLOADERS.contains(&name)
}

fn is_interpreter(name: &str) -> bool {
    let unversioned = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    [name, unversioned]
        .iter()
        .any(|candidate| SHELLS.contains(candidate) || INTERPRETERS.contains(candidate))
}

fn piped_into_interpreter(line: &CommandLine, commands: &[Command]) -> Option<Detected> {
    commands.iter().enumerate().find_map(|(at, command)| {
        let downloader = command.name().filter(|name| is_downloader(name))?;
        let piped = line.segments[at..]
            .iter()
            .take_while(|process| process.pipes_to_next)
            .count();
        let downstream = commands.get(at + 1..(at + 1 + piped).min(commands.len()))?;
        let interpreter = downstream.iter().find(|next| {
            next.name().is_some_and(is_interpreter) && reads_program_from_stdin(next)
        })?;
        Some(Detected {
            downloader: downloader.to_string(),
            interpreter: interpreter.name()?.to_string(),
            sudo: interpreter.sudo,
            piped: true,
        })
    })
}

/// No script operand and no inline program, so the interpreter runs what arrives on stdin.
fn reads_program_from_stdin(command: &Command) -> bool {
    let shell = command.name().is_some_and(|name| SHELLS.contains(&name));
    for arg in command.args() {
        match arg.as_str() {
            "-" | "/dev/stdin" | "/dev/fd/0" => return true,
            "-s" if shell => return true,
            "--" => continue,
            option if is_option(option) => {
                if takes_inline_program(option, shell) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

fn takes_inline_program(option: &str, shell: bool) -> bool {
    if shell {
        !option.starts_with("--") && option.ends_with('c')
    } else {
        PROGRAM_OPTIONS.contains(&option)
    }
}

fn substituted_into_interpreter(line: &CommandLine, commands: &[Command]) -> Option<Detected> {
    line.segments
        .iter()
        .zip(commands)
        .find_map(|(process, command)| {
            let interpreter = command.name().filter(|name| is_interpreter(name))?;
            let words = process
                .raw_words
                .iter()
                .chain(&process.argv)
                .chain(process.redirects.iter().map(|redirect| &redirect.target));
            let downloader = words.into_iter().find_map(|word| downloaded_in(word))?;
            Some(Detected {
                downloader: downloader.to_string(),
                interpreter: interpreter.to_string(),
                sudo: command.sudo,
                piped: false,
            })
        })
}

/// The downloader run by a command substitution inside `word`, as in `$(curl x)` or `` `wget y` ``.
fn downloaded_in(word: &str) -> Option<&str> {
    word.match_indices(['(', '`']).find_map(|(at, _)| {
        let program = word[at + 1..]
            .trim_start()
            .split(|c: char| c.is_whitespace() || matches!(c, ')' | '|' | ';' | '`'))
            .next()?;
        let name = basename(program);
        is_downloader(name).then_some(name)
    })
}

/// `sh -c "curl x | sh"`: the inline script is itself checked.
fn nested_script(commands: &[Command], depth: usize) -> Option<Detected> {
    if depth >= MAX_DEPTH {
        return None;
    }
    commands.iter().find_map(|command| {
        let name = command.name()?;
        if !SHELLS.contains(&name) {
            return None;
        }
        let args = command.args();
        let flag = args
            .iter()
            .position(|arg| is_option(arg) && takes_inline_program(arg, true))?;
        let script = args.get(flag + 1)?;
        let segments = lexer::split_line(script).ok()?;
        let inner = CommandLine::unexpanded(segments);
        let inner_commands: Vec<Command> = inner
            .segments
            .iter()
            .map(|process| prefix::strip(&process.argv))
            .collect();
        detect(&inner, &inner_commands, depth + 1).map(|found| Detected {
            sudo: found.sudo || command.sudo,
            ..found
        })
    })
}
