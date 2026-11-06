use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use perilune_client::{Connection, SessionSender, refreshable_env};
use perilune_config::Paths;
use perilune_proto::{AttachRequest, HostMessage, SessionId, WinSize};
use signal_hook::consts::{SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;

use crate::sessions::{self, current_session, resolve};

const DETACH_BYTE: u8 = 0x1c;
const DETACH_KITTY: &[u8] = b"\x1b[92;5u";
const ENTER_SCREEN: &str = "\x1b[?1049h\x1b[H\x1b[2J";
const RESET_TERMINAL: &str = concat!(
    "\x1b[0m\x1b[?25h\x1b[0 q\x1b[r",
    "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l",
    "\x1b[?2004l\x1b[?1004l\x1b[?1l\x1b>\x1b[?7h",
    "\x1b[=0;1u\x1b[<10u",
    "\x1b[?1049l",
);

pub fn attach(paths: &Paths, target: Option<&str>, scrollback: bool) -> Result<ExitCode> {
    if let Some(target) = target {
        return attach_id(paths, resolve(paths, target)?.id, scrollback);
    }
    let others_running = perilune_client::live_sessions(paths)?
        .iter()
        .any(|info| Some(info.id) != current_session());
    if !others_running || !io::stdin().is_terminal() {
        return sessions::new(paths, None, None, false, Vec::new());
    }
    match crate::pick::pick_session(paths)?.as_deref() {
        None => Ok(ExitCode::from(1)),
        Some(crate::pick::NEW_SESSION) => sessions::new(paths, None, None, false, Vec::new()),
        Some(id) => attach_id(paths, resolve(paths, id)?.id, scrollback),
    }
}

pub fn attach_id(paths: &Paths, id: SessionId, scrollback: bool) -> Result<ExitCode> {
    if current_session() == Some(id) {
        bail!("this terminal is already inside session {id}");
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("attaching needs an interactive terminal");
    }
    let connection = Connection::open(paths, id)?;
    let label = connection.info().label();
    let request = AttachRequest {
        size: terminal_size(),
        env: refreshable_env(),
        replay_scrollback: scrollback,
    };
    let (sender, mut receiver) = connection.attach(request)?;
    let guard = TerminalGuard::enter()?;
    spawn_input_relay(sender.clone());
    spawn_signal_relay(sender)?;

    let mut stdout = io::stdout().lock();
    let outcome = loop {
        match receiver.recv() {
            Ok(Some(HostMessage::Snapshot(bytes) | HostMessage::Output(bytes))) => {
                stdout.write_all(&bytes)?;
                stdout.flush()?;
            }
            Ok(Some(HostMessage::Exited(status))) => {
                break Outcome::Exited(status.code.unwrap_or(1));
            }
            Ok(Some(HostMessage::AttachedElsewhere)) => break Outcome::Elsewhere,
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break Outcome::Detached,
        }
    };
    drop(stdout);
    drop(guard);
    match outcome {
        Outcome::Exited(code) => Ok(ExitCode::from(u8::try_from(code).unwrap_or(1))),
        Outcome::Elsewhere => {
            eprintln!("[{label} was attached from another terminal]");
            Ok(ExitCode::SUCCESS)
        }
        Outcome::Detached => {
            eprintln!("[detached from {label}; reattach with: peri attach {id}]");
            Ok(ExitCode::SUCCESS)
        }
    }
}

enum Outcome {
    Exited(i32),
    Elsewhere,
    Detached,
}

fn terminal_size() -> WinSize {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    WinSize::cells(cols, rows)
}

fn spawn_input_relay(sender: SessionSender) {
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buffer = [0u8; 8192];
        loop {
            let read = match stdin.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => &buffer[..n],
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if let Some(index) = detach_position(read) {
                let before = &read[..index];
                if (!before.is_empty() && sender.input(before).is_err()) || sender.detach().is_err()
                {
                    break;
                }
                break;
            }
            if sender.input(read).is_err() {
                break;
            }
        }
    });
}

fn detach_position(bytes: &[u8]) -> Option<usize> {
    let plain = bytes.iter().position(|&byte| byte == DETACH_BYTE);
    let kitty = bytes
        .windows(DETACH_KITTY.len())
        .position(|window| window == DETACH_KITTY);
    plain.into_iter().chain(kitty).min()
}

fn spawn_signal_relay(sender: SessionSender) -> Result<()> {
    let mut signals = Signals::new([SIGWINCH, SIGTERM]).context("installing signal handlers")?;
    std::thread::spawn(move || {
        for signal in signals.forever() {
            match signal {
                SIGWINCH => {
                    if sender.resize(terminal_size()).is_err() {
                        break;
                    }
                }
                _ => {
                    TerminalGuard::restore();
                    std::process::exit(0);
                }
            }
        }
    });
    Ok(())
}

/// Raw mode on the alternate screen for as long as the guard lives.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        crossterm::terminal::enable_raw_mode().context("switching the terminal to raw mode")?;
        let mut stdout = io::stdout();
        stdout.write_all(ENTER_SCREEN.as_bytes())?;
        stdout.flush()?;
        Ok(Self)
    }

    fn restore() {
        let mut stdout = io::stdout();
        if stdout
            .write_all(RESET_TERMINAL.as_bytes())
            .and_then(|()| stdout.flush())
            .is_err()
        {
            eprintln!("peri: could not reset the terminal");
        }
        if let Err(err) = crossterm::terminal::disable_raw_mode() {
            eprintln!("peri: could not leave raw mode: {err}");
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        Self::restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detach_key_is_found_in_either_encoding() {
        assert_eq!(detach_position(b"ls\x1c"), Some(2));
        assert_eq!(detach_position(b"x\x1b[92;5u"), Some(1));
        assert_eq!(detach_position(b"plain typing"), None);
    }
}
