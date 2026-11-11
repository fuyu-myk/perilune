//! The ssh child and whatever it starts, in a process group of their own. Stopping sends
//! the whole group SIGTERM, then SIGKILL to what is left, so a wrapper set as `remote.ssh`
//! cannot leave a child holding the link open. The child is reaped only once nothing holds
//! it, so until then its group id cannot pass to another process.

use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};

/// How long the group has between SIGTERM and SIGKILL.
const STOP_GRACE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(20);

pub(crate) struct Process {
    /// Taken only to be reaped, when the last holder lets go.
    child: Mutex<Option<Child>>,
    group: Pid,
}

impl Process {
    /// `child` must lead its own process group, as `process_group(0)` makes it.
    pub(crate) fn new(child: Child) -> Self {
        Self {
            group: Pid::from_child(&child),
            child: Mutex::new(Some(child)),
        }
    }

    /// Whether ssh has exited. It is not reaped, so its group stays ours to signal.
    pub(crate) fn has_exited(&self) -> bool {
        exit_of(self.group).is_some()
    }

    /// The exit code, waiting up to `patience` for ssh to leave.
    pub(crate) fn exit_code(&self, patience: Duration) -> Option<i32> {
        let deadline = Instant::now() + patience;
        loop {
            if let Some(code) = exit_of(self.group) {
                return code;
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(POLL);
        }
    }

    /// SIGTERM to the group now, and SIGKILL to whatever is left a moment later.
    pub(crate) fn stop(self: &Arc<Self>) {
        signal(self.group, Signal::TERM);
        let process = Arc::clone(self);
        in_background(move || {
            std::thread::sleep(STOP_GRACE);
            signal(process.group, Signal::KILL);
        });
    }

    /// Gives ssh up to `patience` to leave on its own, then stops the group, which ends
    /// anything ssh left behind even when ssh itself has gone.
    pub(crate) fn stop_after(self: &Arc<Self>, patience: Duration) {
        let process = Arc::clone(self);
        in_background(move || {
            let deadline = Instant::now() + patience;
            while Instant::now() < deadline && !process.has_exited() {
                std::thread::sleep(POLL * 2);
            }
            process.stop();
        });
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let slot = self.child.get_mut().unwrap_or_else(PoisonError::into_inner);
        let Some(mut child) = slot.take() else {
            return;
        };
        let group = self.group;
        signal(group, Signal::TERM);
        // Stopped and reaped off this thread, which may be the UI's.
        in_background(move || {
            let deadline = Instant::now() + STOP_GRACE;
            while exit_of(group).is_none() && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
            signal(group, Signal::KILL);
            if let Err(err) = child.wait() {
                eprintln!("perilune: could not reap ssh: {err}");
            }
        });
    }
}

/// Runs `work` on a thread of its own, or here should the OS have no thread to give.
fn in_background(work: impl FnOnce() + Send + 'static) {
    let slot = Arc::new(Mutex::new(Some(work)));
    let theirs = Arc::clone(&slot);
    let spawned = std::thread::Builder::new().spawn(move || {
        let work = theirs.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(work) = work {
            work();
        }
    });
    if let Err(err) = spawned {
        eprintln!("perilune: no thread to stop ssh on, so stopping it here: {err}");
        let work = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(work) = work {
            work();
        }
    }
}

/// `Some` once the leader has exited, with its code if it had one; it is left unreaped.
fn exit_of(leader: Pid) -> Option<Option<i32>> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    match waitid(WaitId::Pid(leader), options) {
        // macOS reports a stopped child too, which has not exited.
        Ok(Some(status)) if status.exited() || status.killed() || status.dumped() => {
            Some(status.exit_status())
        }
        Ok(_) => None,
        // No such child: it was reaped already, which only drop does, so it has ended.
        Err(rustix::io::Errno::CHILD) => Some(None),
        Err(err) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                eprintln!("perilune: could not tell whether ssh is still running: {err}");
            }
            None
        }
    }
}

/// Signals every process in the group. One that has emptied is not an error, nor one left
/// with only its unreaped leader, which macOS answers with EPERM.
fn signal(group: Pid, signal: Signal) {
    match kill_process_group(group, signal) {
        Ok(()) | Err(rustix::io::Errno::SRCH | rustix::io::Errno::PERM) => {}
        Err(err) => eprintln!("perilune: could not signal ssh: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    use super::*;

    /// A wrapper that runs its child without exec, both holding stdout, as a script set as
    /// `remote.ssh` might.
    fn wrapper() -> (Arc<Process>, std::process::ChildStdout) {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 30; echo late"])
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        (Arc::new(Process::new(child)), stdout)
    }

    #[test]
    fn stopping_ends_the_whole_group_and_frees_the_pipe() {
        let (process, mut stdout) = wrapper();
        assert!(!process.has_exited());
        let started = Instant::now();
        process.stop();
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "", "nothing in the group lived to write");
        assert!(started.elapsed() < Duration::from_secs(5));
        // The pipe closes as the processes end, a moment before the kernel reports them.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !process.has_exited() {
            assert!(
                Instant::now() < deadline,
                "the wrapper was never seen to end"
            );
            std::thread::sleep(POLL);
        }
        assert_eq!(process.exit_code(Duration::ZERO), None, "ended by a signal");
    }

    #[test]
    fn the_last_holder_ends_the_group() {
        let (process, mut stdout) = wrapper();
        let started = Instant::now();
        drop(process);
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_stopped_child_has_not_exited_and_still_stops() {
        let (process, mut stdout) = wrapper();
        rustix::process::kill_process_group(process.group, Signal::STOP).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!process.has_exited(), "stopped is not ended");
        process.stop();
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        // Its pipe closes a moment before its exit is told.
        let told = Instant::now() + Duration::from_secs(5);
        while !process.has_exited() {
            assert!(Instant::now() < told, "never ended");
            std::thread::sleep(POLL);
        }
    }

    #[test]
    fn an_exit_code_is_read_without_reaping() {
        let child = Command::new("/bin/sh")
            .args(["-c", "exit 3"])
            .process_group(0)
            .spawn()
            .unwrap();
        let process = Process::new(child);
        assert_eq!(process.exit_code(Duration::from_secs(5)), Some(3));
        assert_eq!(
            process.exit_code(Duration::ZERO),
            Some(3),
            "still there to read"
        );
    }
}
