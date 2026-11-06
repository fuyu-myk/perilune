use std::fs;
use std::path::{Path, PathBuf};

use perilune_config::{RuleLevel, SafetyConfig};

use super::paths::{self, Budget};
use super::{Context, Finding, FlagNote, Rule, Target, TargetKind, rank};

/// How far to look beneath a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Depth {
    Entry,
    Tree,
}

/// State shared by the rules during one analysis.
pub(super) struct Checker<'a> {
    cwd: PathBuf,
    home: PathBuf,
    project_root: Option<PathBuf>,
    config: &'a SafetyConfig,
    budget: Budget,
}

/// A finding before its level is settled against the config.
pub(super) struct Draft {
    rule: Rule,
    summary: String,
    targets: Vec<Target>,
    flags: Vec<FlagNote>,
    cap: RuleLevel,
}

impl Draft {
    pub fn new(rule: Rule, summary: impl Into<String>) -> Self {
        Self {
            rule,
            summary: summary.into(),
            targets: Vec::new(),
            flags: Vec::new(),
            cap: RuleLevel::Confirm,
        }
    }

    pub fn targets(self, targets: Vec<Target>) -> Self {
        Self { targets, ..self }
    }

    pub fn flags(self, flags: Vec<FlagNote>) -> Self {
        Self { flags, ..self }
    }

    /// Never report above `cap`, whatever the config says.
    pub fn cap(self, cap: RuleLevel) -> Self {
        Self { cap, ..self }
    }
}

pub(super) fn note(flag: &str, meaning: &str) -> FlagNote {
    FlagNote {
        flag: flag.to_string(),
        meaning: meaning.to_string(),
    }
}

impl<'a> Checker<'a> {
    pub fn new(ctx: &Context, config: &'a SafetyConfig) -> Self {
        Self::with_budget(ctx, config, Budget::standard())
    }

    pub fn with_budget(ctx: &Context, config: &'a SafetyConfig, budget: Budget) -> Self {
        Self {
            cwd: paths::canonical(&ctx.cwd),
            home: paths::canonical(&ctx.home),
            project_root: ctx.project_root.as_deref().map(paths::canonical),
            config,
            budget,
        }
    }

    pub fn config(&self) -> &SafetyConfig {
        self.config
    }

    /// Lets a rule skip filesystem work when it is switched off.
    pub fn enabled(&self, rule: Rule) -> bool {
        rule.configured(&self.config.rules) != RuleLevel::Off
    }

    pub fn resolve(&self, arg: &str) -> PathBuf {
        paths::resolve(arg, &self.cwd, &self.home)
    }

    pub fn target(&mut self, shown: &str, depth: Depth) -> Target {
        let resolved = self.resolve(shown);
        self.describe(shown, resolved, depth)
    }

    pub fn describe(&mut self, shown: &str, resolved: PathBuf, depth: Depth) -> Target {
        let (kind, usage) = match fs::symlink_metadata(&resolved) {
            Err(_) => (TargetKind::Missing, paths::Usage::default()),
            Ok(meta) => {
                let kind = paths::kind_of(&meta);
                let usage = match (kind, depth) {
                    (TargetKind::Directory, Depth::Tree) => {
                        paths::walk(&resolved, &mut self.budget)
                    }
                    (TargetKind::Directory, Depth::Entry) => paths::Usage::default(),
                    (TargetKind::File, _) => paths::Usage {
                        files: 1,
                        bytes: meta.len(),
                        truncated: false,
                    },
                    _ => paths::Usage {
                        files: 1,
                        ..paths::Usage::default()
                    },
                };
                (kind, usage)
            }
        };
        Target {
            shown: shown.to_string(),
            outside_project: self.is_outside_project(&resolved),
            critical: paths::is_critical(&resolved, &self.home),
            resolved,
            kind,
            files: usage.files,
            bytes: usage.bytes,
            truncated: usage.truncated,
        }
    }

    fn is_outside_project(&self, resolved: &Path) -> bool {
        self.project_root
            .as_deref()
            .is_some_and(|root| !resolved.starts_with(root))
    }

    /// Settles the level: config, then the rule's cap, then escalation for sudo and critical paths.
    pub fn finish(&self, draft: Draft, sudo: bool) -> Option<Finding> {
        let configured = draft.rule.configured(&self.config.rules);
        let level = if rank(draft.cap) < rank(configured) {
            draft.cap
        } else {
            configured
        };
        if level == RuleLevel::Off {
            return None;
        }
        let escalate = sudo || draft.targets.iter().any(|target| target.critical);
        let level = if escalate { RuleLevel::Confirm } else { level };
        Some(Finding {
            rule: draft.rule,
            level,
            summary: draft.summary,
            targets: draft.targets,
            flags: draft.flags,
            sudo,
        })
    }
}

pub(super) fn plural(count: u64, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}
