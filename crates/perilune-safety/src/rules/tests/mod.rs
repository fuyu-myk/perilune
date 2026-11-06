mod commands;
mod filesystem;

use std::path::Path;

use perilune_config::{RuleLevel, SafetyConfig};

use super::{Analysis, CommandLine, Context, Rule, analyze};
use crate::lexer::split_line;

pub(super) fn context(dir: &Path) -> Context {
    Context {
        cwd: dir.to_path_buf(),
        home: dir.join("home"),
        project_root: Some(dir.to_path_buf()),
    }
}

pub(super) fn run_in(dir: &Path, line: &str, config: &SafetyConfig) -> Analysis {
    let segments = split_line(line).unwrap_or_else(|err| panic!("{line:?}: {err}"));
    analyze(&CommandLine::unexpanded(segments), &context(dir), config)
}

/// The rules and levels a line produces in an empty directory with the default config.
pub(super) fn verdict(line: &str) -> Vec<(Rule, RuleLevel)> {
    let dir = tempfile::tempdir().expect("tempdir");
    levels(&run_in(dir.path(), line, &SafetyConfig::default()))
}

pub(super) fn levels(analysis: &Analysis) -> Vec<(Rule, RuleLevel)> {
    analysis
        .findings
        .iter()
        .map(|finding| (finding.rule, finding.level))
        .collect()
}

/// Asserts each line yields exactly the expected rule at the expected level, or nothing.
pub(super) fn assert_table(cases: &[(&str, Option<(Rule, RuleLevel)>)]) {
    for (line, expected) in cases {
        let found = verdict(line);
        let expected: Vec<(Rule, RuleLevel)> = expected.iter().copied().collect();
        assert_eq!(found, expected, "{line:?}");
    }
}
