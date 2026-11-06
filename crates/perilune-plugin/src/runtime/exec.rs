use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

use crate::bindings::perilune::plugin::types::CommandOutput;

/// Output kept from each stream of a program a plugin runs.
pub(crate) const MAX_CAPTURE_BYTES: usize = 1 << 20;
const PASSED_ENV: [&str; 3] = ["PATH", "HOME", "LANG"];
const POLL: Duration = Duration::from_millis(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExecError {
    /// Reported to the plugin, which may carry on.
    Failed(String),
    /// The program, or something it started, was still running at the deadline.
    TimedOut(String),
}

/// Runs an approved program by name, with no shell, a scrubbed environment and a deadline.
/// The program gets its own process group, so everything it starts dies at the deadline.
pub(crate) fn run(
    program: &str,
    args: &[String],
    cwd: Option<&Path>,
    deadline: Instant,
) -> Result<CommandOutput, ExecError> {
    let path_var = env::var_os("PATH").unwrap_or_default();
    let executable = resolve(program, &path_var).ok_or_else(|| {
        ExecError::Failed(format!(
            "{program} was not found in an absolute PATH directory"
        ))
    })?;
    let mut command = Command::new(&executable);
    command
        .args(args)
        .env_clear()
        .envs(
            PASSED_ENV
                .iter()
                .filter_map(|key| Some((key, env::var_os(key)?))),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .spawn()
        .map_err(|err| ExecError::Failed(format!("could not start {program}: {err}")))?;
    let group = Pid::from_child(&child);
    let stdout = child.stdout.take().map(capture);
    let stderr = child.stderr.take().map(capture);
    let failed = |err: io::Error| match err.kind() {
        io::ErrorKind::TimedOut => ExecError::TimedOut(format!("{program} {err}")),
        _ => ExecError::Failed(format!("{program}: {err}")),
    };
    let status = wait(&mut child, group, deadline).map_err(failed)?;
    let stdout = collect(stdout, group, deadline).map_err(failed)?;
    let stderr = collect(stderr, group, deadline).map_err(failed)?;
    Ok(CommandOutput {
        stdout,
        stderr,
        status: exit_code(status),
    })
}

/// The first executable named `program` in an absolute PATH entry. Relative entries,
/// including the empty one that means the current directory, are never searched.
pub(crate) fn resolve(program: &str, path_var: &OsStr) -> Option<PathBuf> {
    if program.is_empty() || program.contains('/') || matches!(program, "." | "..") {
        return None;
    }
    env::split_paths(path_var)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn capture(stream: impl Read + Send + 'static) -> JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || read_capped(stream))
}

/// Keeps the first [`MAX_CAPTURE_BYTES`] and drains the rest, so the program never blocks
/// on a full pipe.
fn read_capped(mut stream: impl Read) -> io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let read = match stream.read(&mut buf) {
            Ok(0) => return Ok(kept),
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        let room = MAX_CAPTURE_BYTES.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..read.min(room)]);
    }
}

/// Waits for the program to exit, killing its whole group at the deadline. The group is
/// killed before the leader is reaped, so its id cannot have been reused.
fn wait(child: &mut Child, group: Pid, deadline: Instant) -> io::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let killed = kill_group(group);
            child.kill()?;
            child.wait()?;
            killed?;
            return Err(timed_out("was still running at the plugin's deadline"));
        }
        thread::sleep(POLL);
    }
}

/// Waits for a stream to close. Anything the program left running that still holds it open
/// keeps the group alive, and is killed at the deadline.
fn collect(
    reader: Option<JoinHandle<io::Result<Vec<u8>>>>,
    group: Pid,
    deadline: Instant,
) -> io::Result<String> {
    let Some(reader) = reader else {
        return Ok(String::new());
    };
    while !reader.is_finished() {
        if Instant::now() >= deadline {
            kill_group(group)?;
            return Err(timed_out(
                "left something running past the plugin's deadline",
            ));
        }
        thread::sleep(POLL);
    }
    let bytes = reader
        .join()
        .map_err(|_| io::Error::other("the output reader panicked"))??;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn kill_group(group: Pid) -> io::Result<()> {
    match kill_process_group(group, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn timed_out(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, what)
}

fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn only_absolute_path_entries_are_searched() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool");
        fs::write(&tool, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let absolute = env::join_paths([dir.path()]).unwrap();
        assert_eq!(resolve("tool", &absolute), Some(tool.clone()));
        let relative = env::join_paths(["", ".", "bin"]).unwrap();
        assert_eq!(resolve("tool", &relative), None);
        assert_eq!(resolve("../tool", &absolute), None);
        assert_eq!(resolve(&tool.display().to_string(), &absolute), None);
    }

    #[test]
    fn non_executable_files_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("data"), "x").unwrap();
        let path = env::join_paths([dir.path()]).unwrap();
        assert_eq!(resolve("data", &path), None);
    }

    #[test]
    fn programs_run_with_a_scrubbed_environment() {
        let output = run("env", &[], None, soon()).unwrap();
        assert_eq!(output.status, 0);
        for line in output.stdout.lines() {
            let key = line.split('=').next().unwrap_or_default();
            assert!(
                PASSED_ENV.contains(&key),
                "{key} leaked into the environment"
            );
        }
    }

    #[test]
    fn arguments_reach_the_program_without_a_shell() {
        let output = run("echo", &["$HOME; rm -rf /".into()], None, soon()).unwrap();
        assert_eq!(output.stdout, "$HOME; rm -rf /\n");
    }

    #[test]
    fn slow_programs_are_killed_at_the_deadline() {
        let started = Instant::now();
        let deadline = started + Duration::from_millis(100);
        let err = run("sleep", &["10".into()], None, deadline).unwrap_err();
        assert!(
            matches!(&err, ExecError::TimedOut(message) if message.contains("still running")),
            "{err:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn background_children_die_with_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let script = format!("sleep 30 & echo $! > '{}'", pid_file.display());
        let started = Instant::now();
        let deadline = started + Duration::from_millis(200);
        let err = run("sh", &["-c".into(), script], None, deadline).unwrap_err();
        assert!(
            matches!(&err, ExecError::TimedOut(message) if message.contains("left something running")),
            "{err:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        let pid: i32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let pid = Pid::from_raw(pid).unwrap();
        let gone_by = Instant::now() + Duration::from_secs(2);
        while rustix::process::test_kill_process(pid).is_ok() {
            assert!(Instant::now() < gone_by, "the background sleep survived");
            thread::sleep(POLL);
        }
    }

    #[test]
    fn output_is_capped() {
        let big = read_capped(io::repeat(b'x').take(3 * MAX_CAPTURE_BYTES as u64)).unwrap();
        assert_eq!(big.len(), MAX_CAPTURE_BYTES);
    }
}
