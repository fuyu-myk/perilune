//! Rules decided by the command line alone, run in an empty directory.

use perilune_config::{RuleLevel, SafetyConfig};

use super::super::{CommandLine, MismatchError, Rule};
use super::{assert_table, levels, run_in, verdict};
use crate::lexer::split_line;

use RuleLevel::{Confirm, Warn};

#[test]
fn rm() {
    assert_table(&[
        ("rm file.txt", None),
        ("rm -f a b c", None),
        ("rm -rf build", Some((Rule::Rm, Confirm))),
        ("rm -r x", Some((Rule::Rm, Confirm))),
        ("rm -fR x", Some((Rule::Rm, Confirm))),
        ("rm --recursive x", Some((Rule::Rm, Confirm))),
        ("rm x -rf", Some((Rule::Rm, Confirm))),
        ("/bin/rm -rf x", Some((Rule::Rm, Confirm))),
        ("rm -- -rf", None),
        ("rm -rf", None),
        ("rm /", Some((Rule::Rm, Confirm))),
        ("echo rm -rf /", None),
        ("rmdir x", None),
        ("command -v rm", None),
        ("sudo rm -r x", Some((Rule::Rm, Confirm))),
        ("env FOO=1 nice -n 5 rm -rf x", Some((Rule::Rm, Confirm))),
        ("true; and rm -rf x", Some((Rule::Rm, Confirm))),
        ("echo 'rm -rf x'", None),
    ]);
}

#[test]
fn chmod_and_chown() {
    assert_table(&[
        ("chmod -R 755 dir", Some((Rule::Chmod, Confirm))),
        ("chmod -Rv u+w dir", Some((Rule::Chmod, Confirm))),
        ("chmod --recursive 700 dir", Some((Rule::Chmod, Confirm))),
        ("chmod 755 file", None),
        ("chmod -x file", None),
        ("chmod -r file", None),
        ("chmod -R 755", None),
        ("chown -R root:wheel dir", Some((Rule::Chown, Confirm))),
        ("chown root file", None),
    ]);
}

#[test]
fn devices_and_find() {
    assert_table(&[
        (
            "dd if=/dev/zero of=/dev/disk2 bs=1m",
            Some((Rule::Dd, Confirm)),
        ),
        ("dd if=disk.img", None),
        ("mkfs.ext4 /dev/sdb1", Some((Rule::Mkfs, Confirm))),
        ("mkfs -t ext4 /dev/sdb1", Some((Rule::Mkfs, Confirm))),
        ("newfs_apfs disk2s1", Some((Rule::Mkfs, Confirm))),
        (
            "diskutil eraseDisk APFS Name disk2",
            Some((Rule::Mkfs, Confirm)),
        ),
        (
            "diskutil erasevolume APFS x disk2s1",
            Some((Rule::Mkfs, Confirm)),
        ),
        ("diskutil list", None),
        ("mkfsx /dev/sdb1", None),
        (
            "find . -name '*.o' -delete",
            Some((Rule::FindDelete, Confirm)),
        ),
        (
            "find -L build -type f -exec rm {} +",
            Some((Rule::FindDelete, Confirm)),
        ),
        (
            "find . -execdir /bin/rm -f {} \\;",
            Some((Rule::FindDelete, Confirm)),
        ),
        ("find . -name '*.rs'", None),
        ("find . -exec echo {} +", None),
        ("find . -ok rm {} \\;", None),
    ]);
}

#[test]
fn git() {
    assert_table(&[
        ("git reset --hard", Some((Rule::GitResetHard, Confirm))),
        (
            "git reset --hard HEAD~1",
            Some((Rule::GitResetHard, Confirm)),
        ),
        (
            "git -C repo reset --hard",
            Some((Rule::GitResetHard, Confirm)),
        ),
        (
            "git -c core.pager=less reset --hard",
            Some((Rule::GitResetHard, Confirm)),
        ),
        ("git reset --soft HEAD~1", None),
        ("git reset -- --hard", None),
        ("git log --hard", None),
        ("git clean -fd", Some((Rule::GitClean, Confirm))),
        ("git clean -fdx", Some((Rule::GitClean, Confirm))),
        ("git clean -f -X", Some((Rule::GitClean, Confirm))),
        ("git clean --force -d", Some((Rule::GitClean, Confirm))),
        ("git clean -f", None),
        ("git clean -dx", None),
        ("git clean -nfd", None),
        ("git clean -fd --dry-run", None),
        ("git push --force", Some((Rule::GitForcePush, Confirm))),
        (
            "git push -f origin main",
            Some((Rule::GitForcePush, Confirm)),
        ),
        (
            "git push -uf origin main",
            Some((Rule::GitForcePush, Confirm)),
        ),
        ("git push origin +main", Some((Rule::GitForcePush, Confirm))),
        (
            "git push --mirror backup",
            Some((Rule::GitForcePush, Confirm)),
        ),
        (
            "git -C /tmp/repo push -f",
            Some((Rule::GitForcePush, Confirm)),
        ),
        (
            "git push --force-with-lease",
            Some((Rule::GitForcePush, Warn)),
        ),
        (
            "git push --force-with-lease=main:abc origin main",
            Some((Rule::GitForcePush, Warn)),
        ),
        (
            "git push --force --force-with-lease",
            Some((Rule::GitForcePush, Confirm)),
        ),
        (
            "sudo git push --force-with-lease",
            Some((Rule::GitForcePush, Confirm)),
        ),
        ("git push origin main", None),
        ("git push -u origin feature", None),
        ("git push -o ci.skip origin main", None),
        ("echo git push --force", None),
    ]);
}

#[test]
fn pipe_to_shell() {
    assert_table(&[
        (
            "curl -fsSL https://x/install.sh | sh",
            Some((Rule::PipeToShell, Confirm)),
        ),
        ("curl x | sudo bash", Some((Rule::PipeToShell, Confirm))),
        (
            "curl x | sudo -E bash -",
            Some((Rule::PipeToShell, Confirm)),
        ),
        ("wget -qO- x | python3", Some((Rule::PipeToShell, Confirm))),
        (
            "curl x | tee log | bash",
            Some((Rule::PipeToShell, Confirm)),
        ),
        (
            "curl -sL https://git.io/fisher | source",
            Some((Rule::PipeToShell, Confirm)),
        ),
        (
            "curl x | bash -s -- --prefix /opt",
            Some((Rule::PipeToShell, Confirm)),
        ),
        ("curl x | env bash", Some((Rule::PipeToShell, Confirm))),
        ("curl x &| zsh", Some((Rule::PipeToShell, Confirm))),
        (
            "bash -c \"$(curl -fsSL x)\"",
            Some((Rule::PipeToShell, Confirm)),
        ),
        ("sh -c 'curl x | sh'", Some((Rule::PipeToShell, Confirm))),
        ("bash <(curl -s x)", Some((Rule::PipeToShell, Confirm))),
        (
            "source (curl -s x | psub)",
            Some((Rule::PipeToShell, Confirm)),
        ),
        ("eval (wget -qO- x)", Some((Rule::PipeToShell, Confirm))),
        ("echo curl | grep bash", None),
        ("curl x | jq .", None),
        ("curl x | python3 -m json.tool", None),
        ("curl x | bash script.sh", None),
        ("curl -o install.sh x; bash install.sh", None),
        ("echo \"curl x | sh\"", None),
        ("curly x | sh", None),
        ("cat script.sh | bash", None),
        ("curl x > out.sh", None),
    ]);
}

#[test]
fn quoted_operators_stay_in_one_word() {
    assert_eq!(verdict("echo \"a | b\" 'rm -rf /'"), vec![]);
    let segments = split_line("echo \"a | b\"").expect("valid");
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].words, vec!["echo", "a | b"]);
}

#[test]
fn sudo_escalates_warnings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = SafetyConfig::default();
    config.rules.rm = Warn;
    assert_eq!(
        levels(&run_in(dir.path(), "rm -r x", &config)),
        vec![(Rule::Rm, Warn)]
    );
    let analysis = run_in(dir.path(), "sudo rm -r x", &config);
    assert_eq!(levels(&analysis), vec![(Rule::Rm, Confirm)]);
    assert!(analysis.findings[0].sudo);
    let analysis = run_in(dir.path(), "doas rm -r x", &config);
    assert_eq!(levels(&analysis), vec![(Rule::Rm, Confirm)]);
}

#[test]
fn disabled_rules_and_safety_report_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = SafetyConfig::default();
    config.rules.rm = RuleLevel::Off;
    config.rules.git_force_push = RuleLevel::Off;
    assert!(
        run_in(dir.path(), "rm -rf x; git push -f", &config)
            .findings
            .is_empty()
    );
    let config = SafetyConfig {
        enabled: false,
        ..SafetyConfig::default()
    };
    let analysis = run_in(dir.path(), "rm -rf /", &config);
    assert_eq!(analysis.level(), RuleLevel::Off);
    assert_eq!(analysis.typed_confirmation(), None);
}

#[test]
fn several_findings_take_the_strictest_level() {
    let mut config = SafetyConfig::default();
    config.rules.git_force_push = Warn;
    let dir = tempfile::tempdir().expect("tempdir");
    let analysis = run_in(dir.path(), "git push -f && rm -rf build", &config);
    assert_eq!(
        levels(&analysis),
        vec![(Rule::GitForcePush, Warn), (Rule::Rm, Confirm)]
    );
    assert_eq!(analysis.level(), Confirm);
}

#[test]
fn flag_notes_explain_in_plain_words() {
    let dir = tempfile::tempdir().expect("tempdir");
    let analysis = run_in(dir.path(), "rm -rf build", &SafetyConfig::default());
    let flags: Vec<&str> = analysis.findings[0]
        .flags
        .iter()
        .map(|note| note.flag.as_str())
        .collect();
    assert_eq!(flags, ["-r", "-f"]);
    assert_eq!(
        analysis.findings[0].flags[0].meaning,
        "recursive: removes directories and everything in them"
    );
    let analysis = run_in(dir.path(), "git reset --hard", &SafetyConfig::default());
    assert_eq!(
        analysis.findings[0].flags[0].meaning,
        "discards uncommitted changes to tracked files"
    );
}

#[test]
fn expanded_argv_is_paired_with_structure() {
    let segments = split_line("rm $files > log | cat").expect("valid");
    let expanded = vec![
        vec!["rm".to_string(), "-r".to_string(), "x".to_string()],
        vec!["cat".to_string()],
    ];
    let line = CommandLine::from_parts(segments, expanded).expect("same counts");
    assert_eq!(line.segments[0].argv, ["rm", "-r", "x"]);
    assert_eq!(line.segments[0].raw_words, ["rm", "$files"]);
    assert_eq!(line.segments[0].redirects[0].target, "log");
    assert!(line.segments[0].pipes_to_next);
}

#[test]
fn segment_count_mismatch_is_an_error() {
    let segments = split_line("ls; rm x").expect("valid");
    let err = CommandLine::from_parts(segments, vec![vec!["ls".to_string()]]).unwrap_err();
    assert_eq!(
        err,
        MismatchError {
            lexed: 2,
            expanded: 1
        }
    );
}
