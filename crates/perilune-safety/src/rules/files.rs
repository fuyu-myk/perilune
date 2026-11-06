//! Rules for commands that overwrite or alter existing files: mv, cp, chmod, chown, truncate.

use std::fs;
use std::path::{Path, PathBuf};

use super::checker::{Checker, Depth, Draft, note, plural};
use super::prefix::{Command, is_option};
use super::{Finding, Rule, Target};

/// chmod letters that are options rather than parts of a mode such as `-x`.
const CHMOD_OPTIONS: &str = "RHLPfhvcECNiI";

struct MoveArgs<'a> {
    protected: bool,
    force: bool,
    target_dir: Option<&'a str>,
    operands: Vec<&'a str>,
}

fn parse_move(args: &[String]) -> MoveArgs<'_> {
    let mut parsed = MoveArgs {
        protected: false,
        force: false,
        target_dir: None,
        operands: Vec::new(),
    };
    let mut options_done = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if options_done || !is_option(arg) {
            parsed.operands.push(arg);
        } else if arg == "--" {
            options_done = true;
        } else if let Some(long) = arg.strip_prefix("--") {
            match long.split_once('=') {
                Some(("target-directory", dir)) => parsed.target_dir = Some(dir),
                _ => match long {
                    "no-clobber" | "interactive" => parsed.protected = true,
                    "force" => (parsed.protected, parsed.force) = (false, true),
                    "target-directory" => parsed.target_dir = iter.next().map(String::as_str),
                    _ => {}
                },
            }
        } else {
            let cluster = &arg[1..];
            for (at, c) in cluster.char_indices() {
                let rest = &cluster[at + c.len_utf8()..];
                match c {
                    'n' | 'i' => parsed.protected = true,
                    'f' => (parsed.protected, parsed.force) = (false, true),
                    't' => {
                        parsed.target_dir = if rest.is_empty() {
                            iter.next().map(String::as_str)
                        } else {
                            Some(rest)
                        };
                        break;
                    }
                    'S' => {
                        if rest.is_empty() {
                            iter.next();
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    parsed
}

/// mv and cp: an existing destination, or a same-named entry inside a destination directory.
pub(super) fn check_move(command: &Command, checker: &mut Checker, rule: Rule) -> Option<Finding> {
    if !checker.enabled(rule) {
        return None;
    }
    let parsed = parse_move(command.args());
    if parsed.protected {
        return None;
    }
    let (sources, dest) = match parsed.target_dir {
        Some(dir) => (parsed.operands.as_slice(), dir),
        None => match parsed.operands.split_last() {
            Some((dest, sources)) if !sources.is_empty() => (sources, *dest),
            _ => return None,
        },
    };
    let dest_path = checker.resolve(dest);
    let overwritten: Vec<(String, PathBuf)> = if dest_path.is_dir() {
        sources
            .iter()
            .filter_map(|source| entry_inside(checker, source, dest, &dest_path))
            .collect()
    } else if parsed.target_dir.is_none()
        && sources.len() == 1
        && fs::symlink_metadata(&dest_path).is_ok()
    {
        vec![(dest.to_string(), dest_path)]
    } else {
        Vec::new()
    };
    if overwritten.is_empty() {
        return None;
    }
    let targets: Vec<Target> = overwritten
        .into_iter()
        .map(|(shown, path)| checker.describe(&shown, path, Depth::Entry))
        .collect();
    let summary = format!(
        "{} overwrites {}",
        rule.name(),
        plural(targets.len() as u64, "existing entry", "existing entries")
    );
    let flags = if parsed.force {
        vec![note("-f", "force: replaces files without asking")]
    } else {
        Vec::new()
    };
    checker.finish(
        Draft::new(rule, summary).targets(targets).flags(flags),
        command.sudo,
    )
}

fn entry_inside(
    checker: &Checker,
    source: &str,
    dest: &str,
    dest_path: &Path,
) -> Option<(String, PathBuf)> {
    let name = Path::new(source).file_name()?;
    let entry = dest_path.join(name);
    let is_itself = checker.resolve(source) == entry;
    if is_itself || fs::symlink_metadata(&entry).is_err() {
        return None;
    }
    let shown = format!("{}/{}", dest.trim_end_matches('/'), name.to_string_lossy());
    Some((shown, entry))
}

/// chmod -R and chown -R.
pub(super) fn check_recursive_mode(
    command: &Command,
    checker: &mut Checker,
    rule: Rule,
) -> Option<Finding> {
    if !checker.enabled(rule) {
        return None;
    }
    let (mut recursive, mut reference, mut options_done) = (false, false, false);
    let mut operands = Vec::new();
    for arg in command.args() {
        let is_flag = !options_done
            && is_option(arg)
            && (rule == Rule::Chown
                || arg.starts_with("--")
                || arg[1..].chars().all(|c| CHMOD_OPTIONS.contains(c)));
        if !is_flag {
            operands.push(arg.as_str());
        } else if arg == "--" {
            options_done = true;
        } else if let Some(long) = arg.strip_prefix("--") {
            recursive |= long == "recursive";
            reference |= long.starts_with("reference");
        } else {
            recursive |= arg.contains('R');
        }
    }
    let (setting, paths) = match (reference, operands.split_first()) {
        (true, _) => (None, operands.as_slice()),
        (false, Some((setting, paths))) => (Some(*setting), paths),
        (false, None) => return None,
    };
    if !recursive || paths.is_empty() {
        return None;
    }
    let targets: Vec<Target> = paths
        .iter()
        .map(|path| checker.target(path, Depth::Tree))
        .collect();
    let count = plural(targets.len() as u64, "target", "targets");
    let summary = match (rule, setting) {
        (Rule::Chown, Some(owner)) => format!("chown -R gives {count} to {owner} recursively"),
        (_, Some(mode)) => format!("chmod -R sets mode {mode} on {count} recursively"),
        (_, None) => format!("{} -R changes {count} recursively", rule.name()),
    };
    let flags = vec![note(
        "-R",
        "recursive: applies to every file and directory inside",
    )];
    checker.finish(
        Draft::new(rule, summary).targets(targets).flags(flags),
        command.sudo,
    )
}

pub(super) fn check_truncate(command: &Command, checker: &mut Checker) -> Option<Finding> {
    if !checker.enabled(Rule::Truncate) {
        return None;
    }
    let (mut sized, mut options_done) = (false, false);
    let mut operands = Vec::new();
    let mut iter = command.args().iter();
    while let Some(arg) = iter.next() {
        if options_done || !is_option(arg) {
            operands.push(arg.as_str());
        } else if arg == "--" {
            options_done = true;
        } else if let Some(long) = arg.strip_prefix("--") {
            sized |= long.starts_with("size");
            if matches!(long, "size" | "reference") {
                iter.next();
            }
        } else if let Some(at) = arg.find(['s', 'r']) {
            sized |= arg[at..].starts_with('s');
            if at + 1 == arg.len() {
                iter.next();
            }
        }
    }
    let existing: Vec<&str> = operands
        .into_iter()
        .filter(|operand| checker.resolve(operand).is_file())
        .collect();
    let targets: Vec<Target> = existing
        .into_iter()
        .map(|operand| checker.target(operand, Depth::Entry))
        .collect();
    if targets.is_empty() {
        return None;
    }
    let summary = format!(
        "truncate resizes {}",
        plural(targets.len() as u64, "existing file", "existing files")
    );
    let flags = if sized {
        vec![note("-s", "size: cuts or extends each file to this size")]
    } else {
        Vec::new()
    };
    checker.finish(
        Draft::new(Rule::Truncate, summary)
            .targets(targets)
            .flags(flags),
        command.sudo,
    )
}
