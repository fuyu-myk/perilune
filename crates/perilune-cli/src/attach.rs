use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use perilune_client::{Connection, SessionSender, refreshable_env};
use perilune_config::{Chord, Config, Paths};
use perilune_proto::{AttachRequest, HostMessage, SessionId, WinSize};
use perilune_term::ClipboardReadFilter;
use signal_hook::consts::{SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;

use crate::sessions::{self, current_session, resolve};

const ENTER_SCREEN: &str = "\x1b[?1049h\x1b[H\x1b[2J";
const RESET_TERMINAL: &str = concat!(
    "\x1b[0m\x1b[?25h\x1b[0 q\x1b[r",
    "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l",
    "\x1b[?2004l\x1b[?1004l\x1b[?1l\x1b>\x1b[?7h",
    "\x1b[?2031l\x1b[?2048l\x1b[?2027l\x1b[?69l",
    "\x1b[=0;1u\x1b[<10u\x1b[>4m",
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
        role: Some(perilune_proto::AttachRole::Owner),
    };
    let detach_key = DetachKey::from_config(paths);
    let (sender, mut receiver) = connection.attach(request)?;
    let guard = TerminalGuard::enter()?;
    spawn_input_relay(sender.clone(), detach_key, || true);
    let answers = sender.clone();
    spawn_signal_relay(sender)?;

    let mut stdout = io::stdout().lock();
    let mut filter = ClipboardReadFilter::default();
    let outcome = loop {
        match receiver.recv() {
            Ok(Some(HostMessage::Snapshot(bytes) | HostMessage::Output(bytes))) => {
                stdout.write_all(&filter.filter(&bytes))?;
                stdout.flush()?;
                // Reads kept from this terminal's clipboard are answered as empty; one that
                // cannot be sent means the link is gone.
                let refused = filter.take_refused();
                if !refused.iter().all(|answer| answers.input(answer).is_ok()) {
                    break Outcome::Detached;
                }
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

pub(crate) fn terminal_size() -> WinSize {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    WinSize::cells(cols, rows)
}

/// The chord that detaches, as a terminal sends it in legacy and kitty keyboard modes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DetachKey {
    byte: u8,
    kitty: Vec<u8>,
    /// As modifyOtherKeys sends it.
    modified: Vec<u8>,
}

impl DetachKey {
    const DEFAULT: char = '\\';

    pub(crate) fn from_config(paths: &Paths) -> Self {
        let configured = Config::load(paths)
            .ok()
            .map(|config| config.session.detach_key);
        match configured.as_deref().map(str::parse::<Chord>) {
            Some(Ok(chord)) => Self::from_chord(&chord).unwrap_or_else(|| {
                eprintln!("peri: only ctrl chords can detach; using ctrl-\\");
                Self::ctrl(Self::DEFAULT).expect("ctrl-\\ is a control character")
            }),
            _ => Self::ctrl(Self::DEFAULT).expect("ctrl-\\ is a control character"),
        }
    }

    fn from_chord(chord: &Chord) -> Option<Self> {
        let only_ctrl = chord.modifiers.ctrl
            && !chord.modifiers.cmd
            && !chord.modifiers.alt
            && !chord.modifiers.shift;
        let mut chars = chord.key.chars();
        let key = chars
            .next()
            .filter(|_| chars.next().is_none() && only_ctrl)?;
        Self::ctrl(key)
    }

    fn ctrl(key: char) -> Option<Self> {
        let byte = match key {
            'a'..='z' => key as u8 - b'a' + 1,
            '\\' => 0x1c,
            ']' => 0x1d,
            '^' => 0x1e,
            '_' => 0x1f,
            _ => return None,
        };
        Some(Self {
            byte,
            kitty: format!("\x1b[{};5u", key as u32).into_bytes(),
            modified: format!("\x1b[27;5;{}~", key as u32).into_bytes(),
        })
    }

    fn position(&self, bytes: &[u8]) -> Option<usize> {
        let plain = bytes.iter().position(|&byte| byte == self.byte);
        let sequence = |sequence: &[u8]| {
            bytes
                .windows(sequence.len())
                .position(|window| window == sequence)
        };
        plain
            .into_iter()
            .chain(sequence(&self.kitty))
            .chain(sequence(&self.modified))
            .min()
    }
}

/// Sends what is typed while `passes` says so, until the detach key.
pub(crate) fn spawn_input_relay(
    sender: SessionSender,
    detach_key: DetachKey,
    passes: impl Fn() -> bool + Send + 'static,
) {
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
            if let Some(index) = detach_key.position(read) {
                let before = &read[..index];
                if before.is_empty() || !passes() || sender.input(before).is_ok() {
                    sender.detach().ok();
                }
                break;
            }
            if passes() && sender.input(read).is_err() {
                break;
            }
        }
    });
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
pub(crate) struct TerminalGuard;

impl TerminalGuard {
    pub(crate) fn enter() -> Result<Self> {
        crossterm::terminal::enable_raw_mode().context("switching the terminal to raw mode")?;
        let mut stdout = io::stdout();
        stdout.write_all(ENTER_SCREEN.as_bytes())?;
        stdout.flush()?;
        Ok(Self)
    }

    pub(crate) fn restore() {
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
    fn leaving_turns_off_what_a_program_asked_the_terminal_to_tell_it() {
        use perilune_term::alacritty_terminal::event::{Event, EventListener};
        use perilune_term::alacritty_terminal::term::{Config, TermMode};
        use perilune_term::{Screen, TermSize};

        #[derive(Clone)]
        struct Quiet;
        impl EventListener for Quiet {
            fn send_event(&self, _: Event) {}
        }

        let mut screen = Screen::new(TermSize::new(10, 2), Config::default(), Quiet);
        screen.feed(
            b"\x1b[?2031h\x1b[?2048h\x1b[?2027h\x1b[?69h\x1b[2;5s\x1b[>4;2m",
            |_, _, _| {},
        );
        screen.feed(RESET_TERMINAL.as_bytes(), |_, _, _| {});
        let left = TermMode::COLOR_SCHEME_UPDATES
            | TermMode::IN_BAND_RESIZE
            | TermMode::GRAPHEME_CLUSTERS
            | TermMode::LEFT_RIGHT_MARGINS
            | TermMode::MODIFY_ALL_OTHER_KEYS;
        assert!(!screen.term().mode().intersects(left));
        assert_eq!(screen.term().margins(), None);
    }

    #[test]
    fn detach_key_is_found_in_any_encoding() {
        let key = DetachKey::ctrl('\\').unwrap();
        assert_eq!(key.position(b"ls\x1c"), Some(2));
        assert_eq!(key.position(b"x\x1b[92;5u"), Some(1));
        assert_eq!(key.position(b"ab\x1b[27;5;92~"), Some(2));
        assert_eq!(key.position(b"plain typing"), None);
    }

    #[test]
    fn detach_keys_come_from_ctrl_chords_only() {
        let key = DetachKey::from_chord(&"ctrl-b".parse().unwrap()).unwrap();
        assert_eq!(key.byte, 0x02);
        assert_eq!(key.kitty, b"\x1b[98;5u");
        assert!(DetachKey::from_chord(&"alt-b".parse().unwrap()).is_none());
        assert!(DetachKey::from_chord(&"ctrl-f1".parse().unwrap()).is_none());
    }
}
