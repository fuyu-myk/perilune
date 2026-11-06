//! Rules that look at what is on disk.

use std::fs;
use std::path::Path;
use std::time::Duration;

use perilune_config::{RuleLevel, SafetyConfig};

use super::super::checker::Checker;
use super::super::paths::Budget;
use super::super::prefix::strip;
use super::super::{Rule, TargetKind, rm};
use super::{context, levels, run_in};

use RuleLevel::{Confirm, Warn};

fn write(dir: &Path, name: &str, contents: &str) {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir");
    }
    fs::write(path, contents).expect("write");
}

fn check(dir: &Path, line: &str) -> Vec<(Rule, RuleLevel)> {
    levels(&run_in(dir, line, &SafetyConfig::default()))
}

#[test]
fn rm_counts_files_against_the_threshold() {
    let dir = tempfile::tempdir().expect("tempdir");
    let names: Vec<String> = (0..12).map(|n| format!("f{n}")).collect();
    names.iter().for_each(|name| write(dir.path(), name, "x"));
    assert_eq!(check(dir.path(), "rm f0 f1 f2"), vec![]);
    let analysis = run_in(
        dir.path(),
        &format!("rm {}", names.join(" ")),
        &SafetyConfig::default(),
    );
    assert_eq!(levels(&analysis), vec![(Rule::Rm, Confirm)]);
    assert_eq!(
        analysis.findings[0].summary,
        "rm removes 12 targets, 12 files"
    );
}

#[test]
fn rm_recursive_describes_targets() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "build/a.o", "12345");
    write(dir.path(), "build/deep/b.o", "123");
    write(dir.path(), "notes.txt", "1");
    let analysis = run_in(
        dir.path(),
        "rm -rf build notes.txt gone",
        &SafetyConfig::default(),
    );
    let finding = &analysis.findings[0];
    assert_eq!(finding.summary, "rm -r removes 3 targets recursively");
    let shape: Vec<(&str, TargetKind, u64, u64)> = finding
        .targets
        .iter()
        .map(|t| (t.shown.as_str(), t.kind, t.files, t.bytes))
        .collect();
    assert_eq!(
        shape,
        vec![
            ("build", TargetKind::Directory, 2, 8),
            ("notes.txt", TargetKind::File, 1, 1),
            ("gone", TargetKind::Missing, 0, 0),
        ]
    );
    assert!(
        finding
            .targets
            .iter()
            .all(|t| !t.outside_project && !t.critical)
    );
    assert_eq!(analysis.typed_confirmation(), None);
}

#[test]
fn targets_outside_the_project_are_marked() {
    let dir = tempfile::tempdir().expect("tempdir");
    let elsewhere = tempfile::tempdir().expect("tempdir");
    let line = format!("rm -r inside {}", elsewhere.path().display());
    let analysis = run_in(dir.path(), &line, &SafetyConfig::default());
    let outside: Vec<bool> = analysis.findings[0]
        .targets
        .iter()
        .map(|t| t.outside_project)
        .collect();
    assert_eq!(outside, [false, true]);
}

#[test]
fn critical_targets_need_typed_confirmation() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "home/.profile", "x");
    let mut config = SafetyConfig::default();
    config.rules.rm = Warn;
    let home = dir.path().join("home");
    let analysis = run_in(dir.path(), &format!("rm -rf {}", home.display()), &config);
    assert_eq!(levels(&analysis), vec![(Rule::Rm, Confirm)]);
    assert!(analysis.findings[0].targets[0].critical);
    assert_eq!(
        analysis.typed_confirmation(),
        Some(home.display().to_string())
    );
    let analysis = run_in(dir.path(), "rm -r ~", &config);
    assert_eq!(analysis.typed_confirmation(), Some("~".to_string()));
    let analysis = run_in(dir.path(), "rm /", &config);
    assert_eq!(analysis.typed_confirmation(), Some("/".to_string()));
    let analysis = run_in(dir.path(), "chmod -R 777 home", &config);
    assert_eq!(analysis.typed_confirmation(), Some("home".to_string()));
}

#[test]
fn walks_stop_at_the_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    (0..20).for_each(|n| write(dir.path(), &format!("tree/f{n}"), "x"));
    let config = SafetyConfig::default();
    let mut checker = Checker::with_budget(
        &context(dir.path()),
        &config,
        Budget::new(5, Duration::from_secs(5)),
    );
    let argv: Vec<String> = ["rm", "-r", "tree"].map(str::to_string).into();
    let finding = rm::check(&strip(&argv), &mut checker).expect("recursive rm");
    assert!(finding.targets[0].truncated);
    assert!(finding.targets[0].files <= 5);
}

#[test]
fn mv_and_cp_overwrites() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "a.txt", "a");
    write(dir.path(), "b.txt", "b");
    write(dir.path(), "sub/a.txt", "old");
    write(dir.path(), "empty/.keep", "");
    let cases: &[(&str, Option<Rule>)] = &[
        ("mv a.txt b.txt", Some(Rule::Mv)),
        ("cp a.txt b.txt", Some(Rule::Cp)),
        ("mv -f a.txt b.txt", Some(Rule::Mv)),
        ("mv a.txt sub", Some(Rule::Mv)),
        ("cp a.txt b.txt sub/", Some(Rule::Cp)),
        ("cp -t sub a.txt", Some(Rule::Cp)),
        ("cp --target-directory=sub a.txt", Some(Rule::Cp)),
        ("mv -n a.txt b.txt", None),
        ("mv -i a.txt b.txt", None),
        ("cp --no-clobber a.txt b.txt", None),
        ("mv a.txt new.txt", None),
        ("mv a.txt empty", None),
        ("mv sub/a.txt sub", None),
        ("mv a.txt", None),
    ];
    for (line, rule) in cases {
        let expected: Vec<(Rule, RuleLevel)> = rule.iter().map(|&rule| (rule, Confirm)).collect();
        assert_eq!(check(dir.path(), line), expected, "{line:?}");
    }
    let analysis = run_in(dir.path(), "mv a.txt sub", &SafetyConfig::default());
    assert_eq!(analysis.findings[0].targets[0].shown, "sub/a.txt");
    assert_eq!(
        analysis.findings[0].summary,
        "mv overwrites 1 existing entry"
    );
}

#[test]
fn truncate_on_existing_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "log.txt", "lines");
    assert_eq!(
        check(dir.path(), "truncate -s 0 log.txt"),
        vec![(Rule::Truncate, Confirm)]
    );
    assert_eq!(
        check(dir.path(), "truncate --size=0 log.txt"),
        vec![(Rule::Truncate, Confirm)]
    );
    assert_eq!(check(dir.path(), "truncate -s 1M new.img"), vec![]);
    assert_eq!(check(dir.path(), "truncate -s log.txt"), vec![]);
}

#[test]
fn redirect_overwrite() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "notes.txt", "keep me");
    write(dir.path(), "empty.txt", "");
    let cases: &[(&str, bool)] = &[
        ("echo x > notes.txt", true),
        ("make &> notes.txt", true),
        ("make 2> notes.txt", true),
        ("echo x >> notes.txt", false),
        ("echo x >? notes.txt", false),
        ("echo x &>> notes.txt", false),
        ("echo x > empty.txt", false),
        ("echo x > missing.txt", false),
        ("echo x > /dev/null", false),
        ("sort < notes.txt", false),
        ("make 2>&1", false),
    ];
    for (line, fires) in cases {
        let expected: Vec<(Rule, RuleLevel)> = if *fires {
            vec![(Rule::RedirectOverwrite, Warn)]
        } else {
            vec![]
        };
        assert_eq!(check(dir.path(), line), expected, "{line:?}");
    }
    let analysis = run_in(
        dir.path(),
        "sudo echo x > notes.txt",
        &SafetyConfig::default(),
    );
    assert_eq!(levels(&analysis), vec![(Rule::RedirectOverwrite, Warn)]);
}

#[test]
fn trash_is_offered_only_for_one_plain_rm() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "a.txt", "a");
    let analysis = run_in(dir.path(), "rm a.txt missing.txt", &SafetyConfig::default());
    let trash = analysis.trash_targets().expect("plain rm");
    assert_eq!(trash.len(), 1);
    assert!(trash[0].ends_with("a.txt"));
    assert!(trash[0].is_absolute());
    for line in [
        "sudo rm a.txt",
        "rm a.txt | cat",
        "rm a.txt; ls",
        "rm missing",
        "ls a.txt",
    ] {
        let analysis = run_in(dir.path(), line, &SafetyConfig::default());
        assert_eq!(analysis.trash_targets(), None, "{line:?}");
    }
}
