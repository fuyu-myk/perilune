//! Repositories for tests.

use std::path::Path;
use std::process::Command;

/// Runs git in `dir` as a test author, failing the test when git does.
pub fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(status.status.success(), "git {args:?}: {status:?}");
}

/// A repository with a merge: `main` gains "Add b" while `topic` changes a.txt, then merges
/// it.
pub fn merged() -> tempfile::TempDir {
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
    dir
}
