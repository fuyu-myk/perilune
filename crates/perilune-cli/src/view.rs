//! `peri view`: watch a session from a terminal without taking it over. The owner's screen
//! shows at the owner's size, cut off or padded to fit, and what is typed reaches the
//! session only while the owner gives this viewer control.

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use anyhow::{Context, Result, bail};
use perilune_client::Connection;
use perilune_config::Paths;
use perilune_proto::HostMessage;
use perilune_safety::text::reveal_line;
use perilune_term::alacritty_terminal::event::{Event, EventListener};
use perilune_term::alacritty_terminal::grid::Dimensions;
use perilune_term::alacritty_terminal::term::{Config, TermMode};
use perilune_term::{Screen, TermSize, viewport};
use signal_hook::consts::{SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;

use crate::attach::{DetachKey, TerminalGuard, spawn_input_relay, terminal_size};
use crate::sessions::{current_session, resolve};

/// How the owner sees this viewer.
const LABEL: &str = "peri view";

/// A screen whose queries nobody answers: the owner or the host does.
#[derive(Clone)]
struct Quiet;

impl EventListener for Quiet {
    fn send_event(&self, _: Event) {}
}

enum Note {
    Host(HostMessage),
    Resized,
    Closed,
}

enum Outcome {
    Left,
    Exited(i32),
    Dismissed,
    Refused(String),
}

pub fn view(paths: &Paths, target: &str, scrollback: bool) -> Result<ExitCode> {
    let id = resolve(paths, target)?.id;
    if current_session() == Some(id) {
        bail!("this terminal is inside session {id}, so it cannot watch it");
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("watching needs an interactive terminal");
    }
    let connection = Connection::open(paths, id)?;
    let label = connection.info().label();
    let token =
        std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), std::process::id());
    let (sender, mut receiver) = connection.view(LABEL, token, scrollback)?;
    let detach_key = DetachKey::from_config(paths);
    let guard = TerminalGuard::enter()?;

    let (notes, inbox) = mpsc::channel();
    let from_host = notes.clone();
    std::thread::spawn(move || {
        while let Ok(Some(message)) = receiver.recv() {
            if from_host.send(Note::Host(message)).is_err() {
                return;
            }
        }
        from_host.send(Note::Closed).ok();
    });
    spawn_signal_watch(notes)?;
    let control = Arc::new(AtomicBool::new(false));
    let typing = Arc::clone(&control);
    spawn_input_relay(sender, detach_key, move || typing.load(Ordering::Acquire));

    let mut watch = Watch::new(label.clone());
    let mut stdout = io::stdout().lock();
    let outcome = loop {
        let Ok(first) = inbox.recv() else {
            break Outcome::Left;
        };
        let mut ended = None;
        for note in std::iter::once(first).chain(inbox.try_iter()) {
            ended = ended.or(watch.take(note, &control));
        }
        if let Some(outcome) = ended {
            break outcome;
        }
        stdout.write_all(&watch.frame())?;
        stdout.flush()?;
    };
    drop(stdout);
    drop(guard);
    match outcome {
        Outcome::Left => eprintln!("[stopped watching {label}]"),
        Outcome::Refused(reason) => bail!("cannot watch {label}: {}", reveal_line(&reason)),
        Outcome::Dismissed => eprintln!("[the owner of {label} stopped you watching]"),
        Outcome::Exited(code) => {
            eprintln!("[{label} ended]");
            return Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn spawn_signal_watch(notes: mpsc::Sender<Note>) -> Result<()> {
    let mut signals = Signals::new([SIGWINCH, SIGTERM]).context("installing signal handlers")?;
    std::thread::spawn(move || {
        for signal in signals.forever() {
            if signal != SIGWINCH {
                TerminalGuard::restore();
                std::process::exit(0);
            }
            if notes.send(Note::Resized).is_err() {
                break;
            }
        }
    });
    Ok(())
}

/// The owner's screen as this viewer keeps it.
struct Watch {
    label: String,
    screen: Screen<Quiet>,
    control: bool,
    /// The input modes last mirrored onto this terminal.
    modes: String,
    /// The host sent the owner's size, so it let this viewer in.
    sized: bool,
}

impl Watch {
    fn new(label: String) -> Self {
        Self {
            label,
            screen: Screen::new(TermSize::new(80, 24), Config::default(), Quiet),
            control: false,
            modes: String::new(),
            sized: false,
        }
    }

    /// Takes in one note, saying how watching ended if it did.
    fn take(&mut self, note: Note, control: &AtomicBool) -> Option<Outcome> {
        match note {
            Note::Host(HostMessage::SessionSize(size)) => {
                self.sized = true;
                self.screen
                    .resize(TermSize::new(size.cols.into(), size.rows.into()));
            }
            Note::Host(HostMessage::Snapshot(bytes) | HostMessage::Output(bytes)) => {
                self.screen.feed(&bytes, |_, _, _| {});
            }
            Note::Host(HostMessage::Control(held)) => {
                self.control = held;
                control.store(held, Ordering::Release);
            }
            Note::Host(HostMessage::Dismissed) => return Some(Outcome::Dismissed),
            // Refused before the owner's size; later errors only answer what it asked.
            Note::Host(HostMessage::Error(reason)) if !self.sized => {
                return Some(Outcome::Refused(reason));
            }
            Note::Host(HostMessage::Exited(status)) => {
                return Some(Outcome::Exited(status.code.unwrap_or(1)));
            }
            Note::Closed => return Some(Outcome::Left),
            Note::Host(_) | Note::Resized => {}
        }
        None
    }

    /// The whole screen redrawn for this terminal, with a line saying what this is when
    /// there is a row to spare.
    fn frame(&mut self) -> Vec<u8> {
        let size = terminal_size();
        let (columns, rows) = (usize::from(size.cols), usize::from(size.rows));
        let mut out = viewport(self.screen.term(), columns, rows);
        let owner_rows = self.screen.term().grid().screen_lines();
        if rows > owner_rows {
            let line = status_line(&self.label, self.control, columns);
            out.extend_from_slice(
                format!("\x1b7\x1b[{rows};1H\x1b[7m{line}\x1b[0m\x1b8").as_bytes(),
            );
        }
        let modes = input_modes(*self.screen.term().mode(), self.control);
        if modes != self.modes {
            out.extend_from_slice(modes.as_bytes());
            self.modes = modes;
        }
        out
    }
}

fn status_line(label: &str, control: bool, columns: usize) -> String {
    let state = if control {
        "you have control"
    } else {
        "read-only"
    };
    let text = format!(" Watching {label}, {state} ");
    crate::sessions::truncate(&reveal_line(&text), columns)
}

/// The key encodings the session's program asked for, taken on while this viewer types
/// for it, and dropped again when it does not.
fn input_modes(mode: TermMode, control: bool) -> String {
    let on = |flag: TermMode| control && mode.contains(flag);
    [
        if on(TermMode::APP_CURSOR) {
            "\x1b[?1h"
        } else {
            "\x1b[?1l"
        },
        if on(TermMode::APP_KEYPAD) {
            "\x1b="
        } else {
            "\x1b>"
        },
        if on(TermMode::BRACKETED_PASTE) {
            "\x1b[?2004h"
        } else {
            "\x1b[?2004l"
        },
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use perilune_proto::WinSize;

    use super::*;

    #[test]
    fn the_status_line_says_whether_this_viewer_may_type() {
        assert_eq!(
            status_line("build", false, 80),
            " Watching build, read-only "
        );
        assert_eq!(
            status_line("build", true, 80),
            " Watching build, you have control "
        );
        assert_eq!(status_line("build", false, 10).chars().count(), 10);
    }

    #[test]
    fn input_modes_follow_the_program_only_with_control() {
        let mode = TermMode::APP_CURSOR | TermMode::BRACKETED_PASTE;
        assert_eq!(input_modes(mode, true), "\x1b[?1h\x1b>\x1b[?2004h");
        assert_eq!(input_modes(mode, false), "\x1b[?1l\x1b>\x1b[?2004l");
    }

    #[test]
    fn the_screen_keeps_the_owners_size_and_control_follows_the_host() {
        let mut watch = Watch::new("build".into());
        let control = AtomicBool::new(false);
        let size = HostMessage::SessionSize(WinSize::cells(120, 40));
        assert!(watch.take(Note::Host(size), &control).is_none());
        let grid = watch.screen.term().grid();
        assert_eq!((grid.columns(), grid.screen_lines()), (120, 40));
        watch.take(Note::Host(HostMessage::Control(true)), &control);
        assert!(control.load(Ordering::Acquire));
        assert!(matches!(
            watch.take(Note::Host(HostMessage::Dismissed), &control),
            Some(Outcome::Dismissed)
        ));
    }

    #[test]
    fn an_error_is_a_refusal_only_before_the_owners_size() {
        let control = AtomicBool::new(false);
        let error = || {
            Note::Host(HostMessage::Error(
                "the session already has 32 viewers".into(),
            ))
        };
        let mut refused = Watch::new("build".into());
        assert!(matches!(
            refused.take(error(), &control),
            Some(Outcome::Refused(reason)) if reason.contains("32")
        ));
        let mut watching = Watch::new("build".into());
        watching.take(
            Note::Host(HostMessage::SessionSize(WinSize::cells(80, 24))),
            &control,
        );
        assert!(
            watching.take(error(), &control).is_none(),
            "an answer to something it asked"
        );
    }
}
