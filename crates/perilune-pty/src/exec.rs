//! Reading a pty, with word from the kernel each time its shell replaces itself with
//! `exec`, after everything the shell wrote before. Nothing a process prints can raise
//! that word. macOS tells of it through kqueue; elsewhere there is no cheap way, so the
//! pty is only read.

use std::fs::File;
use std::io;

/// What reading a pty turns up.
pub enum Read<'a> {
    Output(&'a [u8]),
    /// The shell ran `exec`. All it wrote before came first; what the program in its
    /// place wrote before the reader woke may have come first too.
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
    use std::time::Duration;

    use rustix::buffer::spare_capacity;
    use rustix::event::kqueue::{Event, EventFilter, EventFlags, ProcessEvents, kevent, kqueue};
    use rustix::io::Errno;
    use rustix::process::Pid;

    use super::{CHUNK, Read, read_plain};

    pub fn read(pty: File, pid: u32, mut seen: impl FnMut(Read) -> bool) {
        // The pty outlives the queue that names its descriptor, in every path.
        let carry_on = match watch(&pty, pid) {
            Ok(queue) => read_watched(&pty, &queue, &mut seen),
            Err(err) => {
                eprintln!("perilune: a shell replaced by exec will go unnoticed: {err}");
                true
            }
        };
        if carry_on {
            read_plain(pty, seen);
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
        // SAFETY: the pty's descriptor stays open while the queue lives, as `read` drops
        // the queue before the pty; the process event names no descriptor; user data is
        // null.
        unsafe { kevent(&queue, &changes, &mut [] as &mut [Event; 0], None) }?;
        Ok(queue)
    }

    /// Reads the pty as the queue wakes, until it closes, `seen` says stop, or the queue
    /// fails; returns whether to carry on reading without it.
    fn read_watched(pty: &File, queue: &OwnedFd, seen: &mut impl FnMut(Read) -> bool) -> bool {
        let mut buffer = vec![0u8; CHUNK];
        let mut events: Vec<Event> = Vec::with_capacity(4);
        loop {
            if let Err(err) = wait(queue, &mut events, None) {
                eprintln!("perilune: watching the shell for exec stopped: {err}");
                return true;
            }
            let exec = events.iter().any(|event| {
                matches!(event.filter(), EventFilter::Proc { flags, .. }
                    if flags.contains(ProcessEvents::EXEC))
            });
            let mut readable = waiting(&events);
            if exec && readable.is_none() {
                // What waits unread may not have woken the queue yet; ask without waiting.
                if wait(queue, &mut events, Some(Duration::ZERO)).is_err() {
                    return true;
                }
                readable = waiting(&events);
            }
            if let Some((count, closed)) = readable {
                if count == 0 && closed {
                    // Closed with nothing waiting: a plain read says so.
                    return true;
                }
                // Before an exec is told of, the count the queue gave is read in full: all
                // of it was written before anything the shell runs now could write.
                // Otherwise one read takes what there is.
                let read = if exec {
                    read_exactly(pty, count, &mut buffer, seen)
                } else if count > 0 {
                    read_once(pty, &mut buffer, seen)
                } else {
                    Ok(true)
                };
                if !matches!(read, Ok(true)) {
                    return false;
                }
            }
            if exec && !seen(Read::Exec) {
                return false;
            }
        }
    }

    /// One read of what waits, handed on; whether to go on.
    fn read_once(
        mut pty: &File,
        buffer: &mut [u8],
        seen: &mut impl FnMut(Read) -> bool,
    ) -> io::Result<bool> {
        loop {
            match pty.read(buffer) {
                Ok(0) => return Ok(false),
                Ok(n) => return Ok(seen(Read::Output(&buffer[..n]))),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
    }

    /// Reads `count` bytes the queue said wait, which never blocks, handing them on;
    /// whether to go on.
    fn read_exactly(
        mut pty: &File,
        mut count: usize,
        buffer: &mut [u8],
        seen: &mut impl FnMut(Read) -> bool,
    ) -> io::Result<bool> {
        while count > 0 {
            let want = count.min(buffer.len());
            match pty.read(&mut buffer[..want]) {
                Ok(0) => return Ok(false),
                Ok(n) => {
                    count -= n;
                    if !seen(Read::Output(&buffer[..n])) {
                        return Ok(false);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
        Ok(true)
    }

    /// Waits on the queue, or only looks with a zero `timeout`.
    fn wait(queue: &OwnedFd, events: &mut Vec<Event>, timeout: Option<Duration>) -> io::Result<()> {
        loop {
            events.clear();
            // SAFETY: as in `watch`: the queue names the pty, open while it lives, and the
            // process.
            match unsafe { kevent(queue, &[], spare_capacity(events), timeout) } {
                Ok(_) => return Ok(()),
                Err(Errno::INTR) => {}
                Err(err) => return Err(err.into()),
            }
        }
    }

    /// How many bytes the pty's read event says wait, and whether the other side closed.
    fn waiting(events: &[Event]) -> Option<(usize, bool)> {
        events
            .iter()
            .find(|event| matches!(event.filter(), EventFilter::Read(_)))
            .map(|event| {
                let count = usize::try_from(event.data()).unwrap_or(0);
                (count, event.flags().contains(EventFlags::EOF))
            })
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
        assert!(before.starts_with(&[b'a'; 300_000]), "all printed first");
        let mut all = before;
        all.extend_from_slice(&after);
        assert!(all.ends_with(b"after"));
    }

    /// One that only runs other programs is not.
    #[test]
    fn a_shell_running_programs_is_no_exec() {
        let (before, exec, _) = read("sleep 0.2; /usr/bin/printf done; :");
        assert!(!exec);
        assert_eq!(before, b"done");
    }

    /// The same on a pty, read slowly, with keys typed ahead waiting unread in the shell's
    /// own queue: what the shell printed itself comes in full before the exec, and the
    /// exec is told of.
    #[test]
    fn on_a_pty_an_exec_comes_after_all_the_shell_printed() {
        use std::io::Write;
        for typed in [&b""[..], b"abc\n"] {
            let mut command = crate::ShellCommand::new("/bin/bash", "/");
            command.args = vec![
                "-c".into(),
                "sleep 0.3; printf -v x '%3000s' ''; printf '%s' \"${x// /a}\"; exec /bin/bash -c 'printf after; :'".into(),
            ];
            let size = crate::PtySize {
                cols: 80,
                rows: 24,
                pixel_width: 0,
                pixel_height: 0,
            };
            let mut spawned = crate::spawn(&command, size).expect("a pty");
            spawned.pty.writer().unwrap().write_all(typed).unwrap();
            let reader = spawned.pty.reader().unwrap();
            let (mut before, mut exec, mut after) = (Vec::new(), false, Vec::new());
            read_pty(reader, spawned.child.id(), |read| {
                std::thread::sleep(std::time::Duration::from_millis(2));
                match read {
                    Read::Output(bytes) if exec => after.extend_from_slice(bytes),
                    Read::Output(bytes) => before.extend_from_slice(bytes),
                    Read::Exec => exec = true,
                }
                true
            });
            spawned.child.wait().expect("the shell ends");
            let typed = String::from_utf8_lossy(typed);
            assert!(exec, "told of the exec, typed {typed:?}");
            let printed = String::from_utf8_lossy(&before).into_owned();
            assert!(
                printed.contains(&"a".repeat(3000)),
                "typed {typed:?}: {printed}"
            );
            before.extend_from_slice(&after);
            assert!(
                String::from_utf8_lossy(&before).contains("after"),
                "typed {typed:?}"
            );
        }
    }
}
