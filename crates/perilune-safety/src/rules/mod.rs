//! Destructive-command rules, applied to a command line fish has already expanded.

mod checker;
mod disk;
mod files;
mod git;
mod paths;
mod pipe;
mod prefix;
mod redirect;
mod rm;

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use perilune_config::{RuleLevel, SafetyConfig, SafetyRules};

use crate::lexer::{Redirect, Segment};
use checker::Checker;
use prefix::Command;

pub(crate) use pipe::pipes_download_to_shell;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    /// Arguments after fish expanded variables, globs and `~`.
    pub argv: Vec<String>,
    pub redirects: Vec<Redirect>,
    pub pipes_to_next: bool,
    /// Words as written, for patterns expansion would hide such as `(curl ...)`.
    pub raw_words: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandLine {
    pub segments: Vec<Process>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the shell expanded {expanded} command segments but the line has {lexed}")]
pub struct MismatchError {
    pub lexed: usize,
    pub expanded: usize,
}

impl CommandLine {
    /// Pairs each lexed segment with the argv fish expanded for it.
    pub fn from_parts(
        segments: Vec<Segment>,
        expanded: Vec<Vec<String>>,
    ) -> Result<CommandLine, MismatchError> {
        if segments.len() != expanded.len() {
            return Err(MismatchError {
                lexed: segments.len(),
                expanded: expanded.len(),
            });
        }
        let segments = segments
            .into_iter()
            .zip(expanded)
            .map(|(segment, argv)| Process {
                argv,
                redirects: segment.redirects,
                pipes_to_next: segment.pipes_to_next,
                raw_words: segment.words,
            })
            .collect();
        Ok(CommandLine { segments })
    }

    /// Uses the lexed words as argv, for text no shell has expanded (pastes, tests).
    pub fn unexpanded(segments: Vec<Segment>) -> CommandLine {
        let expanded = segments.iter().map(|s| s.words.clone()).collect();
        Self::from_parts(segments, expanded).expect("one argv per segment by construction")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub project_root: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rule {
    Rm,
    Mv,
    Cp,
    Chmod,
    Chown,
    Dd,
    Mkfs,
    FindDelete,
    Truncate,
    GitResetHard,
    GitClean,
    GitForcePush,
    PipeToShell,
    RedirectOverwrite,
}

impl Rule {
    pub fn configured(self, rules: &SafetyRules) -> RuleLevel {
        match self {
            Rule::Rm => rules.rm,
            Rule::Mv => rules.mv,
            Rule::Cp => rules.cp,
            Rule::Chmod => rules.chmod,
            Rule::Chown => rules.chown,
            Rule::Dd => rules.dd,
            Rule::Mkfs => rules.mkfs,
            Rule::FindDelete => rules.find_delete,
            Rule::Truncate => rules.truncate,
            Rule::GitResetHard => rules.git_reset_hard,
            Rule::GitClean => rules.git_clean,
            Rule::GitForcePush => rules.git_force_push,
            Rule::PipeToShell => rules.pipe_to_shell,
            Rule::RedirectOverwrite => rules.redirect_overwrite,
        }
    }

    /// The config key for this rule.
    pub fn name(self) -> &'static str {
        match self {
            Rule::Rm => "rm",
            Rule::Mv => "mv",
            Rule::Cp => "cp",
            Rule::Chmod => "chmod",
            Rule::Chown => "chown",
            Rule::Dd => "dd",
            Rule::Mkfs => "mkfs",
            Rule::FindDelete => "find_delete",
            Rule::Truncate => "truncate",
            Rule::GitResetHard => "git_reset_hard",
            Rule::GitClean => "git_clean",
            Rule::GitForcePush => "git_force_push",
            Rule::PipeToShell => "pipe_to_shell",
            Rule::RedirectOverwrite => "redirect_overwrite",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    File,
    Directory,
    Symlink,
    Missing,
    Device,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The argument as the command received it.
    pub shown: String,
    pub resolved: PathBuf,
    pub kind: TargetKind,
    /// Non-directory entries affected, counting the target itself.
    pub files: u64,
    pub bytes: u64,
    /// The walk stopped early or could not read everything; counts are a lower bound.
    pub truncated: bool,
    pub outside_project: bool,
    /// `/`, the home directory or a mount root.
    pub critical: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagNote {
    pub flag: String,
    pub meaning: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: Rule,
    pub level: RuleLevel,
    pub summary: String,
    pub targets: Vec<Target>,
    pub flags: Vec<FlagNote>,
    pub sudo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Analysis {
    pub findings: Vec<Finding>,
    trash: Option<Vec<PathBuf>>,
}

pub(crate) fn rank(level: RuleLevel) -> u8 {
    match level {
        RuleLevel::Off => 0,
        RuleLevel::Warn => 1,
        RuleLevel::Confirm => 2,
    }
}

impl Analysis {
    /// The strictest level among the findings; `Off` when nothing matched.
    pub fn level(&self) -> RuleLevel {
        self.findings
            .iter()
            .map(|finding| finding.level)
            .max_by_key(|&level| rank(level))
            .unwrap_or(RuleLevel::Off)
    }

    /// Text the user must type to proceed, when a critical path is involved.
    pub fn typed_confirmation(&self) -> Option<String> {
        self.findings
            .iter()
            .flat_map(|finding| &finding.targets)
            .find(|target| target.critical)
            .map(|target| target.shown.clone())
    }

    /// Existing targets of a line that is one plain `rm`, which could go to the trash instead.
    pub fn trash_targets(&self) -> Option<Vec<PathBuf>> {
        self.trash.clone()
    }
}

pub fn analyze(line: &CommandLine, ctx: &Context, config: &SafetyConfig) -> Analysis {
    if !config.enabled {
        return Analysis::default();
    }
    let mut checker = Checker::new(ctx, config);
    let commands: Vec<Command> = line
        .segments
        .iter()
        .map(|process| prefix::strip(&process.argv))
        .collect();
    let mut findings: Vec<Finding> = line
        .segments
        .iter()
        .zip(&commands)
        .flat_map(|(process, command)| {
            let found = check_command(command, &mut checker);
            let redirected = redirect::check(process, &mut checker);
            found.into_iter().chain(redirected)
        })
        .collect();
    findings.extend(pipe::check(line, &commands, &checker));
    let trash = rm::trash_candidates(line, &commands, &checker);
    Analysis { findings, trash }
}

fn check_command(command: &Command, checker: &mut Checker) -> Option<Finding> {
    let name = command.name()?;
    match name {
        "rm" => rm::check(command, checker),
        "mv" => files::check_move(command, checker, Rule::Mv),
        "cp" => files::check_move(command, checker, Rule::Cp),
        "chmod" => files::check_recursive_mode(command, checker, Rule::Chmod),
        "chown" => files::check_recursive_mode(command, checker, Rule::Chown),
        "truncate" => files::check_truncate(command, checker),
        "dd" => disk::check_dd(command, checker),
        "find" => disk::check_find(command, checker),
        "git" => git::check(command, checker),
        name if disk::is_formatter(name) => disk::check_format(command, checker),
        _ => None,
    }
}
