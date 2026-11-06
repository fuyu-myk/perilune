use std::fs;
use std::path::PathBuf;

use super::checker::{Checker, Depth, Draft, note, plural};
use super::prefix::{Command, is_option};
use super::{CommandLine, Finding, FlagNote, Rule, Target};

struct RmArgs<'a> {
    recursive: bool,
    flags: Vec<FlagNote>,
    operands: Vec<&'a str>,
}

fn parse(args: &[String]) -> RmArgs<'_> {
    let (mut recursive, mut force, mut overwrite, mut options_done) = (false, false, false, false);
    let mut operands = Vec::new();
    for arg in args {
        if options_done || !is_option(arg) {
            operands.push(arg.as_str());
        } else if arg == "--" {
            options_done = true;
        } else if let Some(long) = arg.strip_prefix("--") {
            recursive |= long == "recursive";
            force |= long == "force";
        } else {
            recursive |= arg.contains(['r', 'R']);
            force |= arg.contains('f');
            overwrite |= arg.contains('P');
        }
    }
    let flags = [
        (
            recursive,
            "-r",
            "recursive: removes directories and everything in them",
        ),
        (
            force,
            "-f",
            "force: never prompts and ignores missing files",
        ),
        (
            overwrite,
            "-P",
            "overwrites file contents before deleting them",
        ),
    ]
    .into_iter()
    .filter(|&(present, _, _)| present)
    .map(|(_, flag, meaning)| note(flag, meaning))
    .collect();
    RmArgs {
        recursive,
        flags,
        operands,
    }
}

pub(super) fn check(command: &Command, checker: &mut Checker) -> Option<Finding> {
    if !checker.enabled(Rule::Rm) {
        return None;
    }
    let parsed = parse(command.args());
    if parsed.operands.is_empty() {
        return None;
    }
    let depth = if parsed.recursive {
        Depth::Tree
    } else {
        Depth::Entry
    };
    let targets: Vec<Target> = parsed
        .operands
        .iter()
        .map(|operand| checker.target(operand, depth))
        .collect();
    let files: u64 = targets.iter().map(|target| target.files).sum();
    let threshold = u64::try_from(checker.config().rm_file_threshold).unwrap_or(u64::MAX);
    let critical = targets.iter().any(|target| target.critical);
    if !parsed.recursive && !critical && files < threshold {
        return None;
    }
    let count = plural(targets.len() as u64, "target", "targets");
    let summary = if parsed.recursive {
        format!("rm -r removes {count} recursively")
    } else {
        format!("rm removes {count}, {}", plural(files, "file", "files"))
    };
    let draft = Draft::new(Rule::Rm, summary)
        .targets(targets)
        .flags(parsed.flags);
    checker.finish(draft, command.sudo)
}

/// Existing targets of a line that is exactly one `rm` with no wrappers, pipes or redirections.
pub(super) fn trash_candidates(
    line: &CommandLine,
    commands: &[Command],
    checker: &Checker,
) -> Option<Vec<PathBuf>> {
    let ([process], [command]) = (line.segments.as_slice(), commands) else {
        return None;
    };
    let plain = !command.sudo
        && command.name() == Some("rm")
        && command.argv.len() == process.argv.len()
        && process.redirects.is_empty()
        && !process.pipes_to_next;
    if !plain {
        return None;
    }
    let existing: Vec<PathBuf> = parse(command.args())
        .operands
        .iter()
        .map(|operand| checker.resolve(operand))
        .filter(|path| fs::symlink_metadata(path).is_ok())
        .collect();
    (!existing.is_empty()).then_some(existing)
}
