use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use perilune_prompt::git::find_git;
use perilune_prompt::{GitError, GitInfo, Head, find_repo, full_status, read_head};

const OID: &str = "0123456789abcdef0123456789abcdef01234567";

fn fake_repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let git_dir = dir.path().join(".git");
    fs::create_dir_all(git_dir.join("refs/heads")).unwrap();
    (dir, git_dir)
}

#[test]
fn repositories_are_found_from_any_subdirectory() {
    let (dir, git_dir) = fake_repo();
    let nested = dir.path().join("src/deep");
    fs::create_dir_all(&nested).unwrap();
    let repo = find_repo(&nested).unwrap();
    assert_eq!(repo.root, dir.path());
    assert_eq!(repo.git_dir, git_dir);
    assert!(repo.owned_by_us);
}

#[test]
fn directories_outside_a_repository_have_none() {
    let dir = tempfile::tempdir().unwrap();
    let repo = find_repo(dir.path());
    assert!(repo.is_none_or(|repo| !repo.root.starts_with(dir.path())));
}

#[test]
fn gitdir_files_are_followed_relative_to_themselves() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("main/.git/worktrees/feature");
    fs::create_dir_all(&real).unwrap();
    let worktree = dir.path().join("feature");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(
        worktree.join(".git"),
        "gitdir: ../main/.git/worktrees/feature\n",
    )
    .unwrap();
    let repo = find_repo(&worktree).unwrap();
    assert_eq!(repo.root, worktree);
    assert_eq!(
        repo.git_dir,
        worktree.join("../main/.git/worktrees/feature")
    );

    fs::write(worktree.join(".git"), "nonsense").unwrap();
    assert_eq!(find_repo(&worktree), None);
}

#[test]
fn head_names_a_branch_a_commit_or_an_unborn_branch() {
    let (_dir, git_dir) = fake_repo();
    fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    assert_eq!(read_head(&git_dir).unwrap(), Head::Unborn("main".into()));
    fs::write(git_dir.join("refs/heads/main"), format!("{OID}\n")).unwrap();
    assert_eq!(read_head(&git_dir).unwrap(), Head::Branch("main".into()));

    fs::write(git_dir.join("HEAD"), "ref: refs/heads/packed/one\n").unwrap();
    fs::write(
        git_dir.join("packed-refs"),
        format!("# pack-refs with: peeled fully-peeled sorted\n{OID} refs/heads/packed/one\n"),
    )
    .unwrap();
    assert_eq!(
        read_head(&git_dir).unwrap(),
        Head::Branch("packed/one".into())
    );

    fs::write(git_dir.join("HEAD"), format!("{OID}\n")).unwrap();
    assert_eq!(
        read_head(&git_dir).unwrap(),
        Head::Detached("0123456".into())
    );
}

#[test]
fn worktree_heads_check_refs_in_the_common_directory() {
    let (_dir, git_dir) = fake_repo();
    fs::write(git_dir.join("refs/heads/feature"), OID).unwrap();
    let linked = git_dir.join("worktrees/feature");
    fs::create_dir_all(&linked).unwrap();
    fs::write(linked.join("commondir"), "../..\n").unwrap();
    fs::write(linked.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
    assert_eq!(read_head(&linked).unwrap(), Head::Branch("feature".into()));
}

#[test]
fn hostile_branch_names_are_stripped() {
    let (_dir, git_dir) = fake_repo();
    fs::write(
        git_dir.join("HEAD"),
        "ref: refs/heads/main\x1b]0;owned\x07\x1b[2J\u{202e}x\n",
    )
    .unwrap();
    assert_eq!(read_head(&git_dir).unwrap(), Head::Unborn("mainx".into()));
}

#[test]
fn unusable_heads_are_errors() {
    let (_dir, git_dir) = fake_repo();
    assert!(matches!(read_head(&git_dir), Err(GitError::Read { .. })));
    fs::write(git_dir.join("HEAD"), "garbage\n").unwrap();
    assert!(matches!(
        read_head(&git_dir),
        Err(GitError::InvalidHead { .. })
    ));
    fs::write(git_dir.join("HEAD"), "ref: \n").unwrap();
    assert!(matches!(
        read_head(&git_dir),
        Err(GitError::InvalidHead { .. })
    ));
}

#[test]
fn a_fifo_head_cannot_block_the_prompt() {
    let (_dir, git_dir) = fake_repo();
    let head = git_dir.join("HEAD");
    let made = Command::new("mkfifo").arg(&head).status();
    if !made.is_ok_and(|status| status.success()) {
        eprintln!("skipping: mkfifo is unavailable");
        return;
    }
    assert!(matches!(
        read_head(&git_dir),
        Err(GitError::NotRegularFile { .. })
    ));
}

fn system_git() -> Option<PathBuf> {
    let git = find_git(std::env::var_os("PATH").as_deref());
    if git.is_none() {
        eprintln!("skipping: git is not installed");
    }
    git
}

/// Runs git for test setup, isolated from the user's own configuration.
fn setup_git(git: &Path, repo: &Path, args: &[&str]) {
    let status = Command::new(git)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(status.status.success(), "git {args:?}: {status:?}");
}

#[test]
fn full_status_counts_a_real_repository() {
    let Some(git) = system_git() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    setup_git(&git, root, &["init", "-q"]);
    let repo = find_repo(root).unwrap();
    let unborn = full_status(&repo, Duration::from_secs(10)).unwrap();
    assert_eq!(unborn.head, Head::Unborn("main".into()));

    fs::write(root.join("tracked.txt"), "one\n").unwrap();
    setup_git(&git, root, &["add", "tracked.txt"]);
    setup_git(&git, root, &["commit", "-q", "-m", "first"]);
    fs::write(root.join("tracked.txt"), "two\n").unwrap();
    fs::write(root.join("staged.txt"), "new\n").unwrap();
    setup_git(&git, root, &["add", "staged.txt"]);
    fs::write(root.join("untracked.txt"), "?\n").unwrap();

    let info = full_status(&repo, Duration::from_secs(10)).unwrap();
    assert_eq!(
        info,
        GitInfo {
            head: Head::Branch("main".into()),
            staged: 1,
            modified: 1,
            untracked: 1,
            conflicted: 0,
            ahead: 0,
            behind: 0,
            complete: true,
        }
    );
    assert_eq!(
        read_head(&repo.git_dir).unwrap(),
        Head::Branch("main".into())
    );
}

#[test]
fn full_status_never_runs_the_repository_fsmonitor() {
    let Some(git) = system_git() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir(&root).unwrap();
    setup_git(&git, &root, &["init", "-q"]);
    let marker = dir.path().join("fsmonitor-ran");
    let hook = dir.path().join("fsmonitor.sh");
    fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    setup_git(
        &git,
        &root,
        &["config", "core.fsmonitor", hook.to_str().unwrap()],
    );
    fs::write(root.join("file"), "x").unwrap();

    setup_git(&git, &root, &["status", "--porcelain"]);
    if !marker.exists() {
        eprintln!("skipping: this git does not run fsmonitor hooks from status");
        return;
    }
    fs::remove_file(&marker).unwrap();

    let repo = find_repo(&root).unwrap();
    let info = full_status(&repo, Duration::from_secs(10)).unwrap();
    assert_eq!(info.untracked, 1);
    assert!(!marker.exists(), "the repository's fsmonitor ran");
}
