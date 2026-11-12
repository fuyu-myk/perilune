//! Word from the kernel that a process replaced itself with `exec`. Nothing a process
//! prints can raise it. macOS tells of it through kqueue; elsewhere there is no cheap
//! way, so nothing is told.

use std::io;

/// Calls `exec` each time process `pid` runs `exec`, from a thread of its own, until the
/// process ends. Does nothing where the system cannot tell.
pub fn watch_exec(pid: u32, exec: impl Fn() + Send + 'static) -> io::Result<()> {
    platform::watch(pid, Box::new(exec))
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::io;

    use rustix::buffer::spare_capacity;
    use rustix::event::kqueue::{Event, EventFilter, EventFlags, ProcessEvents, kevent, kqueue};
    use rustix::io::Errno;
    use rustix::process::Pid;

    pub fn watch(pid: u32, exec: Box<dyn Fn() + Send>) -> io::Result<()> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let queue = kqueue()?;
        let flags = ProcessEvents::EXEC | ProcessEvents::EXIT;
        let watched = Event::new(
            EventFilter::Proc { pid, flags },
            EventFlags::ADD | EventFlags::CLEAR,
            std::ptr::null_mut(),
        );
        // SAFETY: the one event names a process, not a file descriptor, so nothing it
        // refers to can close while the queue lives; its user data is null.
        unsafe { kevent(&queue, &[watched], &mut [] as &mut [Event; 0], None) }?;
        std::thread::Builder::new()
            .name("perilune-exec-watch".into())
            .spawn(move || {
                let mut events: Vec<Event> = Vec::with_capacity(4);
                loop {
                    events.clear();
                    // SAFETY: as above, the queue holds only the process event.
                    match unsafe { kevent(&queue, &[], spare_capacity(&mut events), None) } {
                        Ok(_) => {}
                        Err(Errno::INTR) => continue,
                        Err(_) => return,
                    }
                    for event in &events {
                        if let EventFilter::Proc { flags, .. } = event.filter() {
                            if flags.contains(ProcessEvents::EXEC) {
                                exec();
                            }
                            if flags.contains(ProcessEvents::EXIT) {
                                return;
                            }
                        }
                    }
                }
            })?;
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::io;

    pub fn watch(_pid: u32, _exec: Box<dyn Fn() + Send>) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::watch_exec;

    /// A shell that runs `exec` is told of; one that only forks is not. `/bin/sh` is a shim
    /// that runs `exec` itself as it starts, so bash it is.
    #[test]
    fn a_process_replacing_itself_is_told_of() {
        for (script, replaced) in [
            ("sleep 0.3; exec sleep 0.3", true),
            ("sleep 0.3; /usr/bin/true; :", false),
        ] {
            let mut child = Command::new("/bin/bash")
                .args(["-c", script])
                .spawn()
                .expect("a shell");
            let (told, heard) = mpsc::channel();
            watch_exec(child.id(), move || {
                told.send(()).ok();
            })
            .expect("a watch");
            child.wait().expect("the shell ends");
            let got = heard.recv_timeout(Duration::from_millis(500)).is_ok();
            assert_eq!(got, replaced, "{script}");
        }
    }
}
