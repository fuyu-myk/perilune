//! PTY ownership for session hosts.
//!
//! It uses `unsafe` where it must: spawning a shell needs a `pre_exec` hook that makes the
//! PTY its controlling terminal, macOS has no safe way to read a process name, and
//! kqueue's calls are unsafe to make.

#![deny(unsafe_op_in_unsafe_fn)]

mod exec;
mod process;
mod table;

pub use exec::{Read, read_pty};

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use rustix::fs::{Mode, OFlags};
use rustix::pty::OpenptFlags;
use rustix::termios::{self, InputModes, OptionalActions, Winsize};

pub use process::{process_args, process_name};
pub use table::{ProcessEntry, own_processes, process_cwd, process_path};

/// Whether a host name from an OSC 7 report means this machine.
pub fn is_local_host(host: &str) -> bool {
    if host.is_empty() || host == "localhost" {
        return true;
    }
    rustix::system::uname()
        .nodename()
        .to_str()
        .is_ok_and(|name| name.eq_ignore_ascii_case(host) || name.split('.').next() == Some(host))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl From<PtySize> for Winsize {
    fn from(size: PtySize) -> Self {
        Winsize {
            ws_col: size.cols,
            ws_row: size.rows,
            ws_xpixel: size.pixel_width,
            ws_ypixel: size.pixel_height,
        }
    }
}

/// What to run inside the PTY.
#[derive(Debug, Clone)]
pub struct ShellCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub login: bool,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub env_remove: Vec<OsString>,
}

impl ShellCommand {
    pub fn new(program: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            login: false,
            cwd: cwd.into(),
            env: Vec::new(),
            env_remove: Vec::new(),
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// `-fish` style argv[0], the convention terminals use to request a login shell.
    fn login_arg0(&self) -> OsString {
        let name = self.program.file_name().unwrap_or(OsStr::new("sh"));
        let mut arg0 = OsString::from("-");
        arg0.push(name);
        arg0
    }
}

/// The master side of a PTY. Dropping it hangs up the shell.
#[derive(Debug)]
pub struct Pty {
    master: OwnedFd,
}

impl Pty {
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        termios::tcsetwinsize(&self.master, size.into())?;
        Ok(())
    }

    pub fn reader(&self) -> io::Result<File> {
        Ok(File::from(self.master.try_clone()?))
    }

    pub fn writer(&self) -> io::Result<File> {
        Ok(File::from(self.master.try_clone()?))
    }

    /// The process group currently in the foreground of this terminal.
    pub fn foreground_group(&self) -> Option<i32> {
        termios::tcgetpgrp(&self.master)
            .ok()
            .map(|pid| pid.as_raw_nonzero().get())
    }
}

pub struct Spawned {
    pub pty: Pty,
    pub child: Child,
}

pub fn spawn(command: &ShellCommand, size: PtySize) -> io::Result<Spawned> {
    let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    set_cloexec(&master)?;
    rustix::pty::grantpt(&master)?;
    rustix::pty::unlockpt(&master)?;
    let slave_path = rustix::pty::ptsname(&master, Vec::new())?;
    let slave = rustix::fs::open(
        slave_path.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    termios::tcsetwinsize(&slave, size.into())?;
    enable_utf8_input(&slave)?;

    let mut process = Command::new(&command.program);
    process
        .args(&command.args)
        .current_dir(existing_dir(&command.cwd))
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    if command.login {
        process.arg0(command.login_arg0());
    }
    for key in &command.env_remove {
        process.env_remove(key);
    }
    process.envs(command.env.iter().map(|(key, value)| (key, value)));

    // SAFETY: the hook runs in the forked child before exec and only issues the
    // async-signal-safe `setsid` and `ioctl(TIOCSCTTY)` syscalls. Neither
    // allocates nor touches locks held by other threads of the parent.
    unsafe {
        process.pre_exec(|| {
            rustix::process::setsid()?;
            rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
            Ok(())
        });
    }
    let child = process.spawn()?;
    Ok(Spawned {
        pty: Pty { master },
        child,
    })
}

fn set_cloexec(fd: &OwnedFd) -> io::Result<()> {
    let flags = rustix::io::fcntl_getfd(fd)?;
    rustix::io::fcntl_setfd(fd, flags | rustix::io::FdFlags::CLOEXEC)?;
    Ok(())
}

fn enable_utf8_input(fd: impl AsFd) -> io::Result<()> {
    let mut attrs = termios::tcgetattr(&fd)?;
    attrs.input_modes |= InputModes::IUTF8;
    termios::tcsetattr(&fd, OptionalActions::Now, &attrs)?;
    Ok(())
}

fn existing_dir(dir: &Path) -> &Path {
    if dir.is_dir() { dir } else { Path::new("/") }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    use super::*;

    const SIZE: PtySize = PtySize {
        cols: 80,
        rows: 24,
        pixel_width: 0,
        pixel_height: 0,
    };

    fn read_until(reader: &mut File, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = String::new();
        let mut buf = [0u8; 4096];
        while Instant::now() < deadline && !seen.contains(needle) {
            let n = reader.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        seen
    }

    #[test]
    fn child_sees_a_tty_with_the_requested_size() {
        let command = ShellCommand::new("/bin/sh", "/")
            .arg("-c")
            .arg("stty size; tty -s && echo is-a-tty");
        let mut spawned = spawn(&command, SIZE).unwrap();
        let output = read_until(&mut spawned.pty.reader().unwrap(), "is-a-tty");
        assert!(output.contains("24 80"), "{output:?}");
        assert!(output.contains("is-a-tty"), "{output:?}");
        assert!(spawned.child.wait().unwrap().success());
    }

    #[test]
    fn input_reaches_the_child_and_resize_is_visible() {
        let command = ShellCommand::new("/bin/sh", "/")
            .arg("-c")
            .arg("read line; stty size; echo got-$line");
        let mut spawned = spawn(&command, SIZE).unwrap();
        spawned
            .pty
            .resize(PtySize {
                cols: 100,
                rows: 30,
                ..SIZE
            })
            .unwrap();
        spawned.pty.writer().unwrap().write_all(b"hello\n").unwrap();
        let output = read_until(&mut spawned.pty.reader().unwrap(), "got-hello");
        assert!(output.contains("30 100"), "{output:?}");
        assert!(spawned.child.wait().unwrap().success());
    }

    #[test]
    fn shell_leads_its_own_session_and_foreground_group() {
        let command = ShellCommand::new("/bin/sh", "/").arg("-c").arg("sleep 1");
        let mut spawned = spawn(&command, SIZE).unwrap();
        let pid = spawned.child.id() as i32;
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(spawned.pty.foreground_group(), Some(pid));
        spawned.child.kill().unwrap();
        spawned.child.wait().unwrap();
    }

    #[test]
    fn login_flag_prefixes_argv0_with_a_dash() {
        let command = ShellCommand {
            login: true,
            ..ShellCommand::new("/bin/sh", "/").arg("-c").arg("echo $0")
        };
        let mut spawned = spawn(&command, SIZE).unwrap();
        let output = read_until(&mut spawned.pty.reader().unwrap(), "-sh");
        assert!(output.contains("-sh"), "{output:?}");
        spawned.child.wait().unwrap();
    }

    #[test]
    fn missing_cwd_falls_back_to_root() {
        let command = ShellCommand::new("/bin/sh", "/definitely/not/here")
            .arg("-c")
            .arg("pwd");
        let mut spawned = spawn(&command, SIZE).unwrap();
        let output = read_until(&mut spawned.pty.reader().unwrap(), "/");
        assert!(output.trim_end().ends_with('/'), "{output:?}");
        spawned.child.wait().unwrap();
    }

    #[test]
    fn process_name_of_self_is_known() {
        let name = process_name(std::process::id() as i32).unwrap();
        assert!(!name.is_empty());
    }
}
