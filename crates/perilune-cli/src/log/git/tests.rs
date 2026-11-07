use super::*;
use crate::log::fixtures::git;

#[test]
fn log_records_read_with_their_refs() {
    let out = "aaaa1111\u{0}bbbb2222 cccc3333\u{0}Ada\u{0}1700000000\u{0}Merge \u{1b}[31mfix\u{0}HEAD -> refs/heads/main, refs/remotes/origin/main, refs/remotes/origin/HEAD, tag: refs/tags/v1, refs/stash\u{1e}\nbbbb2222\u{0}\u{0}Bo\u{0}1600000000\u{0}First\u{0}\u{1e}\n";
    let commits = parse_log(out);
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].parents, ["bbbb2222", "cccc3333"]);
    assert_eq!(commits[0].subject, "Merge fix", "escapes stripped");
    assert_eq!(
        commits[0].refs,
        [
            GitRef::Local {
                name: "main".into(),
                head: true
            },
            GitRef::Remote("origin/main".into()),
            GitRef::Tag("v1".into()),
        ]
    );
    assert!(commits[1].parents.is_empty());
    assert_eq!(commits[1].time_unix, 1_600_000_000);
}

#[test]
fn a_detached_head_is_its_own_ref() {
    assert_eq!(
        parse_refs("HEAD, refs/heads/topic"),
        [
            GitRef::Head,
            GitRef::Local {
                name: "topic".into(),
                head: false
            }
        ]
    );
}

#[test]
fn numstat_reads_renames_and_binary_files() {
    let out = "3\t1\tsrc/lib.rs\u{0}-\t-\tlogo.png\u{0}0\t0\t\u{0}old name.rs\u{0}new name.rs\u{0}";
    assert_eq!(
        parse_numstat(out),
        [
            ChangedFile {
                path: "src/lib.rs".into(),
                old_path: None,
                added: Some(3),
                removed: Some(1)
            },
            ChangedFile {
                path: "logo.png".into(),
                old_path: None,
                added: None,
                removed: None
            },
            ChangedFile {
                path: "new name.rs".into(),
                old_path: Some("old name.rs".into()),
                added: Some(0),
                removed: Some(0)
            },
        ]
    );
}

#[test]
fn a_real_repository_reads_end_to_end() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let root = dir.path();
    git(root, &["init", "-q"]);
    std::fs::write(root.join("a.txt"), "one\ntwo\n").expect("a file");
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "First"]);
    git(root, &["switch", "-q", "-c", "topic"]);
    std::fs::write(root.join("a.txt"), "one\nTWO\nthree\n").expect("a file");
    git(root, &["commit", "-q", "-am", "Change a"]);
    git(root, &["switch", "-q", "main"]);
    std::fs::write(root.join("b.txt"), "b\n").expect("a file");
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "Add b"]);
    git(root, &["merge", "-q", "--no-edit", "topic"]);

    let repo = Git::new(root);
    let commits = repo.log(0, 50).expect("history");
    assert_eq!(commits.len(), 4);
    assert_eq!(commits[0].parents.len(), 2, "the merge comes first");
    assert!(commits[0].refs.contains(&GitRef::Local {
        name: "main".into(),
        head: true
    }));
    let first = commits.last().expect("the root commit");
    assert_eq!(first.subject, "First");
    let files = repo.files(first).expect("its files");
    assert_eq!(files[0].path, "a.txt");
    assert_eq!(files[0].added, Some(2));
    let change = commits
        .iter()
        .find(|commit| commit.subject == "Change a")
        .expect("the topic commit");
    let files = repo.files(change).expect("its files");
    let diff = repo.diff(change, &files[0]).expect("its diff");
    assert!(diff.contains("-two") && diff.contains("+TWO"), "{diff}");
    assert_eq!(repo.log(1, 2).expect("a page").len(), 2);
    let root_diff = repo.diff(first, &repo.files(first).expect("files")[0]);
    assert!(root_diff.expect("a root diff").contains("+one"));
}

#[test]
fn failures_say_what_git_said() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let err = Git::new(dir.path())
        .log(0, 10)
        .expect_err("not a repository");
    assert!(err.to_string().contains("not a git repository"), "{err}");
}
