use std::fs;
use std::path::Path;

use super::checker::{Checker, Depth, Draft, note, plural};
use super::{Finding, Process, Rule, Target};
use crate::lexer::RedirectKind;

/// `>` or `&>` onto an existing, non-empty regular file outside /dev.
/// The shell opens the file itself, so `sudo` in front of the command does not apply.
pub(super) fn check(process: &Process, checker: &mut Checker) -> Option<Finding> {
    if !checker.enabled(Rule::RedirectOverwrite) {
        return None;
    }
    let overwritten: Vec<&str> = process
        .redirects
        .iter()
        .filter(|redirect| {
            matches!(redirect.kind, RedirectKind::Write | RedirectKind::WriteAll)
                && !redirect.noclobber
        })
        .map(|redirect| redirect.target.as_str())
        .filter(|target| {
            let path = checker.resolve(target);
            !path.starts_with(Path::new("/dev"))
                && fs::metadata(&path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        })
        .collect();
    if overwritten.is_empty() {
        return None;
    }
    let targets: Vec<Target> = overwritten
        .into_iter()
        .map(|target| checker.target(target, Depth::Entry))
        .collect();
    let summary = format!(
        "> overwrites {}",
        plural(targets.len() as u64, "existing file", "existing files")
    );
    let flags = vec![note(
        ">",
        "replaces the file's contents; >> appends and >? refuses to overwrite",
    )];
    checker.finish(
        Draft::new(Rule::RedirectOverwrite, summary)
            .targets(targets)
            .flags(flags),
        false,
    )
}
