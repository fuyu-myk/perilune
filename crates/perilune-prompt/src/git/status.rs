use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

use super::{GitError, GitInfo, Repo, parse_porcelain_v2};

const MAX_OUTPUT_BYTES: usize = 64 << 20;
const POLL_INTERVAL: Duration = Duration::from_millis(1);

/// Every option that could make `git status` run repository-supplied programs is pinned off.
const STATUS_ARGS: &[&str] = &[
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.untrackedCache=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "diff.external=",
    "-c",
    "core.pager=cat",
    "-c",
    "color.status=false",
    "status",
    "--porcelain=v2",
    "--branch",
    "-z",
];

/// Variables that would point git at a different repository than `repo`.
const REPOSITORY_OVERRIDES: &[&str] = &["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"];

/// Runs `git status` for a trusted repository, stopping it after `timeout`.
pub fn full_status(repo: &Repo, timeout: Duration) -> Result<GitInfo, GitError> {
    let output = run_with_timeout(git_status(repo)?, timeout)?;
    parse_porcelain_v2(&output)
}

/// `git status` in `repo` with every repository-supplied program turned off.
pub(super) fn git_status(repo: &Repo) -> Result<Command, GitError> {
    let path = std::env::var_os("PATH");
    let git = find_git(path.as_deref()).ok_or(GitError::GitNotFound)?;
    let mut command = Command::new(git);
    command
        .args(STATUS_ARGS)
        .current_dir(&repo.root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    for name in REPOSITORY_OVERRIDES {
        command.env_remove(name);
    }
    Ok(command)
}

/// The first `git` in an absolute `PATH` entry.
pub fn find_git(path: Option<&OsStr>) -> Option<PathBuf> {
    find_program(path, "git")
}

/// The first executable `name` in an absolute `PATH` entry; empty and relative entries,
/// which would resolve against the current directory, are skipped.
pub(crate) fn find_program(path: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| {
            fs::metadata(candidate)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// Collects stdout. The child leads its own process group so anything it spawns dies with it.
pub(crate) fn run_with_timeout(
    mut command: Command,
    timeout: Duration,
) -> Result<Vec<u8>, GitError> {
    let deadline = Instant::now() + timeout;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().map_err(GitError::Spawn)?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take(MAX_OUTPUT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        // A closed channel means the caller already gave up on this run.
        sender.send(result).ok();
    });
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(bytes)) if bytes.len() <= MAX_OUTPUT_BYTES => {
            let status = wait_until(&mut child, deadline, timeout)?;
            if status.success() {
                Ok(bytes)
            } else {
                Err(GitError::Failed(status))
            }
        }
        Ok(Ok(_)) => {
            stop(&mut child)?;
            Err(GitError::OutputTooLarge(MAX_OUTPUT_BYTES))
        }
        Ok(Err(err)) => {
            stop(&mut child)?;
            Err(GitError::Output(err))
        }
        Err(RecvTimeoutError::Timeout) => {
            stop(&mut child)?;
            Err(GitError::Timeout(timeout))
        }
        Err(RecvTimeoutError::Disconnected) => {
            stop(&mut child)?;
            Err(GitError::Output(std::io::Error::other(
                "the output reader stopped",
            )))
        }
    }
}

fn wait_until(
    child: &mut Child,
    deadline: Instant,
    timeout: Duration,
) -> Result<ExitStatus, GitError> {
    loop {
        if let Some(status) = child.try_wait().map_err(GitError::Wait)? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            stop(child)?;
            return Err(GitError::Timeout(timeout));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn stop(child: &mut Child) -> Result<(), GitError> {
    if let Err(err) = kill_process_group(Pid::from_child(child), Signal::KILL)
        && err != Errno::SRCH
    {
        child.kill().map_err(GitError::Wait)?;
    }
    child.wait().map_err(GitError::Wait)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn git_is_only_found_in_absolute_directories() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        fs::write(&git, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths([Path::new(""), Path::new("."), dir.path()]).unwrap();
        assert_eq!(find_git(Some(&path)), Some(git.clone()));
        let relative_only = std::env::join_paths([Path::new("."), Path::new("bin")]).unwrap();
        assert_eq!(find_git(Some(&relative_only)), None);
        assert_eq!(find_git(None), None);
    }

    #[test]
    fn non_executable_candidates_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("git"), "").unwrap();
        fs::set_permissions(dir.path().join("git"), fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(find_git(Some(dir.path().as_os_str())), None);
    }

    #[test]
    fn output_is_collected() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf 'a\\0b'"]);
        assert_eq!(
            run_with_timeout(command, Duration::from_secs(5)).unwrap(),
            b"a\0b"
        );
    }

    #[test]
    fn failures_are_reported() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 3"]);
        let err = run_with_timeout(command, Duration::from_secs(5)).unwrap_err();
        assert!(matches!(err, GitError::Failed(status) if status.code() == Some(3)));
    }

    #[test]
    fn slow_commands_and_their_children_are_killed() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("sleep 30 & echo $! > \"$0\"; wait")
            .arg(&pid_file);
        let started = Instant::now();
        let err = run_with_timeout(command, Duration::from_millis(200)).unwrap_err();
        assert!(matches!(err, GitError::Timeout(_)), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));

        let grandchild: i32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let grandchild = Pid::from_raw(grandchild).unwrap();
        let gone = (0..200).any(|_| {
            let alive = rustix::process::test_kill_process(grandchild).is_ok();
            if alive {
                thread::sleep(Duration::from_millis(10));
            }
            !alive
        });
        assert!(gone, "the background sleep outlived the timeout");
    }
}
