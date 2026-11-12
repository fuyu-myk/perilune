//! Reading a pty, with word from the kernel each time its shell replaces itself with
//! `exec`, after everything the shell wrote before. Nothing a process prints can raise
//! that word. macOS tells of it through kqueue; elsewhere there is no cheap way, so the
//! pty is only read.

use std::fs::File;
use std::io;

/// What reading a pty turns up.
pub enum Read<'a> {
    Output(&'a [u8]),
    /// The shell ran `exec`; all it wrote before came first.
    Exec,
}

/// Reads `pty` until it closes, handing on what it turns up, and stops early when `seen`
/// returns false. Where the system can tell, each time process `pid` runs `exec` is
/// handed on too, after all it wrote before.
pub fn read_pty(pty: File, pid: u32, seen: impl FnMut(Read) -> bool) {
    platform::read(pty, pid, seen);
}

const CHUNK: usize = 64 * 1024;

/// Reads until the pty closes, as a plain reader does.
fn read_plain(mut pty: File, mut seen: impl FnMut(Read) -> bool) {
    use std::io::Read as _;
    let mut buffer = vec![0u8; CHUNK];
    loop {
        match pty.read(&mut buffer) {
            Ok(0) => return,
            Ok(n) => {
                if !seen(Read::Output(&buffer[..n])) {
                    return;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::fs::File;
    use std::io::{self, Read as _};
    use std::os::fd::{AsRawFd, OwnedFd};

    use rustix::buffer::spare_capacity;
    use rustix::event::kqueue::{Event, EventFilter, EventFlags, ProcessEvents, kevent, kqueue};
    use rustix::io::{Errno, ioctl_fionread};
    use rustix::process::Pid;

    use super::{CHUNK, Read, read_plain};

    pub fn read(pty: File, pid: u32, seen: impl FnMut(Read) -> bool) {
        match watch(&pty, pid) {
            Ok(queue) => read_watched(pty, &queue, seen),
            Err(err) => {
                eprintln!("perilune: a shell replaced by exec will go unnoticed: {err}");
                read_plain(pty, seen);
            }
        }
    }

    /// A queue telling when the pty has something to read, and when `pid` runs `exec`.
    fn watch(pty: &File, pid: u32) -> io::Result<OwnedFd> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let queue = kqueue()?;
        let changes = [
            Event::new(
                EventFilter::Read(pty.as_raw_fd()),
                EventFlags::ADD,
                std::ptr::null_mut(),
            ),
            Event::new(
                EventFilter::Proc {
                    pid,
                    flags: ProcessEvents::EXEC | ProcessEvents::EXIT,
                },
                EventFlags::ADD | EventFlags::CLEAR,
                std::ptr::null_mut(),
            ),
        ];
        // SAFETY: the pty's descriptor outlives the queue, as `read` holds both and drops
        // the queue first; the process event names no descriptor; user data is null.
        unsafe { kevent(&queue, &changes, &mut [] as &mut [Event; 0], None) }?;
        Ok(queue)
    }

    fn read_watched(mut pty: File, queue: &OwnedFd, mut seen: impl FnMut(Read) -> bool) {
        let mut buffer = vec![0u8; CHUNK];
        let mut events: Vec<Event> = Vec::with_capacity(4);
        loop {
            events.clear();
            // SAFETY: as in `watch`: the pty, alive here, and the process.
            match unsafe { kevent(queue, &[], spare_capacity(&mut events), None) } {
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(err) => {
                    eprintln!("perilune: watching the shell for exec stopped: {err}");
                    return read_plain(pty, seen);
                }
            }
            let exec = events.iter().any(|event| {
                matches!(event.filter(), EventFilter::Proc { flags, .. }
                    if flags.contains(ProcessEvents::EXEC))
            });
            let closed = events
                .iter()
                .any(|event| event.flags().contains(EventFlags::EOF));
            let readable = events
                .iter()
                .any(|event| matches!(event.filter(), EventFilter::Read(_)));
            // All that waits was written before anything the shell runs now could write.
            let mut first = true;
            loop {
                let waiting = match ioctl_fionread(&pty) {
                    Ok(waiting) => waiting,
                    Err(err) => {
                        eprintln!("perilune: watching the shell for exec stopped: {err}");
                        return read_plain(pty, seen);
                    }
                };
                // Readable with nothing counted, a read takes what there is, as one would
                // without the count; never once an exec came, when it could wait on the
                // next program.
                let read_anyway = first && readable && !exec && !closed;
                first = false;
                if waiting == 0 && !read_anyway {
                    break;
                }
                let want = usize::try_from(waiting)
                    .ok()
                    .filter(|waiting| *waiting > 0)
                    .map_or(CHUNK, |waiting| waiting.min(CHUNK));
                match pty.read(&mut buffer[..want]) {
                    Ok(0) => return,
                    Ok(n) => {
                        if !seen(Read::Output(&buffer[..n])) {
                            return;
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
            if exec && !seen(Read::Exec) {
                return;
            }
            // Closed with nothing waiting: a plain read says so, or reads what came late.
            if closed {
                return read_plain(pty, seen);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::fs::File;

    use super::{Read, read_plain};

    pub fn read(pty: File, _pid: u32, seen: impl FnMut(Read) -> bool) {
        read_plain(pty, seen);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::fs::File;
    use std::os::fd::OwnedFd;
    use std::process::{Command, Stdio};

    use super::{Read, read_pty};

    /// What a shell's output turns up: the bytes before its first `exec`, whether one came,
    /// and the bytes after. `/bin/sh` is a shim that runs `exec` itself as it starts, so
    /// bash it is.
    fn read(script: &str) -> (Vec<u8>, bool, Vec<u8>) {
        let mut child = Command::new("/bin/bash")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .expect("a shell");
        let pid = child.id();
        let out = File::from(OwnedFd::from(child.stdout.take().expect("its output")));
        let (mut before, mut exec, mut after) = (Vec::new(), false, Vec::new());
        read_pty(out, pid, |read| {
            match read {
                Read::Output(bytes) if exec => after.extend_from_slice(bytes),
                Read::Output(bytes) => before.extend_from_slice(bytes),
                Read::Exec => exec = true,
            }
            true
        });
        child.wait().expect("the shell ends");
        (before, exec, after)
    }

    /// A shell that runs `exec` is told of after all it wrote before, however much.
    #[test]
    fn an_exec_comes_after_everything_written_before_it() {
        let (before, exec, after) = read(
            "sleep 0.2; head -c 300000 /dev/zero | tr '\\0' a; exec /bin/bash -c 'printf after; :'",
        );
        assert!(exec, "told of the exec");
        assert_eq!(before.len(), 300_000);
        assert!(before.iter().all(|byte| *byte == b'a'));
        assert_eq!(after, b"after");
    }

    /// One that only runs other programs is not.
    #[test]
    fn a_shell_running_programs_is_no_exec() {
        let (before, exec, _) = read("sleep 0.2; /usr/bin/printf done; :");
        assert!(!exec);
        assert_eq!(before, b"done");
    }
}
