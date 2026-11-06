//! git subcommands that throw away work: reset --hard, clean, force pushes.

use perilune_config::RuleLevel;

use super::checker::{Checker, Draft, note};
use super::prefix::{Command, is_option};
use super::{Finding, FlagNote, Rule};

/// Global options whose value is the next argument, as in `git -C dir`.
const GLOBAL_WITH_VALUE: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--super-prefix",
    "--config-env",
];

pub(super) fn check(command: &Command, checker: &mut Checker) -> Option<Finding> {
    let (subcommand, args) = subcommand(command.args())?;
    let draft = match subcommand {
        "reset" => reset(args),
        "clean" => clean(args),
        "push" => push(args),
        _ => None,
    }?;
    checker.finish(draft, command.sudo)
}

fn subcommand(args: &[String]) -> Option<(&str, &[String])> {
    let mut iter = args.iter().enumerate();
    while let Some((at, arg)) = iter.next() {
        if GLOBAL_WITH_VALUE.contains(&arg.as_str()) {
            iter.next();
        } else if !is_option(arg) {
            return Some((arg, &args[at + 1..]));
        }
    }
    None
}

fn options(args: &[String]) -> impl Iterator<Item = &str> {
    args.iter()
        .map(String::as_str)
        .take_while(|arg| *arg != "--")
        .filter(|arg| is_option(arg))
}

fn reset(args: &[String]) -> Option<Draft> {
    options(args).any(|arg| arg == "--hard").then(|| {
        Draft::new(
            Rule::GitResetHard,
            "git reset --hard discards uncommitted changes",
        )
        .flags(vec![note(
            "--hard",
            "discards uncommitted changes to tracked files",
        )])
    })
}

#[derive(Default)]
struct CleanFlags {
    force: bool,
    dirs: bool,
    ignored: bool,
    only_ignored: bool,
    dry_run: bool,
}

fn clean(args: &[String]) -> Option<Draft> {
    let mut flags = CleanFlags::default();
    for arg in options(args) {
        match arg.strip_prefix("--") {
            Some("force") => flags.force = true,
            Some("dry-run" | "interactive") => flags.dry_run = true,
            Some(_) => {}
            None => {
                for c in arg.chars().skip(1).take_while(|&c| c != 'e') {
                    match c {
                        'f' => flags.force = true,
                        'd' => flags.dirs = true,
                        'x' => flags.ignored = true,
                        'X' => flags.only_ignored = true,
                        'n' | 'i' => flags.dry_run = true,
                        _ => {}
                    }
                }
            }
        }
    }
    let widened = flags.dirs || flags.ignored || flags.only_ignored;
    if !flags.force || !widened || flags.dry_run {
        return None;
    }
    let notes = [
        (flags.force, "-f", "force: deletes instead of listing"),
        (flags.dirs, "-d", "also removes untracked directories"),
        (
            flags.ignored,
            "-x",
            "also removes ignored files such as build output and local config",
        ),
        (
            flags.only_ignored,
            "-X",
            "removes ignored files such as build output and local config",
        ),
    ];
    let notes: Vec<FlagNote> = notes
        .into_iter()
        .filter(|&(present, _, _)| present)
        .map(|(_, flag, meaning)| note(flag, meaning))
        .collect();
    Some(
        Draft::new(
            Rule::GitClean,
            "git clean permanently deletes untracked files",
        )
        .flags(notes),
    )
}

fn push(args: &[String]) -> Option<Draft> {
    let mut forced = false;
    let mut lease = false;
    let mut notes = Vec::new();
    for arg in args.iter().map(String::as_str) {
        let meaning = match arg {
            "--force" => "overwrites the remote branch, discarding commits that only it has",
            "--mirror" => "makes the remote match this repository, deleting refs it lacks",
            lease_flag if lease_flag.starts_with("--force-with-lease") => {
                lease = true;
                notes.push(note(
                    "--force-with-lease",
                    "overwrites the remote branch only if it has not moved since your last fetch",
                ));
                continue;
            }
            short
                if !short.starts_with("--")
                    && is_option(short)
                    && short
                        .chars()
                        .skip(1)
                        .take_while(|&c| c != 'o')
                        .any(|c| c == 'f') =>
            {
                notes.push(note(
                    "-f",
                    "force: overwrites the remote branch, discarding commits that only it has",
                ));
                forced = true;
                continue;
            }
            refspec if refspec.starts_with('+') => {
                "forces this ref even if remote commits are lost"
            }
            _ => continue,
        };
        forced = true;
        notes.push(note(arg, meaning));
    }
    if forced {
        Some(
            Draft::new(
                Rule::GitForcePush,
                "git push --force rewrites remote history",
            )
            .flags(notes),
        )
    } else if lease {
        let summary = "git push --force-with-lease rewrites remote history unless it moved";
        Some(
            Draft::new(Rule::GitForcePush, summary)
                .flags(notes)
                .cap(RuleLevel::Warn),
        )
    } else {
        None
    }
}
