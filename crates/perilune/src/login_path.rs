//! PATH from the user's login shell, for the sessions the app starts. Opened from the Dock
//! or a desktop launcher, the app inherits only the system's bare PATH.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

/// How long after launch the login shell, and the passwd entry if needed, have to answer.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest the passwd entry may take, when `$SHELL` names no shell.
const PASSWD_TIMEOUT: Duration = Duration::from_secs(2);
/// How long past that sessions keep waiting, for an answer that lands right at it.
const SESSION_GRACE: Duration = Duration::from_millis(250);
/// Output past this is not read.
const MAX_OUTPUT: usize = 1 << 20;
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const START: &str = "PERILUNE_PATH_START";
const END: &str = "PERILUNE_PATH_END";

#[derive(Debug, thiserror::Error)]
pub enum LoginPathError {
    #[error("no login shell was found in $SHELL or the passwd entry")]
    NoShell,
    #[error("the OS random source failed: {0}")]
    Random(#[from] getrandom::Error),
    #[error("could not run the login shell: {0}")]
    Spawn(#[source] io::Error),
    #[error("could not read the login shell's output: {0}")]
    Read(#[source] io::Error),
    #[error("the login shell did not answer within {0:.1?}")]
    Timeout(Duration),
    #[error("the login shell printed more than {MAX_OUTPUT} bytes")]
    TooLarge,
    #[error("the login shell did not print its PATH")]
    MissingMarker,
    #[error("the login shell reported an empty PATH")]
    Empty,
}

/// The PATH new sessions start with, resolved once on a thread of its own.
#[derive(Clone)]
pub struct LoginPath(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    /// When sessions stop waiting and keep the inherited PATH.
    give_up: Instant,
}

enum State {
    Resolving,
    /// `None` keeps the inherited PATH.
    Done(Option<OsString>),
}

impl LoginPath {
    fn new(give_up: Instant) -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State::Resolving),
            ready: Condvar::new(),
            give_up,
        }))
    }

    /// One already settled on the inherited PATH, for panes in tests.
    #[cfg(test)]
    pub fn inherited() -> Self {
        let login_path = Self::new(Instant::now());
        login_path.finish(None);
        login_path
    }

    /// Starts asking the login shell for its PATH.
    pub fn start() -> Self {
        let deadline = Instant::now() + RESOLVE_TIMEOUT;
        let login_path = Self::new(deadline + SESSION_GRACE);
        // Started from a terminal, the app already has a shell's PATH, and an interactive
        // shell in a group of its own would be stopped for reaching for that terminal.
        if has_terminal() {
            login_path.finish(None);
            return login_path;
        }
        let publisher = login_path.clone();
        let started = thread::Builder::new()
            .name("login-path".into())
            .spawn(move || {
                // Even a panic ends the resolution, so no session waits on it.
                let path = std::panic::catch_unwind(|| for_sessions(deadline)).unwrap_or(None);
                publisher.finish(path);
            });
        if let Err(err) = started {
            eprintln!("perilune: keeping the inherited PATH: {err}");
            login_path.finish(None);
        }
        login_path
    }

    /// The PATH for a new session, waiting for it until shortly after the launch's deadline.
    /// `None` keeps the inherited one.
    pub fn wait(&self) -> Option<OsString> {
        let limit = self.0.give_up.saturating_duration_since(Instant::now());
        let state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (state, _) = self
            .0
            .ready
            .wait_timeout_while(state, limit, |state| matches!(state, State::Resolving))
            .unwrap_or_else(PoisonError::into_inner);
        match &*state {
            State::Done(path) => path.clone(),
            State::Resolving => None,
        }
    }

    fn finish(&self, path: Option<OsString>) {
        *self.0.state.lock().unwrap_or_else(PoisonError::into_inner) = State::Done(path);
        self.0.ready.notify_all();
    }
}

/// Whether the app has a controlling terminal, as when started from a shell.
fn has_terminal() -> bool {
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
    rustix::fs::open("/dev/tty", flags, Mode::empty()).is_ok()
}

/// The login shell's PATH merged with the inherited one, or `None` once the reason is logged.
fn for_sessions(deadline: Instant) -> Option<OsString> {
    let resolved = login_shell(deadline).and_then(|shell| resolve(&shell, remaining(deadline)));
    match resolved {
        Ok(path) => Some(merge(&path, std::env::var_os("PATH").as_deref())),
        Err(err) => {
            eprintln!("perilune: keeping the inherited PATH: {err}");
            None
        }
    }
}

fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

/// `$SHELL`, else the shell in the user's passwd entry.
fn login_shell(deadline: Instant) -> Result<PathBuf, LoginPathError> {
    let usable = |shell: &PathBuf| shell.is_absolute() && shell.is_file();
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(usable)
        .or_else(|| {
            // A failed lookup leaves no shell, which is what gets reported.
            let timeout = PASSWD_TIMEOUT.min(remaining(deadline));
            let entry = capture(passwd_entry(), timeout, b"\n").ok()?;
            shell_of_entry(&entry).filter(usable)
        })
        .ok_or(LoginPathError::NoShell)
}

#[cfg(target_os = "macos")]
fn passwd_entry() -> Command {
    let mut command = Command::new("/usr/bin/id");
    command.arg("-P");
    command
}

#[cfg(not(target_os = "macos"))]
fn passwd_entry() -> Command {
    let mut command = Command::new("/usr/bin/getent");
    command
        .arg("passwd")
        .arg(rustix::process::getuid().as_raw().to_string());
    command
}

/// The last field of a passwd entry's first line.
fn shell_of_entry(entry: &[u8]) -> Option<PathBuf> {
    let line = entry.split(|&byte| byte == b'\n').next()?;
    let shell = line.rsplit(|&byte| byte == b':').next()?;
    (!shell.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(shell)))
}

/// Asks `shell`, run as an interactive login shell without a terminal, for its PATH.
fn resolve(shell: &Path, timeout: Duration) -> Result<OsString, LoginPathError> {
    let nonce = nonce()?;
    let mut command = Command::new(shell);
    command.args(["-l", "-i", "-c", &script(&nonce)]);
    let output = capture(command, timeout, marker(END, &nonce).as_bytes())?;
    parse(&output, &nonce)
}

fn nonce() -> Result<String, getrandom::Error> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw)?;
    Ok(raw.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Prints PATH alone between the markers, the same way in zsh, bash and fish. `command` skips
/// aliases and functions and finds the tools on the PATH the rc files set, wherever they live.
/// The markers are joined only as they print, so a shell that echoes its command does not
/// show them.
fn script(nonce: &str) -> String {
    format!(
        "command printf '%s_%s' {START} {nonce}; command printenv PATH; \
         command printf '%s_%s' {END} {nonce}"
    )
}

fn marker(name: &str, nonce: &str) -> String {
    format!("{name}_{nonce}")
}

/// The PATH between the markers, whatever rc files printed around them.
fn parse(output: &[u8], nonce: &str) -> Result<OsString, LoginPathError> {
    if output.len() > MAX_OUTPUT {
        return Err(LoginPathError::TooLarge);
    }
    let start = marker(START, nonce);
    let end = marker(END, nonce);
    let after = find(output, start.as_bytes())
        .map(|at| &output[at + start.len()..])
        .ok_or(LoginPathError::MissingMarker)?;
    let path = find(after, end.as_bytes())
        .map(|at| &after[..at])
        .ok_or(LoginPathError::MissingMarker)?;
    let path = path.strip_suffix(b"\n").unwrap_or(path);
    if path.is_empty() {
        return Err(LoginPathError::Empty);
    }
    Ok(OsString::from_vec(path.to_vec()))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// `resolved`, then the entries of `inherited` it lacks, without duplicates or empty entries.
fn merge(resolved: &OsStr, inherited: Option<&OsStr>) -> OsString {
    let inherited = inherited.map_or(&[][..], OsStrExt::as_bytes);
    let mut seen = HashSet::new();
    let entries: Vec<&[u8]> = resolved
        .as_bytes()
        .split(|&byte| byte == b':')
        .chain(inherited.split(|&byte| byte == b':'))
        .filter(|entry| !entry.is_empty() && seen.insert(*entry))
        .collect();
    OsString::from_vec(entries.join(&b':'))
}

/// Runs `command` in a process group of its own, without a terminal, and returns its output
/// up to `end`, or all of it. The whole group is killed if `timeout` passes first.
fn capture(mut command: Command, timeout: Duration, end: &[u8]) -> Result<Vec<u8>, LoginPathError> {
    let deadline = Instant::now() + timeout;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().map_err(LoginPathError::Spawn)?;
    // Present, since stdout was piped above.
    let stdout = child.stdout.take().expect("stdout is piped");
    let end = end.to_vec();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        // A closed channel means the run was already given up on.
        sender.send(read_until(stdout, &end)).ok();
    });
    let read = match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(err)) => Err(LoginPathError::Read(err)),
        Err(RecvTimeoutError::Timeout) => Err(LoginPathError::Timeout(timeout)),
        Err(RecvTimeoutError::Disconnected) => Err(LoginPathError::Read(io::Error::other(
            "the output reader stopped",
        ))),
    };
    if read.is_err() {
        kill_group(&mut child);
    }
    // Reaped apart, so neither a slow exit nor a child that will not die holds up the answer.
    thread::spawn(move || finish_by(child, deadline));
    read
}

/// Reads until `end` appears, the output ends, or it passes `MAX_OUTPUT`.
fn read_until(mut source: impl Read, end: &[u8]) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let read = match source.read(&mut chunk) {
            Ok(0) => return Ok(output),
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        // Only the new bytes are searched, with enough before them to catch a split `end`.
        let from = output.len().saturating_sub(end.len());
        output.extend_from_slice(&chunk[..read]);
        if output.len() > MAX_OUTPUT || find(&output[from..], end).is_some() {
            return Ok(output);
        }
    }
}

/// Lets `child` exit on its own until `deadline`, then kills its group, and reaps it.
fn finish_by(mut child: Child, deadline: Instant) {
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL_INTERVAL),
            Ok(None) => break,
            Err(err) => {
                eprintln!("perilune: could not wait for the login shell: {err}");
                break;
            }
        }
    }
    kill_group(&mut child);
    if let Err(err) = child.wait() {
        eprintln!("perilune: could not reap the login shell: {err}");
    }
}

/// Kills the child's whole group, so nothing its rc files started lingers. Done before
/// reaping, while the child still holds the group's id.
fn kill_group(child: &mut Child) {
    if let Err(err) = kill_process_group(Pid::from_child(child), Signal::KILL)
        && err != Errno::SRCH
        && let Err(err) = child.kill()
    {
        eprintln!("perilune: could not stop the login shell: {err}");
    }
}

#[cfg(test)]
mod tests;
