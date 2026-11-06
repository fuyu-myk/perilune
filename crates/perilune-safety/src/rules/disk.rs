//! Rules for commands that erase whole devices or many files at once: dd, mkfs, find.

use super::checker::{Checker, Depth, Draft, note, plural};
use super::prefix::{Command, basename, is_option};
use super::{Finding, Rule, Target};

const DISKUTIL_ERASE: &[&str] = &[
    "eraseDisk",
    "eraseVolume",
    "partitionDisk",
    "zeroDisk",
    "randomDisk",
    "secureErase",
    "reformat",
    "deleteContainer",
    "deleteVolume",
];

/// find options that come before the starting paths.
const FIND_LEADING: &[&str] = &["-H", "-L", "-P", "-E", "-X", "-d", "-s", "-x"];

pub(super) fn is_formatter(name: &str) -> bool {
    name == "mkfs" || name.starts_with("mkfs.") || name.starts_with("newfs") || name == "diskutil"
}

pub(super) fn check_format(command: &Command, checker: &mut Checker) -> Option<Finding> {
    if !checker.enabled(Rule::Mkfs) {
        return None;
    }
    let name = command.name()?;
    let args = command.args();
    let device = args.last().filter(|arg| !is_option(arg));
    let draft = if name == "diskutil" {
        let verb = args.iter().find_map(|arg| {
            DISKUTIL_ERASE
                .iter()
                .find(|verb| verb.eq_ignore_ascii_case(arg))
        })?;
        let what = device
            .filter(|device| !verb.eq_ignore_ascii_case(device))
            .map_or("a disk", String::as_str);
        Draft::new(Rule::Mkfs, format!("diskutil {verb} erases {what}"))
    } else {
        let targets: Vec<Target> = device
            .map(|device| checker.target(device, Depth::Entry))
            .into_iter()
            .collect();
        let what = device.map_or("a device", String::as_str);
        Draft::new(
            Rule::Mkfs,
            format!("{name} formats {what}, erasing everything on it"),
        )
        .targets(targets)
    };
    checker.finish(draft, command.sudo)
}

pub(super) fn check_dd(command: &Command, checker: &mut Checker) -> Option<Finding> {
    if !checker.enabled(Rule::Dd) {
        return None;
    }
    let output = command
        .args()
        .iter()
        .find_map(|arg| arg.strip_prefix("of="))?;
    let target = checker.target(output, Depth::Entry);
    let draft = Draft::new(Rule::Dd, format!("dd writes over {output}"))
        .targets(vec![target])
        .flags(vec![note(
            "of=",
            "output: overwritten block by block, with no undo",
        )]);
    checker.finish(draft, command.sudo)
}

pub(super) fn check_find(command: &Command, checker: &mut Checker) -> Option<Finding> {
    if !checker.enabled(Rule::FindDelete) {
        return None;
    }
    let mut iter = command.args().iter().peekable();
    let mut roots: Vec<&str> = Vec::new();
    while let Some(arg) = iter.peek() {
        if FIND_LEADING.contains(&arg.as_str()) || arg.starts_with("-O") {
            iter.next();
        } else if *arg == "-f" {
            iter.next();
            roots.extend(iter.next().map(String::as_str));
        } else {
            break;
        }
    }
    while let Some(root) = iter.next_if(|arg| !arg.starts_with('-') && *arg != "(" && *arg != "!") {
        roots.push(root);
    }
    let expression: Vec<&String> = iter.collect();
    let deletes = expression.iter().any(|arg| *arg == "-delete");
    let runs_rm = expression
        .windows(2)
        .any(|pair| matches!(pair[0].as_str(), "-exec" | "-execdir") && basename(pair[1]) == "rm");
    if !deletes && !runs_rm {
        return None;
    }
    if roots.is_empty() {
        roots.push(".");
    }
    let targets: Vec<Target> = roots
        .into_iter()
        .map(|root| checker.target(root, Depth::Tree))
        .collect();
    let mut flags = Vec::new();
    if deletes {
        flags.push(note("-delete", "deletes every match without asking"));
    }
    if runs_rm {
        flags.push(note("-exec rm", "runs rm on every match"));
    }
    let how = if deletes { "-delete" } else { "-exec rm" };
    let summary = format!(
        "find {how} removes matches under {}",
        plural(targets.len() as u64, "path", "paths")
    );
    let draft = Draft::new(Rule::FindDelete, summary)
        .targets(targets)
        .flags(flags);
    checker.finish(draft, command.sudo)
}
